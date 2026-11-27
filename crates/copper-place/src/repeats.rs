//! Inferred repeat structure (placement structure plan, step S1b): identical
//! parts in identical circuit roles, found from connectivity alone, and the
//! channels they form.
//!
//! A flat source (no modules) carries no placement groups, so a board with 32
//! copies of one output stage written out by hand has nothing for the row
//! structure of S0/S1 to work on. This module recovers the repetition from the
//! physical board's footprints, values and nets, without names, selectors or
//! new syntax:
//!
//! - Every component gets a connectivity signature, refined for at most
//!   [`REPEAT_ROUNDS`] rounds (Weisfeiler-Lehman colour refinement). Components
//!   whose final signatures agree form an equivalence class; a class with at
//!   least [`MIN_REPEAT`] members is a *repeat class*.
//! - A net is *shared* (ground, a supply, a bank rail) when it connects at
//!   least [`MIN_REPEAT`] pads of one role; otherwise it is *private*. A
//!   component is a *hub* (a multi-channel driver, the controller) when it
//!   reaches at least [`MIN_REPEAT`] members of one coarse class through at
//!   least as many of its own pads. Shared nets and hubs are where repeated
//!   copies attach to the rest of the board; they differ per copy, so they are
//!   described by fixed descriptors that never carry per-copy detail.
//! - A *channel* is a connected set of non-hub repeat-class members linked by
//!   private nets. Channels with the same multiset of classes are *replicas*;
//!   their members correspond slot by slot (class, then reference order).
//!
//! The exact rule is in `docs/placement-internals.md`, "Inferred repeat
//! structure". Detection is computed once per board (`Scene::repeats`) and is
//! independent of the order of placements, nets and pads on the board.

use std::collections::BTreeSet;

use indexmap::IndexMap;

use copper_pcb::board::PhysicalBoard;

/// The fewest members of a repeat class, and the fewest same-role pads that
/// make a net shared or same-class neighbours that make a component a hub.
pub const MIN_REPEAT: usize = 3;

/// At most this many refinement rounds; refinement stops earlier once a round
/// splits no class.
pub const REPEAT_ROUNDS: usize = 4;

/// A pad as signatures see it: its number's rank among the board's pad
/// numbers, or `None` on a two-pad footprint, whose pads are interchangeable
/// (the physical board has no polarity data; see `structure::orientation_key`).
type Pad = Option<u32>;

/// Another endpoint of a private net: `(hub, label, pad)`. A hub is described
/// by its initial label without a pad, so per-copy pins of a shared driver do
/// not tell copies apart.
type Endpoint = (bool, usize, Pad);

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum NetDescriptor {
    /// A shared net, by the rank of its fixed endpoint-role multiset.
    Shared(usize),
    /// A private net: the other endpoints, sorted.
    Private(Vec<Endpoint>),
}

/// The inferred repeat structure of one board. Placement-independent.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RepeatStructure {
    /// Repeat classes, members sorted by reference, classes ordered by their
    /// first member.
    pub classes: Vec<RepeatClass>,
    /// Channels of at least two members, ordered by their first member
    /// reference.
    pub channels: Vec<Channel>,
    /// Channels with the same classes slot by slot: indices into `channels`,
    /// at least two per set, the first being the prototype for replication.
    pub replica_sets: Vec<Vec<usize>>,
    /// Hub components, sorted.
    pub hubs: Vec<String>,
    /// Nets classified as shared.
    pub shared_net_count: usize,
    /// Refinement rounds run in the pad-aware pass.
    pub rounds: usize,
}

/// Components with the same footprint, value and connectivity signature.
#[derive(Clone, Debug, PartialEq)]
pub struct RepeatClass {
    pub footprint: String,
    pub value: String,
    /// Sorted references.
    pub members: Vec<String>,
}

/// A connected set of non-hub repeat members linked by private nets.
#[derive(Clone, Debug, PartialEq)]
pub struct Channel {
    /// Members in slot order: by class index, then by reference.
    pub members: Vec<String>,
    /// The class index of each slot.
    pub classes: Vec<usize>,
    /// The index of its replica set in [`RepeatStructure::replica_sets`].
    pub replica_set: Option<usize>,
}

impl RepeatStructure {
    pub fn is_empty(&self) -> bool {
        self.classes.is_empty()
    }

    pub fn member_count(&self) -> usize {
        self.classes.iter().map(|c| c.members.len()).sum()
    }
}

struct Component {
    /// `(pad, net, endpoint index in that net)` for each netted pad.
    pads: Vec<(Pad, usize, usize)>,
    two_pad: bool,
}

struct Net {
    endpoints: Vec<(usize, Pad)>,
    shared: Option<usize>,
}

/// Dense ranks of `items` in sorted order and the number of distinct items.
fn ranks<T: Ord>(items: &[T]) -> (Vec<usize>, usize) {
    let mut sorted: Vec<&T> = items.iter().collect();
    sorted.sort();
    sorted.dedup();
    let labels = items.iter().map(|item| sorted.binary_search(&item).expect("ranked")).collect();
    (labels, sorted.len())
}

