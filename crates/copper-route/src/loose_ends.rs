//! Loose track ends and reserved exits the ordinary routes did not use.
//!
//! Reserved package exits join the ordinary stage as fixed copper, so every
//! other net routes around them whether or not their own net uses them.
//! [`unused_escapes`] finds what a finished route did not need, for a second
//! ordinary pass with that room free. [`trim_loose_ends`] shortens or removes
//! tracks that run past their last contact, by the checker's definition of a
//! dangling end, on ordinary and plane nets alike.

use std::collections::{BTreeMap, BTreeSet};

use indexmap::{IndexMap, IndexSet};

use copper_drc::connectivity::{Candidate, explicit_copper_connectivity};
use copper_pcb::board::{PhysicalBoard, PhysicalNet, RouteKind, TrackSegment, Via};
use copper_physical::geometry::{circle_inside_shape, shapes_clear};
use copper_physical::{CopperLayer, Point, RoundedConvexShape};

use crate::Result;
use crate::dependency_reroute::{Multiset, multiset, subtract};
use crate::route_cleanup::{CONTACT_MARGIN_NM, net_pad_shapes};

/// The most changes to one net's copper.
const MAXIMUM_STEPS: usize = 256;

fn shape(spine: Vec<Point>, radius_nm: i64) -> RoundedConvexShape {
    RoundedConvexShape::new(spine, radius_nm).expect("a non-empty spine and radius")
}

fn distance(a: Point, b: Point) -> f64 {
    ((a.x_nm - b.x_nm) as f64).hypot((a.y_nm - b.y_nm) as f64)
}

/// The width of the copper joining two round ends `gap` apart: the chord their
/// outlines share, or the smaller diameter when one lies inside the other.
/// Two ends a little off centre overlap less deeply than they join widely.
fn neck_width(a_nm: i64, b_nm: i64, gap: f64) -> f64 {
    let (a, b) = (a_nm as f64, b_nm as f64);
    if gap >= a + b {
        return 0.0;
    }
    if gap <= (a - b).abs() {
        return 2.0 * a.min(b);
    }
    let along = (gap * gap + a * a - b * b) / (2.0 * gap);
    2.0 * (a * a - along * along).max(0.0).sqrt()
}

/// Same-net copper a track touches on its layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Contact {
    Track(usize),
    Via(usize),
    Pad(usize),
}

/// One net's copper. `pads` are its lands with their layers.
struct NetCopper<'a> {
    board: &'a PhysicalBoard,
    net: &'a PhysicalNet,
    pads: Vec<(Vec<CopperLayer>, RoundedConvexShape)>,
    tracks: Vec<TrackSegment>,
    vias: Vec<Via>,
}

/// Explicit copper groups, judged on copper shrunk by the contact margin so
/// that no connection comes to depend on a grazing touch.
struct Groups {
    roots: BTreeMap<String, String>,
    pads: Vec<String>,
}

