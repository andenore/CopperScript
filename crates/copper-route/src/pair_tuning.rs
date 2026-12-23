//! Intra-pair skew tuning of a coupled pair (`pcbir.critical._tune_pair`
//! and its helpers): serpentine bumps on the shorter member next to where
//! the mismatch arises.

use copper_drc::breakout::BreakoutRegions;
use copper_pcb::board::TrackSegment;
use copper_physical::Point;
use copper_physical::pyfloat::{hypot, sum};

use crate::arc_corners::{CornerPolicy, planned_length_nm};
use crate::critical_tuning::{bump_chamfers, bump_gain, bump_path};
use indexmap::IndexMap;

/// `_MAX_TUNING_BUMPS`.
pub const MAX_TUNING_BUMPS: i64 = 8;

/// `_BREAKOUT_TUNING_MARGIN_NM`: a tuned pair inside breakout regions aims
/// this far inside its `max_skew`, which absorbs the nanometres a recut
/// 45-degree corner may round.
pub const BREAKOUT_TUNING_MARGIN_NM: i64 = 32;

/// What `_tune_pair` changed: the added length and the original indices of
/// the target's segments it replaced by bumps (the other segments are kept
/// as they were).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PairTuning {
    pub added_nm: i64,
    pub first_tuned: bool,
    pub replaced: Vec<usize>,
}

/// Starts the assumption of a pair whose skew the critical stage leaves to
/// the length matching after routing (`late_matching`).
pub(crate) const LEFT_TO_LATE_MATCHING: &str = "pair skew is left to length matching after routing";

