//! Routed-length budgets in placement: a net with a `max_length` routing
//! rule (a converter's switch node, a crystal or RF feed) can only meet it if
//! its pads are placed within reach of each other.
//!
//! The estimate is the length of the net's octilinear minimum spanning tree
//! over its placed pad centres, held against the budget less a twentieth in
//! reserve ([`planning_budget`]). The rectilinear tree is too pessimistic (on
//! BysseControl-32's hand layout the switch node is 19.1 mm against its 16 mm
//! budget, which the routed board meets) and the Euclidean one too
//! optimistic (a free variant estimated at 15.3 mm routed at 16.12 mm). The excess
//! over the budget joins the first `fast_score` term and the first entry of
//! the quality vector, next to the relative constraint penalty, so
//! legalization, refinement and candidate selection pull the net together
//! before anything else. It is not a hard placement constraint: a candidate
//! that cannot meet a budget is still a candidate, and the excess is
//! reported as `length_budget_excess_nm`. A board without budgets, or whose
//! estimates are within them, plans exactly as before.

use indexmap::IndexMap;

use copper_pcb::Result;
use copper_pcb::board::PhysicalBoard;

use copper_physical::pyfloat::round_int;

use crate::metrics::net_points;
use crate::scene::{Poses, Scene};

/// The nets with a routed-length budget.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LengthBudgets {
    /// `(net index, maximum routed length)`, in board net order.
    pub nets: Vec<(usize, i64)>,
    /// Per component, the indexes into `nets` of the budgets its pads take part in.
    pub components: IndexMap<String, Vec<usize>>,
}

impl LengthBudgets {
    pub fn new(board: &PhysicalBoard) -> Self {
        let mut result = LengthBudgets::default();
        for (index, net) in board.nets.iter().enumerate() {
            let Some(maximum) =
                board.net_routing_rules.iter().filter(|r| r.net == net.name).find_map(|r| r.max_length_nm)
            else {
                continue;
            };
            if net.pads.len() < 2 {
                continue;
            }
            let slot = result.nets.len();
            result.nets.push((index, maximum));
            for pad in &net.pads {
                let entry = result.components.entry(pad.component.clone()).or_default();
                if !entry.contains(&slot) {
                    entry.push(slot);
                }
            }
        }
        result
    }
}

/// The octilinear spanning-tree length of a net's placed pad centres
/// (Prim's tree, ties by pad order): each edge is the shortest path with
/// horizontal, vertical and 45-degree segments.
pub fn estimated_length(scene: &Scene, placements: &Poses, net_index: usize) -> Result<i64> {
    let points = net_points(scene, placements, net_index)?;
    if points.len() < 2 {
        return Ok(0);
    }
    let distance = |a: usize, b: usize| {
        let (a, b) = (points[a].1, points[b].1);
        let (dx, dy) = ((a.x_nm - b.x_nm).abs() as f64, (a.y_nm - b.y_nm).abs() as f64);
        dx.max(dy) + (std::f64::consts::SQRT_2 - 1.0) * dx.min(dy)
    };
    let mut best: Vec<f64> = (0..points.len()).map(|i| distance(0, i)).collect();
    let mut connected = vec![false; points.len()];
    connected[0] = true;
    let mut total = 0.0;
    for _ in 1..points.len() {
        let mut next: Option<usize> = None;
        for index in 0..points.len() {
            if !connected[index] && next.is_none_or(|n| best[index] < best[n]) {
                next = Some(index);
            }
        }
        let next = next.expect("an unconnected pad");
        connected[next] = true;
        total += best[next];
        for index in 0..points.len() {
            if !connected[index] {
                best[index] = best[index].min(distance(next, index));
            }
        }
    }
    Ok(round_int(total))
}

/// The part of a budget the estimate may use: routed trees run a little
/// over their octilinear spanning tree (jogs onto the routing grid, pad
/// entries), so a twentieth of the budget is kept in reserve.
pub fn planning_budget(maximum: i64) -> i64 {
    maximum - maximum.div_euclid(BUDGET_RESERVE_DIVISOR)
}

/// [`planning_budget`] keeps `1 / BUDGET_RESERVE_DIVISOR` of a budget in reserve.
const BUDGET_RESERVE_DIVISOR: i64 = 20;