impl NetCopper<'_> {
    fn groups(&self, tracks: &[TrackSegment], vias: &[Via]) -> Result<Groups> {
        let only = IndexSet::from([self.net.name.clone()]);
        let tracks: Vec<TrackSegment> = tracks
            .iter()
            .map(|t| TrackSegment { width_nm: 1.max(t.width_nm - 2 * CONTACT_MARGIN_NM), ..t.clone() })
            .collect();
        let vias: Vec<Via> = vias
            .iter()
            .map(|v| Via { size_nm: (v.drill_nm + 1).max(v.size_nm - 2 * CONTACT_MARGIN_NM), ..v.clone() })
            .collect();
        let graph = explicit_copper_connectivity(
            self.board,
            Candidate { only_nets: Some(&only), tracks: Some(&tracks), vias: Some(&vias), ..Candidate::default() },
        )?;
        let pads = self.net.pads.iter().flat_map(|pad| graph.pad_nodes.get(pad).into_iter().flatten().cloned());
        Ok(Groups { pads: pads.collect(), roots: graph.roots })
    }

    fn covers(&self, via: &Via, layer: CopperLayer) -> bool {
        let at = |layer: CopperLayer| self.board.stackup.copper_layers.iter().position(|item| *item == layer);
        let (a, b, layer) = (at(via.from_layer), at(via.to_layer), at(layer));
        a.min(b) <= layer && layer <= a.max(b)
    }

    fn contact_shape(&self, contact: Contact) -> RoundedConvexShape {
        match contact {
            Contact::Track(i) => {
                let track = &self.tracks[i];
                shape(vec![track.start, track.end], track.width_nm.div_euclid(2))
            }
            Contact::Via(i) => shape(vec![self.vias[i].position], self.vias[i].size_nm.div_euclid(2)),
            Contact::Pad(i) => self.pads[i].1.clone(),
        }
    }

    /// The contacts of `track`, which stands in for `self.tracks[index]`.
    fn contacts(&self, index: usize, track: &TrackSegment) -> Vec<Contact> {
        let own = shape(vec![track.start, track.end], track.width_nm.div_euclid(2));
        let tracks =
            (0..self.tracks.len()).filter(|i| *i != index && self.tracks[*i].layer == track.layer).map(Contact::Track);
        let vias = (0..self.vias.len()).filter(|i| self.covers(&self.vias[*i], track.layer)).map(Contact::Via);
        let pads = (0..self.pads.len()).filter(|i| self.pads[*i].0.contains(&track.layer)).map(Contact::Pad);
        tracks.chain(vias).chain(pads).filter(|c| !shapes_clear(&own, &self.contact_shape(*c), 1)).collect()
    }

    /// The loose ends of `track`, as the native checker counts them: a contact
    /// within half a width of both ends serves the nearer one, a land both.
    fn loose_ends(&self, track: &TrackSegment, contacts: &[Contact]) -> Vec<Point> {
        let radius = track.width_nm.div_euclid(2);
        let (mut at_start, mut at_end) = (false, false);
        for contact in contacts {
            let copper = self.contact_shape(*contact);
            let hit = |point: Point| !shapes_clear(&shape(vec![point], radius), &copper, 1);
            let nearest = |point: Point| copper.spine.iter().map(|p| distance(*p, point)).fold(f64::INFINITY, f64::min);
            match (hit(track.start), hit(track.end)) {
                (true, true) if matches!(contact, Contact::Pad(_)) => (at_start, at_end) = (true, true),
                (true, true) if nearest(track.start) < nearest(track.end) => at_start = true,
                (true, true) | (false, true) => at_end = true,
                (true, false) => at_start = true,
                (false, false) => {}
            }
        }
        [(at_start, track.start), (at_end, track.end)].into_iter().filter(|(held, _)| !held).map(|(_, p)| p).collect()
    }

    /// Exact octilinear points of `track` where it meets `contact`, each with
    /// a full minimum-width neck to the copper there.
    fn joints(&self, track: &TrackSegment, contact: Contact) -> Vec<Point> {
        let (dx, dy) = (track.end.x_nm - track.start.x_nm, track.end.y_nm - track.start.y_nm);
        let steps = dx.abs().max(dy.abs());
        if steps == 0 || (dx != 0 && dy != 0 && dx.abs() != dy.abs()) {
            return Vec::new();
        }
        let (ux, uy) = (dx.signum(), dy.signum());
        let at = |step: i64| Point { x_nm: track.start.x_nm + ux * step, y_nm: track.start.y_nm + uy * step };
        let project = |p: Point| {
            let along = (p.x_nm - track.start.x_nm) * ux + (p.y_nm - track.start.y_nm) * uy;
            at(along.div_euclid(ux.abs() + uy.abs()).clamp(0, steps))
        };
        let radius = track.width_nm.div_euclid(2);
        let neck = self.board.rules.minimum_track_width_nm;
        let joined = |other: i64, gap: f64| gap < other as f64 && neck_width(radius, other, gap) >= neck as f64;
        match contact {
            Contact::Via(i) => {
                let via = &self.vias[i];
                let point = project(via.position);
                let gap = distance(point, via.position);
                let half = via.size_nm.div_euclid(2);
                joined(half, gap).then_some(point).into_iter().collect()
            }
            Contact::Track(i) => {
                let other = &self.tracks[i];
                let half = other.width_nm.div_euclid(2);
                let mut points: Vec<Point> = [other.start, other.end]
                    .into_iter()
                    .filter_map(|end| {
                        let point = project(end);
                        let gap = distance(point, end);
                        joined(half, gap).then_some(point)
                    })
                    .collect();
                // Where the centre lines cross.
                let (ex, ey) = (other.end.x_nm - other.start.x_nm, other.end.y_nm - other.start.y_nm);
                let cross = i128::from(ux) * i128::from(ey) - i128::from(uy) * i128::from(ex);
                if cross != 0 {
                    let (px, py) = (other.start.x_nm - track.start.x_nm, other.start.y_nm - track.start.y_nm);
                    let along = i128::from(px) * i128::from(ey) - i128::from(py) * i128::from(ex);
                    let off = i128::from(px) * i128::from(uy) - i128::from(py) * i128::from(ux);
                    let (along, off) = if cross < 0 { (-along, -off) } else { (along, off) };
                    if along % cross.abs() == 0
                        && (0..=i128::from(steps) * cross.abs()).contains(&along)
                        && (0..=cross.abs()).contains(&off)
                    {
                        points.push(at((along / cross.abs()) as i64));
                    }
                }
                points
            }
            Contact::Pad(i) => {
                let pad = &self.pads[i].1;
                let count = pad.spine.len() as i64;
                let centre = Point {
                    x_nm: pad.spine.iter().map(|p| p.x_nm).sum::<i64>().div_euclid(count),
                    y_nm: pad.spine.iter().map(|p| p.y_nm).sum::<i64>().div_euclid(count),
                };
                let point = project(centre);
                circle_inside_shape(point, neck.div_euclid(2), pad).then_some(point).into_iter().collect()
            }
        }
    }

    /// Whether replacing `self.tracks[index]` keeps every pad group and every
    /// piece the track touched together.
    fn keeps_groups(
        &self,
        index: usize,
        contacts: &[Contact],
        replacement: Option<&TrackSegment>,
        before: &Groups,
    ) -> Result<bool> {
        let mut tracks = self.tracks.clone();
        match replacement {
            Some(track) => tracks[index] = track.clone(),
            None => {
                tracks.remove(index);
            }
        }
        let after = self.groups(&tracks, &self.vias)?;
        if before.pads != after.pads {
            return Ok(false);
        }
        let node = |contact: &Contact, removed: bool| match contact {
            Contact::Track(i) => Some(format!("track:{}", if removed && *i > index { i - 1 } else { *i })),
            Contact::Via(i) => Some(format!("via:{i}")),
            Contact::Pad(_) => None,
        };
        let mut pairs: Vec<(String, String)> = before.pads.iter().map(|pad| (pad.clone(), pad.clone())).collect();
        pairs.extend(contacts.iter().filter_map(|c| Some((node(c, false)?, node(c, replacement.is_none())?))));
        // Every piece keeps its group: the two groupings match one to one.
        let (mut forward, mut backward) = (BTreeMap::new(), BTreeMap::new());
        for (old, new) in &pairs {
            let (Some(old), Some(new)) = (before.roots.get(old), after.roots.get(new)) else { return Ok(false) };
            if forward.insert(old, new).is_some_and(|other| other != new)
                || backward.insert(new, old).is_some_and(|other| other != old)
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Shorten or remove loose owned tracks until none can change.
    fn trim(&mut self, owned: &mut Multiset<TrackSegment>, held: &dyn Fn(&TrackSegment) -> bool) -> Result<bool> {
        let mut settled: IndexSet<TrackSegment> = IndexSet::new();
        let mut changed = false;
        for _ in 0..MAXIMUM_STEPS {
            let mut step = None;
            for (index, track) in self.tracks.iter().enumerate() {
                if owned.get(track).copied().unwrap_or(0) <= 0 || settled.contains(track) || held(track) {
                    continue;
                }
                let contacts = self.contacts(index, track);
                let loose = self.loose_ends(track, &contacts);
                if loose.is_empty() {
                    continue;
                }
                let before = self.groups(&self.tracks, &self.vias)?;
                // The longest piece between two contacts first, then none.
                let points: BTreeSet<Point> = contacts.iter().flat_map(|c| self.joints(track, *c)).collect();
                let mut ordered: Vec<Point> = points.into_iter().collect();
                ordered.sort_by(|a, b| distance(*a, track.start).total_cmp(&distance(*b, track.start)));
                let mut trials: Vec<Option<TrackSegment>> = Vec::new();
                if let (Some(first), Some(last)) = (ordered.first(), ordered.last())
                    && first != last
                {
                    let start = if loose.contains(&track.start) { *first } else { track.start };
                    let end = if loose.contains(&track.end) { *last } else { track.end };
                    let piece = TrackSegment { start, end, ..track.clone() };
                    let clean = start != end
                        && piece != *track
                        && self.loose_ends(&piece, &self.contacts(index, &piece)).is_empty();
                    trials.extend(clean.then_some(Some(piece)));
                }
                trials.push(None);
                for trial in trials {
                    if self.keeps_groups(index, &contacts, trial.as_ref(), &before)? {
                        step = Some((index, trial));
                        break;
                    }
                }
                if step.is_some() {
                    break;
                }
                settled.insert(track.clone());
            }
            let Some((index, replacement)) = step else { break };
            let old = self.tracks[index].clone();
            if let Some(count) = owned.get_mut(&old) {
                *count -= 1;
            }
            match replacement {
                Some(track) => {
                    *owned.entry(track.clone()).or_insert(0) += 1;
                    self.tracks[index] = track;
                }
                None => {
                    self.tracks.remove(index);
                }
            }
            settled.clear();
            changed = true;
        }
        Ok(changed)
    }
}

fn general_nets(board: &PhysicalBoard) -> impl Iterator<Item = &PhysicalNet> {
    let critical: IndexSet<&str> =
        board.net_routing_rules.iter().filter(|r| r.kind != RouteKind::General).map(|r| r.net.as_str()).collect();
    board.nets.iter().filter(move |net| !critical.contains(net.name.as_str()))
}

fn net_copper<'a>(board: &'a PhysicalBoard, net: &'a PhysicalNet) -> NetCopper<'a> {
    NetCopper {
        board,
        net,
        pads: net_pad_shapes(board, &net.name),
        tracks: board.tracks.iter().filter(|t| t.net == net.name).cloned().collect(),
        vias: board.vias.iter().filter(|v| v.net == net.name).cloned().collect(),
    }
}

fn with_net_copper(board: &PhysicalBoard, changed: IndexMap<String, (Vec<TrackSegment>, Vec<Via>)>) -> PhysicalBoard {
    let mut result = board.clone();
    result.tracks.retain(|t| !changed.contains_key(&t.net));
    result.vias.retain(|v| !changed.contains_key(&v.net));
    for (tracks, vias) in changed.into_values() {
        result.tracks.extend(tracks);
        result.vias.extend(vias);
    }
    result
}

/// Shorten tracks of ordinary and plane nets that run past their last contact
/// and remove those that lead nowhere. `protected` occurrences, critical nets
/// and tracks that touch a pour of their own net stay, and so does every net
/// whose length, via or skew budget would get worse.
pub fn trim_loose_ends(
    board: &PhysicalBoard,
    protected: &Multiset<TrackSegment>,
) -> Result<(PhysicalBoard, Vec<String>)> {
    let mut changed: IndexMap<String, (Vec<TrackSegment>, Vec<Via>)> = IndexMap::new();
    for net in general_nets(board) {
        let mut copper = net_copper(board, net);
        let mut owned = subtract(&multiset(&copper.tracks), protected);
        if !owned.values().any(|count| *count > 0) {
            continue;
        }
        let pours: Vec<_> = board.zones.iter().filter(|zone| zone.net == net.name).collect();
        let held = |track: &TrackSegment| {
            let own = shape(vec![track.start, track.end], track.width_nm.div_euclid(2)).bounds;
            pours.iter().any(|zone| {
                zone.layers.contains(&track.layer) && own.intersects(copper_physical::geometry::bounds(&zone.outer))
            })
        };
        if copper.trim(&mut owned, &held)? {
            changed.insert(net.name.clone(), (copper.tracks, copper.vias));
        }
    }
    while !changed.is_empty() {
        let result = with_net_copper(board, changed.clone());
        let Some(worse) = crate::filled_feedback::cleanup_budget_regressions(board, &result)? else {
            return Ok((result, changed.into_keys().collect()));
        };
        let before = changed.len();
        changed.retain(|name, _| !worse.contains(name));
        if changed.len() == before {
            break;
        }
    }
    Ok((board.clone(), Vec::new()))
}

/// What a finished ordinary route left of the reserved exits.
pub(crate) struct UnusedEscapes {
    /// The routed board without the unused exit copper.
    pub(crate) routed: PhysicalBoard,
    /// The exit copper still needed: whole for nets that are not connected.
    pub(crate) tracks: Vec<TrackSegment>,
    pub(crate) vias: Vec<Via>,
    pub(crate) freed_vias: usize,
    pub(crate) nets: Vec<String>,
}

/// Split the exits `tracks`/`vias` into what `routed` needs and what it does
/// not. None when every exit is in use. Only connected ordinary nets give
/// copper back, and each stays connected without it.
pub(crate) fn unused_escapes(
    routed: &PhysicalBoard,
    tracks: &[TrackSegment],
    vias: &[Via],
) -> Result<Option<UnusedEscapes>> {
    let zone_nets: IndexSet<&str> = routed.zones.iter().map(|zone| zone.net.as_str()).collect();
    let (mut kept_tracks, mut kept_vias) = (Vec::new(), Vec::new());
    let mut changed: IndexMap<String, (Vec<TrackSegment>, Vec<Via>)> = IndexMap::new();
    let ordinary: IndexMap<&str, &PhysicalNet> = general_nets(routed).map(|net| (net.name.as_str(), net)).collect();
    let names: BTreeSet<&str> =
        tracks.iter().map(|t| t.net.as_str()).chain(vias.iter().map(|v| v.net.as_str())).collect();
    for name in names {
        let own_tracks: Vec<TrackSegment> = tracks.iter().filter(|t| t.net == name).cloned().collect();
        let own_vias: Vec<Via> = vias.iter().filter(|v| v.net == name).cloned().collect();
        let connected = |groups: &Groups| {
            let mut roots = groups.pads.iter().map(|pad| groups.roots.get(pad));
            let first = roots.next().flatten();
            first.is_some() && roots.all(|root| root == first)
        };
        let Some(net) = ordinary.get(name).filter(|_| !zone_nets.contains(name)) else {
            kept_tracks.extend(own_tracks);
            kept_vias.extend(own_vias);
            continue;
        };
        let mut copper = net_copper(routed, net);
        if !connected(&copper.groups(&copper.tracks, &copper.vias)?) {
            kept_tracks.extend(own_tracks);
            kept_vias.extend(own_vias);
            continue;
        }
        let (mut owned_tracks, mut left_vias) = (multiset(&own_tracks), Vec::new());
        let mut any = false;
        // Vias first: they block every layer, and their stubs go with them.
        for via in own_vias {
            let Some(at) = copper.vias.iter().position(|item| *item == via) else { continue };
            copper.vias.remove(at);
            if connected(&copper.groups(&copper.tracks, &copper.vias)?) {
                any = true;
            } else {
                copper.vias.insert(at, via.clone());
                left_vias.push(via);
            }
        }
        for track in &own_tracks {
            let Some(at) = copper.tracks.iter().position(|item| item == track) else { continue };
            copper.tracks.remove(at);
            if connected(&copper.groups(&copper.tracks, &copper.vias)?) {
                any = true;
                *owned_tracks.get_mut(track).expect("an owned track") -= 1;
            } else {
                copper.tracks.insert(at, track.clone());
            }
        }
        any |= copper.trim(&mut owned_tracks, &|_| false)?;
        for (track, count) in &owned_tracks {
            for _ in 0..(*count).max(0) {
                kept_tracks.push(track.clone());
            }
        }
        kept_vias.extend(left_vias);
        if any {
            changed.insert(name.to_owned(), (copper.tracks, copper.vias));
        }
    }
    if changed.is_empty() {
        return Ok(None);
    }
    Ok(Some(UnusedEscapes {
        nets: changed.keys().cloned().collect(),
        routed: with_net_copper(routed, changed),
        freed_vias: vias.len() - kept_vias.len(),
        tracks: kept_tracks,
        vias: kept_vias,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support_routers::{board, footprint, net, pad, placement, pt, rule, track, via, zone};
    use CopperLayer::{Back, Front};

    /// One-pad J1 at (3, 6) and J2 at (17, 6) joined by net S.
    fn joined(tracks: Vec<TrackSegment>, vias: Vec<Via>) -> PhysicalBoard {
        let mut board = board(
            "loose",
            20.0,
            12.0,
            vec![footprint("one", vec![pad("1", 0.0, 0.0, 0.6, 0.6)], 1.0, 1.0)],
            vec![placement("J1", "one", 3.0, 6.0), placement("J2", "one", 17.0, 6.0)],
            vec![net("S", &[("J1", "1"), ("J2", "1")])],
        );
        (board.tracks, board.vias) = (tracks, vias);
        board
    }

    fn line(a: (f64, f64), b: (f64, f64)) -> TrackSegment {
        track("S", a, b, 0.2, Front)
    }

    fn trimmed(board: &PhysicalBoard) -> Multiset<TrackSegment> {
        multiset(&trim_loose_ends(board, &Multiset::new()).unwrap().0.tracks)
    }

    #[test]
    fn an_end_past_an_off_centre_via_is_cut_back_to_it() {
        // The via sits 0.08 mm off the exit track, which runs 1.1 mm past it.
        let barrels =
            vec![via("S", (4.0, 6.08), 0.3, 0.15, Front, Back), via("S", (17.0, 6.0), 0.3, 0.15, Front, Back)];
        let rest = [track("S", (4.0, 6.08), (4.08, 6.0), 0.2, Back), track("S", (4.08, 6.0), (17.0, 6.0), 0.2, Back)];
        let mut copper = vec![line((3.0, 6.0), (5.1, 6.0))];
        copper.extend(rest.iter().cloned());
        let mut expected = vec![line((3.0, 6.0), (4.0, 6.0))];
        expected.extend(rest);
        let mut board = joined(copper.clone(), barrels);
        // Too little copper would join the via at the cut for a 0.2 mm neck.
        board.rules.minimum_track_width_nm = 200_000;
        assert_eq!(trimmed(&board), multiset(&copper));
        board.rules.minimum_track_width_nm = 100_000;
        assert_eq!(trimmed(&board), multiset(&expected));
        // Protected copper stays.
        let (kept, nets) = trim_loose_ends(&board, &multiset(&copper)).unwrap();
        assert!(nets.is_empty() && kept == board);
    }

    #[test]
    fn an_end_past_an_off_centre_track_end_is_cut_back_to_it() {
        // Two 0.15 mm tracks meet 0.071 mm off centre: 0.132 mm of copper joins
        // them, although their round ends overlap by 0.079 mm only.
        let thin = |a, b| track("S", a, b, 0.15, Front);
        // The first ends just short of the crossing, the second runs past it.
        let near = thin((3.0, 6.0), (8.02, 6.0));
        let back = [thin((7.0, 7.12), (17.0, 7.12)), thin((17.0, 7.12), (17.0, 6.0))];
        let copper = |end| vec![near.clone(), back[0].clone(), back[1].clone(), thin((7.0, 7.12), end)];
        let mut board = joined(copper((8.62, 5.5)), Vec::new());
        board.rules.minimum_track_width_nm = 140_000;
        assert_eq!(trimmed(&board), multiset(&board.tracks));
        board.rules.minimum_track_width_nm = 90_000;
        assert_eq!(trimmed(&board), multiset(&copper((8.07, 6.05))));
    }

    #[test]
    fn the_neck_between_two_round_ends_is_their_shared_chord() {
        assert_eq!(neck_width(100, 150, 250.0), 0.0);
        assert_eq!(neck_width(100, 150, 50.0), 200.0);
        assert_eq!(neck_width(100, 100, 120.0), 160.0);
    }

    #[test]
    fn a_bent_stub_goes_and_the_connection_stays() {
        let route = line((3.0, 6.0), (17.0, 6.0));
        let copper = vec![route.clone(), line((8.0, 6.0), (8.0, 7.0)), line((8.0, 7.0), (9.0, 8.0))];
        assert_eq!(trimmed(&joined(copper, Vec::new())), multiset(&[route]));
    }

    #[test]
    fn a_plane_net_is_trimmed_only_outside_its_pour() {
        // The stub leads to a via that joins the plane: it is no loose end.
        let feed = [line((3.0, 6.0), (3.0, 8.0)), line((17.0, 6.0), (17.0, 8.0))];
        let barrels = vec![via("S", (3.0, 8.0), 0.3, 0.15, Front, Back), via("S", (17.0, 8.0), 0.3, 0.15, Front, Back)];
        let mut copper = feed.to_vec();
        copper.push(line((3.0, 8.0), (3.0, 9.0)));
        let outline = |y0: f64| vec![pt(1.0, y0), pt(19.0, y0), pt(19.0, 11.0), pt(1.0, 11.0)];
        let mut board = joined(copper.clone(), barrels);
        board.zones = vec![zone("plane", "S", &[Back], outline(1.0))];
        assert_eq!(trimmed(&board), multiset(&feed));
        board.zones.push(zone("pour", "S", &[Front], outline(8.5)));
        assert_eq!(trimmed(&board), multiset(&copper));
    }

    #[test]
    fn exits_a_route_did_not_use_are_given_back() {
        let route = line((3.0, 6.0), (17.0, 6.0));
        let exit = line((3.0, 6.0), (3.0, 8.0));
        let part = line((17.0, 6.0), (18.5, 6.0));
        let barrel = via("S", (3.0, 8.0), 0.45, 0.2, Front, Back);
        let routed = joined(vec![exit.clone(), part.clone(), route.clone()], vec![barrel.clone()]);
        let unused = unused_escapes(&routed, &[exit.clone(), part], &[barrel.clone()]).unwrap().expect("unused exits");
        assert!(unused.tracks.is_empty() && unused.vias.is_empty() && unused.freed_vias == 1);
        assert_eq!((unused.routed.tracks, unused.routed.vias), (vec![route], Vec::new()));
        // An open net keeps its exits.
        let open = joined(vec![exit.clone()], vec![barrel.clone()]);
        assert!(unused_escapes(&open, &[exit.clone()], &[barrel.clone()]).unwrap().is_none());
        // An exit in use stays.
        let used = joined(
            vec![exit.clone(), track("S", (3.0, 8.0), (17.0, 8.0), 0.2, Back), line((17.0, 8.0), (17.0, 6.0))],
            vec![barrel.clone(), via("S", (17.0, 8.0), 0.45, 0.2, Front, Back)],
        );
        assert!(unused_escapes(&used, &[exit], &[barrel]).unwrap().is_none());
    }

    #[test]
    fn a_critical_net_is_left_alone() {
        let mut board = joined(vec![line((3.0, 6.0), (17.0, 6.0)), line((8.0, 6.0), (8.0, 7.0))], Vec::new());
        let mut item = rule("S");
        item.kind = RouteKind::Differential;
        board.net_routing_rules = vec![item];
        assert_eq!(trimmed(&board), multiset(&board.tracks));
    }

    /// `COPPER_LOOSE_FINAL` names a run's `final-board.state.json`; the result
    /// goes to `COPPER_LOOSE_OUTPUT` with the native check of the filled board.
    #[test]
    #[ignore = "requires a saved final-board state"]
    fn loose_ends_of_a_saved_board() {
        use copper_state::{StateDocument, StateValue};
        let path = |name: &str| std::path::PathBuf::from(std::env::var(name).expect(name));
        let document = StateDocument::read(&std::fs::read_to_string(path("COPPER_LOOSE_FINAL")).unwrap()).unwrap();
        let value = match &document.value {
            StateValue::Map { entries, .. } => entries
                .iter()
                .find(|(key, _)| matches!(key, StateValue::Str(key) if key == "board"))
                .map_or(&document.value, |(_, value)| value),
            value => value,
        };
        let board = copper_pcb::state_codec::board(value).unwrap();
        let started = std::time::Instant::now();
        let (result, nets) = trim_loose_ends(&board, &Multiset::new()).unwrap();
        let length = |board: &PhysicalBoard| {
            board.tracks.iter().map(crate::routing_metrics::track_length_nm).sum::<i64>() as f64 / 1e6
        };
        eprintln!("{:?}: {} -> {} mm, nets {nets:?}", started.elapsed(), length(&board), length(&result));
        let native = std::path::Path::new("native");
        let checked =
            crate::plane_verify::verify_filled_planes(&result, native, 10, Some(&path("COPPER_LOOSE_OUTPUT"))).unwrap();
        for finding in &checked.native_findings {
            eprintln!("{} {:?}", finding.kind, finding.items.iter().map(|i| &i.net).collect::<Vec<_>>());
        }
        eprintln!("violations {} unconnected {}", checked.other_violation_count, checked.unconnected_count);
        assert_eq!(checked.unconnected_count, 0);
    }
}