thread_local! {
    static LATE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// While it lives, routed pairs get no skew bumps: they are matched after
/// all routing. When dropped, the earlier choice is restored.
pub(crate) struct LateTuningInUse(bool);

impl Drop for LateTuningInUse {
    fn drop(&mut self) {
        LATE.set(self.0);
    }
}

pub(crate) fn use_late_tuning(late: bool) -> LateTuningInUse {
    LateTuningInUse(LATE.replace(late))
}

pub(crate) fn late_tuning() -> bool {
    LATE.get()
}

fn track_length(tracks: &[TrackSegment]) -> i64 {
    tracks.iter().map(|track| copper_physical::pyfloat::round_int(segment_length(track))).sum()
}

/// `_tune_pair`: compensate excess intra-pair skew next to where the
/// mismatch arises. The shorter member receives at most eight chamfered
/// bumps, all of the least height that brings the skew within `max_skew_nm`
/// less `margin_nm`; segments inside a `breakout` region come last. When
/// they do not fit, the geometry is unchanged. Returns what was added.
pub fn tune_pair(
    first: &mut Vec<TrackSegment>,
    second: &mut Vec<TrackSegment>,
    max_skew_nm: i64,
    amplitude_limit_nm: i64,
    margin_nm: i64,
    breakout: Option<&BreakoutRegions>,
) -> PairTuning {
    let (first_length, second_length) = (track_length(first), track_length(second));
    let skew = (first_length - second_length).abs();
    if skew <= max_skew_nm || amplitude_limit_nm <= 0 {
        return PairTuning::default();
    }
    let excess = skew - max_skew_nm + margin_nm.min(max_skew_nm);
    let first_tuned = first_length < second_length;
    let (target, partner): (&mut Vec<TrackSegment>, &Vec<TrackSegment>) =
        if first_tuned { (first, second) } else { (second, first) };
    let width = target.iter().map(|track| track.width_nm).min().expect("a routed member has tracks");
    let gain = |height: i64| -> i64 {
        let (base, top) = bump_chamfers(height, width, 0);
        bump_gain(height, base, top)
    };
    if gain(amplitude_limit_nm) <= 0 {
        return PairTuning::default();
    }
    let count = -((-excess).div_euclid(gain(amplitude_limit_nm)));
    if count > MAX_TUNING_BUMPS {
        return PairTuning::default();
    }
    // Short of the excess at `low`, enough at `height`.
    let (mut low, mut height) = (0, amplitude_limit_nm);
    while height - low > 1 {
        let middle = (low + height).div_euclid(2);
        if count * gain(middle) < excess {
            low = middle;
        } else {
            height = middle;
        }
    }
    let mut placements: Vec<(usize, bool, i64)> = Vec::new();
    let mut remaining = count;
    let mut sites = tuning_sites(target, partner);
    if let Some(breakout) = breakout {
        let inside = |index: usize| {
            let track = &target[index];
            breakout.inside_any(Point::new(
                (track.start.x_nm + track.end.x_nm).div_euclid(2),
                (track.start.y_nm + track.end.y_nm).div_euclid(2),
            ))
        };
        sites.sort_by_key(|site| inside(site.0));
    }
    for (index, from_start) in sites {
        let track = &target[index];
        let length = (track.end.x_nm - track.start.x_nm).abs() + (track.end.y_nm - track.start.y_nm).abs();
        // n bumps of pitch p need (2n + 1) * p along the segment.
        let capacity = (length.div_euclid(3 * track.width_nm) - 1).div_euclid(2);
        if capacity <= 0 {
            continue;
        }
        // A site is listed once per segment; a later entry for the same
        // index (never produced) would overwrite, as the Python dict does.
        let bumps = capacity.min(remaining);
        placements.retain(|entry| entry.0 != index);
        placements.push((index, from_start, bumps));
        remaining -= bumps;
        if remaining == 0 {
            break;
        }
    }
    if remaining != 0 {
        return PairTuning::default();
    }
    placements.sort_by_key(|entry| std::cmp::Reverse(entry.0));
    let partner = partner.clone();
    for &(index, from_start, bumps) in &placements {
        let pieces = serpentine(&target[index], bumps, height, width, from_start, &partner);
        target.splice(index..index + 1, pieces);
    }
    let mut replaced: Vec<usize> = placements.iter().map(|entry| entry.0).collect();
    replaced.sort_unstable();
    PairTuning { added_nm: count * gain(height), first_tuned, replaced }
}

fn axis_aligned(track: &TrackSegment) -> bool {
    track.start != track.end && (track.start.x_nm == track.end.x_nm || track.start.y_nm == track.end.y_nm)
}

/// `_tuning_sites`: axis-aligned target segments, nearest the mismatch
/// origin first, each with whether its bumps start at the segment's start.
fn tuning_sites(target: &[TrackSegment], partner: &[TrackSegment]) -> Vec<(usize, bool)> {
    let axis: Vec<usize> = (0..target.len()).filter(|index| axis_aligned(&target[*index])).collect();
    let (Some(walk), Some(partner_walk)) = (ordered_chain(target), ordered_chain(partner)) else {
        let mut ordered = axis;
        ordered.sort_by(|a, b| {
            (-segment_length(&target[*a]), *a)
                .partial_cmp(&(-segment_length(&target[*b]), *b))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        return ordered.into_iter().map(|index| (index, true)).collect();
    };
    let first = &target[walk[0].0];
    let mut vertices = vec![if walk[0].1 { first.start } else { first.end }];
    for &(index, forward) in &walk {
        vertices.push(if forward { target[index].end } else { target[index].start });
    }
    let mut arcs = vec![0.0];
    for &(index, _) in &walk {
        let last = *arcs.last().expect("arcs start at zero");
        arcs.push(last + segment_length(&target[index]));
    }
    let mut path: Vec<(Point, Point)> = partner_walk
        .iter()
        .map(|&(index, forward)| {
            let track = &partner[index];
            if forward { (track.start, track.end) } else { (track.end, track.start) }
        })
        .collect();
    let distance = |a: Point, b: Point| hypot((a.x_nm - b.x_nm) as f64, (a.y_nm - b.y_nm) as f64);
    let (head, tail) = (vertices[0], *vertices.last().expect("a walk has vertices"));
    let (path_start, path_end) = (path[0].0, path.last().expect("a walk has segments").1);
    if distance(head, path_end) + distance(tail, path_start) < distance(head, path_start) + distance(tail, path_end) {
        path = path.into_iter().rev().map(|(start, end)| (end, start)).collect();
    }
    let partner_length = sum(path.iter().map(|(a, b)| distance(*b, *a)));
    // Partner-minus-target arc length at each target segment midpoint. Its
    // growth between consecutive samples belongs to the vertex between them.
    let mut lead = vec![0.0];
    for (position, &(index, _)) in walk.iter().enumerate() {
        let track = &target[index];
        let midpoint =
            ((track.start.x_nm + track.end.x_nm) as f64 / 2.0, (track.start.y_nm + track.end.y_nm) as f64 / 2.0);
        lead.push(arc_projection(&path, midpoint) - (arcs[position] + arcs[position + 1]) / 2.0);
    }
    lead.push(partner_length - arcs.last().expect("arcs start at zero"));
    let gains: Vec<f64> = (0..vertices.len()).map(|vertex| lead[vertex + 1] - lead[vertex]).collect();
    // `max(range, key=(gain, -vertex))`: the largest gain, the first vertex on ties.
    let mut origin = 0;
    for vertex in 1..gains.len() {
        if gains[vertex] > gains[origin] {
            origin = vertex;
        }
    }
    let mut sites: Vec<(f64, usize, usize, bool)> = Vec::new();
    for (position, &(index, forward)) in walk.iter().enumerate() {
        if !axis.contains(&index) {
            continue;
        }
        let (distance, near_walk_start) = if position >= origin {
            (arcs[position] - arcs[origin], true)
        } else {
            (arcs[origin] - arcs[position + 1], false)
        };
        sites.push((distance, position, index, near_walk_start == forward));
    }
    sites.sort_by(|a, b| {
        a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal).then((a.1, a.2, a.3).cmp(&(b.1, b.2, b.3)))
    });
    sites.into_iter().map(|(_, _, index, from_start)| (index, from_start)).collect()
}

/// `_ordered_chain`: walk a simple two-ended path; `(index, walked
/// start-to-end)` per segment.
fn ordered_chain(tracks: &[TrackSegment]) -> Option<Vec<(usize, bool)>> {
    let live: Vec<usize> = (0..tracks.len()).filter(|index| tracks[*index].start != tracks[*index].end).collect();
    let mut ends: indexmap::IndexMap<Point, Vec<usize>> = indexmap::IndexMap::new();
    for &index in &live {
        for point in [tracks[index].start, tracks[index].end] {
            ends.entry(point).or_default().push(index);
        }
    }
    let mut terminals: Vec<Point> =
        ends.iter().filter(|(_, items)| items.len() == 1).map(|(point, _)| *point).collect();
    terminals.sort_by_key(|point| (point.x_nm, point.y_nm));
    if live.is_empty() || terminals.len() != 2 || ends.values().any(|items| items.len() > 2) {
        return None;
    }
    let mut walk = Vec::new();
    let mut used: indexmap::IndexSet<usize> = indexmap::IndexSet::new();
    let mut point = terminals[0];
    while let Some(&index) = ends[&point].iter().find(|index| !used.contains(*index)) {
        used.insert(index);
        let forward = tracks[index].start == point;
        walk.push((index, forward));
        point = if forward { tracks[index].end } else { tracks[index].start };
    }
    (used.len() == live.len()).then_some(walk)
}

/// `_nearest_on_segment`: distance, nearest x/y and fraction along
/// `start`-`end` for `point`.
pub(crate) fn nearest_on_segment(point: (f64, f64), start: Point, end: Point) -> (f64, f64, f64, f64) {
    let (dx, dy) = (end.x_nm - start.x_nm, end.y_nm - start.y_nm);
    let length_squared = dx * dx + dy * dy;
    let fraction = if length_squared == 0 {
        0.0
    } else {
        (((point.0 - start.x_nm as f64) * dx as f64 + (point.1 - start.y_nm as f64) * dy as f64)
            / length_squared as f64)
            .clamp(0.0, 1.0)
    };
    let (x, y) = (start.x_nm as f64 + fraction * dx as f64, start.y_nm as f64 + fraction * dy as f64);
    (hypot(x - point.0, y - point.1), x, y, fraction)
}

/// `_arc_projection`: arc length along `path` of the point nearest `point`
/// (first on ties).
fn arc_projection(path: &[(Point, Point)], point: (f64, f64)) -> f64 {
    let mut best: Option<(f64, f64)> = None;
    let mut travelled = 0.0;
    for (start, end) in path {
        let length = hypot((end.x_nm - start.x_nm) as f64, (end.y_nm - start.y_nm) as f64);
        let (distance, _, _, fraction) = nearest_on_segment(point, *start, *end);
        if best.is_none_or(|(kept, _)| distance < kept) {
            best = Some((distance, travelled + fraction * length));
        }
        travelled += length;
    }
    best.map_or(0.0, |(_, arc)| arc)
}

/// `tune_pair_arched`: `tune_pair` for a pair whose corners are arched
/// (CS-174): the bumps are `tune_pair`'s chamfered ones, which the
/// arc-corner stage rounds where they fit, and lengths are measured as
/// arched. Bump counts rise until the least height whose arched gain covers
/// the excess fits the amplitude.
pub fn tune_pair_arched(
    first: &mut Vec<TrackSegment>,
    second: &mut Vec<TrackSegment>,
    max_skew_nm: i64,
    amplitude_limit_nm: i64,
    margin_nm: i64,
    breakout: Option<&BreakoutRegions>,
    corners: &IndexMap<String, CornerPolicy>,
) -> PairTuning {
    let both = |a: &[TrackSegment], b: &[TrackSegment]| -> Vec<TrackSegment> { a.iter().chain(b).cloned().collect() };
    let arched = |tracks: &[TrackSegment], net: &str| {
        let refs: Vec<&TrackSegment> = tracks.iter().collect();
        planned_length_nm(&refs, net, corners)
    };
    let (Some(first_net), Some(second_net)) =
        (first.first().map(|t| t.net.clone()), second.first().map(|t| t.net.clone()))
    else {
        return PairTuning::default();
    };
    let all = both(first, second);
    let (first_length, second_length) = (arched(&all, &first_net), arched(&all, &second_net));
    let skew = (first_length - second_length).abs();
    if skew <= max_skew_nm || amplitude_limit_nm <= 0 {
        return PairTuning::default();
    }
    let excess = skew - max_skew_nm + margin_nm.min(max_skew_nm);
    let first_tuned = first_length < second_length;
    let (target, partner): (&mut Vec<TrackSegment>, &Vec<TrackSegment>) =
        if first_tuned { (first, second) } else { (second, first) };
    let target_net = if first_tuned { first_net.clone() } else { second_net.clone() };
    let width = target.iter().map(|track| track.width_nm).min().expect("a routed member has tracks");
    let mut sites = tuning_sites(target, partner);
    if let Some(breakout) = breakout {
        let inside = |index: usize| {
            let track = &target[index];
            breakout.inside_any(Point::new(
                (track.start.x_nm + track.end.x_nm).div_euclid(2),
                (track.start.y_nm + track.end.y_nm).div_euclid(2),
            ))
        };
        sites.sort_by_key(|site| inside(site.0));
    }
    let partner_copy = partner.clone();
    let base = arched(&both(target, &partner_copy), &target_net);
    let realised = |placements: &[(usize, bool, i64)], height: i64| -> (Vec<TrackSegment>, i64) {
        let mut tuned = target.clone();
        let mut ordered = placements.to_vec();
        ordered.sort_by_key(|entry| std::cmp::Reverse(entry.0));
        for &(index, from_start, bumps) in &ordered {
            let pieces = serpentine(&tuned[index], bumps, height, width, from_start, &partner_copy);
            tuned.splice(index..index + 1, pieces);
        }
        let gain = arched(&both(&tuned, &partner_copy), &target_net) - base;
        (tuned, gain)
    };
    for count in 1..=MAX_TUNING_BUMPS {
        let mut placements: Vec<(usize, bool, i64)> = Vec::new();
        let mut remaining = count;
        for &(index, from_start) in &sites {
            let track = &target[index];
            let length = (track.end.x_nm - track.start.x_nm).abs() + (track.end.y_nm - track.start.y_nm).abs();
            let capacity = (length.div_euclid(3 * width) - 1).div_euclid(2);
            if capacity <= 0 {
                continue;
            }
            let bumps = capacity.min(remaining);
            placements.retain(|entry| entry.0 != index);
            placements.push((index, from_start, bumps));
            remaining -= bumps;
            if remaining == 0 {
                break;
            }
        }
        if remaining != 0 {
            return PairTuning::default();
        }
        if realised(&placements, amplitude_limit_nm).1 < excess {
            continue;
        }
        // The least height that covers the excess.
        let (mut low, mut height) = (0, amplitude_limit_nm);
        while height - low > 1 {
            let middle = (low + height).div_euclid(2);
            if realised(&placements, middle).1 < excess {
                low = middle;
            } else {
                height = middle;
            }
        }
        let (tuned, added) = realised(&placements, height);
        *target = tuned;
        let mut replaced: Vec<usize> = placements.iter().map(|entry| entry.0).collect();
        replaced.sort_unstable();
        return PairTuning { added_nm: added, first_tuned, replaced };
    }
    PairTuning::default()
}

/// `_serpentine`: replace one axis-aligned segment with `bumps` chamfered
/// bumps whose chamfer leg is at most `chamfer_width`.
fn serpentine(
    track: &TrackSegment,
    bumps: i64,
    height: i64,
    chamfer_width: i64,
    from_start: bool,
    partner: &[TrackSegment],
) -> Vec<TrackSegment> {
    let (dx, dy) = (track.end.x_nm - track.start.x_nm, track.end.y_nm - track.start.y_nm);
    let length = dx.abs() + dy.abs();
    let (ux, uy) = (dx.signum(), dy.signum());
    let pitch = 3 * track.width_nm;
    let mut offsets: Vec<i64> = (0..bumps).map(|bump| pitch + 2 * pitch * bump).collect();
    if !from_start {
        offsets = offsets.iter().map(|offset| length - pitch - offset).collect();
        offsets.sort_unstable();
    }
    let (nx, ny) = away_from_partner(track, partner);
    let (base, top) = bump_chamfers(height, chamfer_width, 0);
    let at = |distance: i64, rise: i64| {
        Point::new(track.start.x_nm + ux * distance + nx * rise, track.start.y_nm + uy * distance + ny * rise)
    };
    let mut points = vec![track.start];
    for offset in offsets {
        points.extend(bump_path(offset, offset + pitch, height, base, top).into_iter().map(|(a, r)| at(a, r)));
    }
    points.push(track.end);
    points
        .windows(2)
        .filter(|pair| pair[0] != pair[1])
        .map(|pair| TrackSegment {
            net: track.net.clone(),
            start: pair[0],
            end: pair[1],
            width_nm: track.width_nm,
            layer: track.layer,
        })
        .collect()
}

/// `_away_from_partner`: unit normal of an axis-aligned segment pointing
/// away from its partner.
fn away_from_partner(track: &TrackSegment, partner: &[TrackSegment]) -> (i64, i64) {
    let (dx, dy) = (track.end.x_nm - track.start.x_nm, track.end.y_nm - track.start.y_nm);
    let (ux, uy) = (dx.signum(), dy.signum());
    let left = (-uy, ux);
    let midpoint = ((track.start.x_nm + track.end.x_nm) as f64 / 2.0, (track.start.y_nm + track.end.y_nm) as f64 / 2.0);
    let same_layer: Vec<&TrackSegment> =
        partner.iter().filter(|item| item.layer == track.layer && item.start != item.end).collect();
    let nearby: Vec<&TrackSegment> =
        if same_layer.is_empty() { partner.iter().filter(|item| item.start != item.end).collect() } else { same_layer };
    let mut nearest: Option<(f64, f64, f64, f64)> = None;
    for item in nearby {
        let candidate = nearest_on_segment(midpoint, item.start, item.end);
        if nearest.is_none_or(|kept| candidate.0 < kept.0) {
            nearest = Some(candidate);
        }
    }
    if let Some((_, x, y, _)) = nearest {
        let side = left.0 as f64 * (x - midpoint.0) + left.1 as f64 * (y - midpoint.1);
        if side > 0.0 {
            return (-left.0, -left.1);
        }
        if side < 0.0 {
            return left;
        }
    }
    if dx != 0 { (0, 1) } else { (1, 0) }
}

/// `_segment_length`.
pub(crate) fn segment_length(track: &TrackSegment) -> f64 {
    hypot((track.end.x_nm - track.start.x_nm) as f64, (track.end.y_nm - track.start.y_nm) as f64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::arc_corners::CornerPolicy;
    use copper_physical::CopperLayer;

    fn track(net: &str, start: (i64, i64), end: (i64, i64)) -> TrackSegment {
        TrackSegment {
            net: net.to_owned(),
            start: Point::new(start.0, start.1),
            end: Point::new(end.0, end.1),
            width_nm: 150_000,
            layer: CopperLayer::Front,
        }
    }

    #[test]
    fn arched_pair_skew_is_compensated_with_chamfered_bumps() {
        // The partner detours by 2 x 1 mm; both members arch at 0.3 mm.
        let mut first = vec![track("P", (0, 0), (12_000_000, 0))];
        let mut second = vec![
            track("N", (0, 300_000), (4_000_000, 300_000)),
            track("N", (4_000_000, 300_000), (4_000_000, 1_300_000)),
            track("N", (4_000_000, 1_300_000), (8_000_000, 1_300_000)),
            track("N", (8_000_000, 1_300_000), (8_000_000, 300_000)),
            track("N", (8_000_000, 300_000), (12_000_000, 300_000)),
        ];
        let corners: IndexMap<String, CornerPolicy> = IndexMap::from([
            (
                "P".to_owned(),
                CornerPolicy { radius_nm: 300_000, partner: Some("N".to_owned()), lane_spacing_nm: 300_000 },
            ),
            (
                "N".to_owned(),
                CornerPolicy { radius_nm: 300_000, partner: Some("P".to_owned()), lane_spacing_nm: 300_000 },
            ),
        ]);
        let before = (first.clone(), second.clone());
        let tuning = tune_pair_arched(&mut first, &mut second, 100_000, 1_500_000, 0, None, &corners);
        assert!(tuning.first_tuned, "{tuning:?}");
        assert!(tuning.added_nm > 0, "{tuning:?}");
        assert_eq!(second, before.1);
        // The bumps keep tune_pair's 45-degree chamfers for the arc stage to round.
        assert!(first.len() > 1 && first.iter().any(|t| t.start.x_nm != t.end.x_nm && t.start.y_nm != t.end.y_nm));
        let all: Vec<&TrackSegment> = first.iter().chain(&second).collect();
        let length = |net: &str| planned_length_nm(&all, net, &corners);
        let skew = (length("P") - length("N")).abs();
        assert!(skew <= 100_000, "arched skew {skew}");
        // The octilinear tuner leaves the arched pair's skew as it was.
        let plain = tune_pair(&mut before.0.clone(), &mut before.1.clone(), 100_000, 1_500_000, 0, None);
        assert!(plain.added_nm > 0);
    }
}