fn excess(scene: &Scene, placements: &Poses, slots: impl Iterator<Item = usize>) -> Result<i64> {
    let budgets = scene.length_budgets();
    let mut total = 0;
    for slot in slots {
        let (net, maximum) = budgets.nets[slot];
        total += (estimated_length(scene, placements, net)? - planning_budget(maximum)).max(0);
    }
    Ok(total)
}

/// `length_budget_excess_nm`: the summed excess of every budgeted net's
/// estimate over its maximum length; zero on a board without budgets.
pub fn length_budget_excess_nm(scene: &Scene, placements: &Poses) -> Result<i64> {
    let count = scene.length_budgets().nets.len();
    if count == 0 {
        return Ok(0);
    }
    excess(scene, placements, 0..count)
}

/// The excess of the budgets `reference` takes part in.
pub fn component_excess_nm(scene: &Scene, placements: &Poses, reference: &str) -> Result<i64> {
    match scene.length_budgets().components.get(reference) {
        Some(slots) => excess(scene, placements, slots.iter().copied()),
        None => Ok(0),
    }
}

/// Origins that bring `pose`'s pad on each over-budget net it takes part in
/// (at `pose`'s rotation) within half the budget of that net's nearest other
/// placed pad or of the centroid of its other placed pads (a part at the end
/// of a chain may belong in the middle), on the `grid`, nearest `pose` first,
/// at most `limit`.
/// Refinement offers them, since its ordinary moves are local and the
/// analytical pull balances against the part's other connections.
pub fn reaching_origins(
    scene: &Scene,
    placements: &Poses,
    pose: &copper_pcb::board::Placement,
    grid: i64,
    limit: usize,
) -> Result<Vec<copper_physical::Point>> {
    use copper_physical::Point;
    let budgets = scene.length_budgets();
    let Some(slots) = budgets.components.get(&pose.reference) else { return Ok(Vec::new()) };
    let grid = grid.max(1);
    let mut origins: Vec<(i64, Point)> = Vec::new();
    for &slot in slots {
        let (net_index, maximum) = budgets.nets[slot];
        if estimated_length(scene, placements, net_index)? <= planning_budget(maximum) {
            continue;
        }
        let net = &scene.board.nets[net_index];
        let Some(own) = net.pads.iter().find(|p| p.component == pose.reference) else { continue };
        let at = scene.pad_position(pose, &own.pad)?;
        let offset = Point::new(at.x_nm - pose.position.x_nm, at.y_nm - pose.position.y_nm);
        let mut nearest: Option<(i64, Point)> = None;
        let mut others: Vec<Point> = Vec::new();
        for pad in net.pads.iter().filter(|p| p.component != pose.reference) {
            let Some(other) = placements.get(&pad.component) else { continue };
            let point = scene.pad_position(other, &pad.pad)?;
            others.push(point);
            let distance = (point.x_nm - at.x_nm).abs() + (point.y_nm - at.y_nm).abs();
            if nearest.is_none_or(|(d, p)| (distance, point.y_nm, point.x_nm) < (d, p.y_nm, p.x_nm)) {
                nearest = Some((distance, point));
            }
        }
        let Some((_, nearest)) = nearest else { continue };
        let count = others.len() as i64;
        let centroid = Point::new(
            others.iter().map(|p| p.x_nm).sum::<i64>().div_euclid(count),
            others.iter().map(|p| p.y_nm).sum::<i64>().div_euclid(count),
        );
        let radius = (maximum / 2).div_euclid(grid) * grid;
        for target in [nearest, centroid] {
            let mut dy = -radius;
            while dy <= radius {
                let mut dx = -radius;
                while dx <= radius {
                    if dx.abs() + dy.abs() <= radius {
                        let x = (target.x_nm + dx - offset.x_nm).div_euclid(grid) * grid;
                        let y = (target.y_nm + dy - offset.y_nm).div_euclid(grid) * grid;
                        let distance = (x - pose.position.x_nm).abs() + (y - pose.position.y_nm).abs();
                        origins.push((distance, Point::new(x, y)));
                    }
                    dx += grid;
                }
                dy += grid;
            }
        }
    }
    origins.sort_by_key(|(distance, point)| (*distance, point.y_nm, point.x_nm));
    origins.dedup_by_key(|(_, point)| *point);
    Ok(origins.into_iter().take(limit).map(|(_, point)| point).collect())
}