/// Colour refinement from `start`: each round a component's new label is the
/// rank of (its label, its sorted pad descriptors); stops when a round splits
/// no class or after [`REPEAT_ROUNDS`]. Returns the labels and rounds run.
fn refine(
    components: &[Component],
    nets: &[Net],
    start: Vec<usize>,
    endpoint: impl Fn(&[usize], usize, Pad) -> Endpoint,
) -> (Vec<usize>, usize) {
    let mut labels = start;
    let mut count = ranks(&labels).1;
    let mut rounds = 0;
    while rounds < REPEAT_ROUNDS {
        let signatures: Vec<(usize, Vec<(Pad, NetDescriptor)>)> = components
            .iter()
            .enumerate()
            .map(|(index, component)| {
                let mut pads: Vec<(Pad, NetDescriptor)> = component
                    .pads
                    .iter()
                    .map(|(pad, net, own)| {
                        let net = &nets[*net];
                        let descriptor = match net.shared {
                            Some(id) => NetDescriptor::Shared(id),
                            None => {
                                let mut others: Vec<Endpoint> = net
                                    .endpoints
                                    .iter()
                                    .enumerate()
                                    .filter(|(position, _)| position != own)
                                    .map(|(_, (other, other_pad))| endpoint(&labels, *other, *other_pad))
                                    .collect();
                                others.sort();
                                NetDescriptor::Private(others)
                            }
                        };
                        (*pad, descriptor)
                    })
                    .collect();
                pads.sort();
                (labels[index], pads)
            })
            .collect();
        let (next, next_count) = ranks(&signatures);
        rounds += 1;
        labels = next;
        if next_count == count {
            break;
        }
        count = next_count;
    }
    (labels, rounds)
}

/// `infer_repeats`: the repeat classes, channels and replica sets of `board`.
pub fn infer_repeats(board: &PhysicalBoard) -> RepeatStructure {
    // Components in reference order, so nothing depends on board order.
    let mut placements: Vec<&copper_pcb::board::Placement> = board.placements.iter().collect();
    placements.sort_by(|a, b| a.reference.cmp(&b.reference));
    placements.dedup_by(|a, b| a.reference == b.reference);
    let index: IndexMap<&str, usize> = placements.iter().enumerate().map(|(i, p)| (p.reference.as_str(), i)).collect();
    let two_pad: Vec<bool> =
        placements.iter().map(|p| board.footprints.get(&p.footprint).is_some_and(|f| f.pads.len() == 2)).collect();
    let (initial, _) = ranks(&placements.iter().map(|p| (p.footprint.as_str(), p.value.as_str())).collect::<Vec<_>>());

    // Pad numbers ranked over the multi-pad parts that use them.
    let mut pad_names: Vec<&str> = board
        .nets
        .iter()
        .flat_map(|net| net.pads.iter())
        .filter(|pad| index.get(pad.component.as_str()).is_some_and(|i| !two_pad[*i]))
        .map(|pad| pad.pad.as_str())
        .collect();
    pad_names.sort_unstable();
    pad_names.dedup();
    let pad_of = |component: usize, name: &str| -> Pad {
        if two_pad[component] { None } else { pad_names.binary_search(&name).ok().map(|i| i as u32) }
    };

    let mut components: Vec<Component> =
        two_pad.iter().map(|two| Component { pads: Vec::new(), two_pad: *two }).collect();
    let mut nets: Vec<Net> = Vec::new();
    let mut roles_of_shared: Vec<Vec<(usize, Pad)>> = Vec::new();
    for net in &board.nets {
        let mut seen: BTreeSet<(usize, &str)> = BTreeSet::new();
        let mut endpoints = Vec::new();
        for pad in &net.pads {
            let Some(&component) = index.get(pad.component.as_str()) else { continue };
            if seen.insert((component, pad.pad.as_str())) {
                endpoints.push((component, pad_of(component, &pad.pad)));
            }
        }
        if endpoints.is_empty() {
            continue;
        }
        // Shared: some role (initial label, pad) occurs at MIN_REPEAT or more pads.
        let mut roles: Vec<(usize, Pad)> = endpoints.iter().map(|(c, pad)| (initial[*c], *pad)).collect();
        roles.sort();
        let shared = roles.chunk_by(|a, b| a == b).any(|run| run.len() >= MIN_REPEAT);
        let net_index = nets.len();
        for (position, (component, pad)) in endpoints.iter().enumerate() {
            components[*component].pads.push((*pad, net_index, position));
        }
        let shared = if shared {
            roles_of_shared.push(roles);
            Some(roles_of_shared.len() - 1)
        } else {
            None
        };
        nets.push(Net { endpoints, shared });
    }
    // Shared descriptors become ranks of their role multisets, which are
    // independent of net order.
    let (shared_ranks, _) = ranks(&roles_of_shared);
    for net in &mut nets {
        net.shared = net.shared.map(|i| shared_ranks[i]);
    }
    let shared_net_count = roles_of_shared.len();
    // A component takes part only when some pad shares its net with another pad.
    let connected: Vec<bool> =
        components.iter().map(|c| c.pads.iter().any(|(_, net, _)| nets[*net].endpoints.len() >= 2)).collect();

    // Coarse pass: other endpoints by label only, no hubs yet.
    let (coarse, _) = refine(&components, &nets, initial.clone(), |labels, other, _| (false, labels[other], None));
    let mut coarse_size: IndexMap<usize, usize> = IndexMap::new();
    for (component, label) in coarse.iter().enumerate() {
        if connected[component] {
            *coarse_size.entry(*label).or_default() += 1;
        }
    }
    let hub: Vec<bool> = components
        .iter()
        .enumerate()
        .map(|(component, own)| {
            if own.two_pad {
                return false;
            }
            let mut reach: IndexMap<usize, (BTreeSet<Pad>, BTreeSet<usize>)> = IndexMap::new();
            for (pad, net, position) in &own.pads {
                let net = &nets[*net];
                if net.shared.is_some() {
                    continue;
                }
                for (other_position, (other, _)) in net.endpoints.iter().enumerate() {
                    if other_position == *position || *other == component {
                        continue;
                    }
                    let entry = reach.entry(coarse[*other]).or_default();
                    entry.0.insert(*pad);
                    entry.1.insert(*other);
                }
            }
            reach.iter().any(|(label, (pads, members))| {
                coarse_size.get(label).copied().unwrap_or(0) >= MIN_REPEAT
                    && pads.len() >= MIN_REPEAT
                    && members.len() >= MIN_REPEAT
            })
        })
        .collect();

    // Pad-aware pass: other endpoints by label and pad; hubs by their fixed
    // initial label only.
    let (labels, rounds) = refine(&components, &nets, initial.clone(), |labels, other, pad| {
        if hub[other] { (true, initial[other], None) } else { (false, labels[other], pad) }
    });

    let mut by_label: IndexMap<usize, Vec<usize>> = IndexMap::new();
    for (component, label) in labels.iter().enumerate() {
        if connected[component] {
            by_label.entry(*label).or_default().push(component);
        }
    }
    let mut members: Vec<Vec<usize>> = by_label.into_values().filter(|m| m.len() >= MIN_REPEAT).collect();
    // Members are already in reference order; order classes by first member.
    members.sort_by_key(|m| m[0]);
    let mut class_of: Vec<Option<usize>> = vec![None; placements.len()];
    for (class, list) in members.iter().enumerate() {
        for component in list {
            class_of[*component] = Some(class);
        }
    }
    let classes: Vec<RepeatClass> = members
        .iter()
        .map(|list| RepeatClass {
            footprint: placements[list[0]].footprint.clone(),
            value: placements[list[0]].value.clone(),
            members: list.iter().map(|c| placements[*c].reference.clone()).collect(),
        })
        .collect();

    // Channels: non-hub class members joined by private nets.
    let mut parent: Vec<usize> = (0..placements.len()).collect();
    fn find(parent: &mut [usize], mut x: usize) -> usize {
        while parent[x] != x {
            parent[x] = parent[parent[x]];
            x = parent[x];
        }
        x
    }
    let in_channel = |c: usize| class_of[c].is_some() && !hub[c];
    for net in nets.iter().filter(|n| n.shared.is_none()) {
        let mut first: Option<usize> = None;
        for (component, _) in &net.endpoints {
            if !in_channel(*component) {
                continue;
            }
            match first {
                None => first = Some(*component),
                Some(root) => {
                    let (a, b) = (find(&mut parent, root), find(&mut parent, *component));
                    if a != b {
                        parent[a.max(b)] = a.min(b);
                    }
                }
            }
        }
    }
    let mut groups: IndexMap<usize, Vec<usize>> = IndexMap::new();
    for component in (0..placements.len()).filter(|c| in_channel(*c)) {
        let root = find(&mut parent, component);
        groups.entry(root).or_default().push(component);
    }
    let mut channel_members: Vec<Vec<usize>> = groups.into_values().filter(|g| g.len() >= 2).collect();
    channel_members.sort_by_key(|g| g[0]);
    let mut channels: Vec<Channel> = channel_members
        .iter()
        .map(|list| {
            let mut slots: Vec<(usize, usize)> = list.iter().map(|c| (class_of[*c].expect("member"), *c)).collect();
            slots.sort();
            Channel {
                members: slots.iter().map(|(_, c)| placements[*c].reference.clone()).collect(),
                classes: slots.iter().map(|(class, _)| *class).collect(),
                replica_set: None,
            }
        })
        .collect();
    let mut kinds: IndexMap<Vec<usize>, Vec<usize>> = IndexMap::new();
    for (index, channel) in channels.iter().enumerate() {
        kinds.entry(channel.classes.clone()).or_default().push(index);
    }
    let replica_sets: Vec<Vec<usize>> = kinds.into_values().filter(|set| set.len() >= 2).collect();
    for (set, list) in replica_sets.iter().enumerate() {
        for channel in list {
            channels[*channel].replica_set = Some(set);
        }
    }
    RepeatStructure {
        classes,
        channels,
        replica_sets,
        hubs: (0..placements.len()).filter(|c| hub[*c]).map(|c| placements[c].reference.clone()).collect(),
        shared_net_count,
        rounds,
    }
}
