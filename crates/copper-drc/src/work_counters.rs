//! Work counters: how often, and for how long, a thread runs the whole-board
//! operations routing repeats (clearance index builds, physical DRC, exact
//! connectivity, bypass-link verification, hard-macro materialization, board
//! digests and the counted board copies).
//!
//! Telemetry only. A counter reads the clock and writes its own thread-local
//! cells; nothing a routing decision reads. The router runs on one thread, so
//! a thread's counters are its run's; worker threads (placement seeds, the
//! benchmark ladder's boards) keep their own.
//!
//! A counted call is one `Instant::now()` pair. A call of a counter made while
//! an outer call of the same counter is open (a wrapper and the function it
//! wraps, or recursion) is part of the outer call: it is neither counted nor
//! timed again. Different counters do overlap: the time of a DRC that builds
//! a connectivity graph is in both. Time is credited when the outermost call
//! returns. On `wasm32-unknown-unknown`, which has no clock, calls are counted
//! and their seconds stay zero.

use std::cell::Cell;
use std::time::Duration;

use copper_json::{Object, Value};

/// One counted whole-board operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Counter {
    /// `RoutingClearanceIndex` construction (every constructor).
    ClearanceIndex,
    /// `run_physical_drc` (every caller, including the routing wrappers).
    PhysicalDrc,
    /// `explicit_copper_connectivity`.
    Connectivity,
    /// `verified_bypass_links`.
    BypassLinks,
    /// `materialize_hard_macros`.
    HardMacros,
    /// `physical_board_digest`.
    BoardDigest,
    /// Explicit whole-board copies at the counted trial sites (not every `Clone`).
    BoardCopy,
}

impl Counter {
    pub const ALL: [Counter; 7] = [
        Counter::ClearanceIndex,
        Counter::PhysicalDrc,
        Counter::Connectivity,
        Counter::BypassLinks,
        Counter::HardMacros,
        Counter::BoardDigest,
        Counter::BoardCopy,
    ];

    /// The key of this counter in reports.
    pub fn name(self) -> &'static str {
        match self {
            Counter::ClearanceIndex => "clearance_index",
            Counter::PhysicalDrc => "physical_drc",
            Counter::Connectivity => "explicit_copper_connectivity",
            Counter::BypassLinks => "verified_bypass_links",
            Counter::HardMacros => "materialize_hard_macros",
            Counter::BoardDigest => "board_digest",
            Counter::BoardCopy => "board_copy",
        }
    }
}

const COUNTERS: usize = Counter::ALL.len();

/// Calls and wall time of one counter.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Tally {
    pub count: u64,
    pub elapsed: Duration,
}

/// Every counter's tally: the thread's running totals, or the difference of two.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Tallies([Tally; COUNTERS]);

impl Tallies {
    /// This thread's totals so far.
    pub fn current() -> Self {
        SLOTS
            .try_with(|slots| {
                let mut tallies = Tallies::default();
                for (tally, slot) in tallies.0.iter_mut().zip(slots) {
                    *tally = Tally { count: slot.count.get(), elapsed: slot.elapsed.get() };
                }
                tallies
            })
            .unwrap_or_default()
    }

    pub fn get(&self, counter: Counter) -> Tally {
        self.0[counter as usize]
    }

    /// What was added since `earlier` (an earlier `current()` of this thread).
    pub fn since(&self, earlier: &Tallies) -> Tallies {
        let mut delta = Tallies::default();
        for ((out, now), before) in delta.0.iter_mut().zip(&self.0).zip(&earlier.0) {
            out.count = now.count.saturating_sub(before.count);
            out.elapsed = now.elapsed.saturating_sub(before.elapsed);
        }
        delta
    }

    pub fn add(&mut self, other: &Tallies) {
        for (mine, theirs) in self.0.iter_mut().zip(&other.0) {
            mine.count += theirs.count;
            mine.elapsed += theirs.elapsed;
        }
    }

    /// `{"clearance_index": {"count": 3, "seconds": 0.012345}, ...}`: every
    /// counter, in `Counter::ALL` order, seconds to the microsecond.
    pub fn to_value(&self) -> Value {
        let mut document = Object::new();
        for counter in Counter::ALL {
            let tally = self.get(counter);
            let seconds = (tally.elapsed.as_secs_f64() * 1e6).round() / 1e6;
            document.insert(
                counter.name().to_owned(),
                Value::Object(Object::from([
                    ("count".to_owned(), Value::Int(tally.count.into())),
                    ("seconds".to_owned(), Value::Float(seconds)),
                ])),
            );
        }
        Value::Object(document)
    }
}

struct Slot {
    count: Cell<u64>,
    elapsed: Cell<Duration>,
    /// Open calls of this counter on this thread.
    depth: Cell<u32>,
}

impl Slot {
    const fn new() -> Self {
        Slot { count: Cell::new(0), elapsed: Cell::new(Duration::ZERO), depth: Cell::new(0) }
    }
}

thread_local! {
    static SLOTS: [Slot; COUNTERS] = const { [const { Slot::new() }; COUNTERS] };
}

/// A wall clock that reads nothing where the target has no clock.
#[derive(Clone, Copy, Debug)]
pub struct Stopwatch(clock::Started);

#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
mod clock {
    pub type Started = std::time::Instant;

    pub fn now() -> Started {
        std::time::Instant::now()
    }

    pub fn since(started: &Started) -> std::time::Duration {
        started.elapsed()
    }
}

/// `wasm32-unknown-unknown` has no `Instant::now()`: nothing is read.
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
mod clock {
    pub type Started = ();

    pub fn now() -> Started {}

    pub fn since(_: &Started) -> std::time::Duration {
        std::time::Duration::ZERO
    }
}

impl Stopwatch {
    pub fn start() -> Self {
        Stopwatch(clock::now())
    }

    pub fn elapsed(&self) -> Duration {
        clock::since(&self.0)
    }

    /// Seconds since the start, to the microsecond.
    pub fn seconds(&self) -> f64 {
        (self.elapsed().as_secs_f64() * 1e6).round() / 1e6
    }
}

/// A point in a thread's run: its wall clock and counters, to measure an
/// interval (one critical group, one pass) against.
#[derive(Clone, Copy, Debug)]
pub struct Mark {
    clock: Stopwatch,
    tallies: Tallies,
}

impl Mark {
    pub fn now() -> Self {
        Mark { clock: Stopwatch::start(), tallies: Tallies::current() }
    }

    /// Wall seconds since the mark, to the microsecond.
    pub fn seconds(&self) -> f64 {
        self.clock.seconds()
    }

    /// The counters this thread added since the mark.
    pub fn tallies(&self) -> Tallies {
        Tallies::current().since(&self.tallies)
    }
}

/// An open counted call: created by [`timed`], it adds its wall time to its
/// counter when dropped (also on unwinding).
#[must_use = "the call is timed until the guard is dropped"]
pub struct Timed {
    counter: Counter,
    /// Set only for the outermost call of the counter.
    clock: Option<Stopwatch>,
}

/// Count one call of `counter` and time it until the guard drops. A call
/// inside an open call of the same counter is neither counted nor timed.
pub fn timed(counter: Counter) -> Timed {
    let outer = SLOTS
        .try_with(|slots| {
            let slot = &slots[counter as usize];
            let depth = slot.depth.get();
            slot.depth.set(depth + 1);
            if depth == 0 {
                slot.count.set(slot.count.get() + 1);
            }
            depth == 0
        })
        .unwrap_or(false);
    Timed { counter, clock: outer.then(Stopwatch::start) }
}

/// Run `work` as one counted call of `counter`.
pub fn time<T>(counter: Counter, work: impl FnOnce() -> T) -> T {
    let _call = timed(counter);
    work()
}

impl Drop for Timed {
    fn drop(&mut self) {
        let elapsed = self.clock.map(|clock| clock.elapsed());
        let _ = SLOTS.try_with(|slots| {
            let slot = &slots[self.counter as usize];
            slot.depth.set(slot.depth.get().saturating_sub(1));
            if let Some(elapsed) = elapsed {
                slot.elapsed.set(slot.elapsed.get() + elapsed);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spin(duration: Duration) {
        let clock = Stopwatch::start();
        while clock.elapsed() < duration {
            std::hint::black_box(0);
        }
    }

    #[test]
    fn calls_are_counted_and_timed() {
        let before = Tallies::current();
        for _ in 0..3 {
            time(Counter::BoardCopy, || spin(Duration::from_millis(1)));
        }
        let delta = Tallies::current().since(&before);
        assert_eq!(delta.get(Counter::BoardCopy).count, 3);
        assert!(delta.get(Counter::BoardCopy).elapsed >= Duration::from_millis(3));
        assert_eq!(delta.get(Counter::PhysicalDrc), Tally::default());
    }

    #[test]
    fn a_nested_call_of_the_same_counter_is_part_of_the_outer_one() {
        let mark = Mark::now();
        {
            let _outer = timed(Counter::PhysicalDrc);
            spin(Duration::from_millis(2));
            {
                let _inner = timed(Counter::PhysicalDrc);
                spin(Duration::from_millis(2));
                // Another counter inside it counts on its own.
                time(Counter::Connectivity, || spin(Duration::from_millis(1)));
            }
            // Nothing is credited before the outermost call returns.
            assert_eq!(mark.tallies().get(Counter::PhysicalDrc).elapsed, Duration::ZERO);
        }
        let delta = mark.tallies();
        let drc = delta.get(Counter::PhysicalDrc);
        assert_eq!(drc.count, 1);
        assert!(drc.elapsed >= Duration::from_millis(5), "{drc:?}");
        // The outer call's time once, not the inner call's added to it.
        assert!(drc.elapsed <= mark.clock.elapsed(), "{drc:?}");
        assert_eq!(delta.get(Counter::Connectivity).count, 1);
        assert!(delta.get(Counter::Connectivity).elapsed <= drc.elapsed);
        // The guard closed: the next call counts again.
        time(Counter::PhysicalDrc, || ());
        assert_eq!(mark.tallies().get(Counter::PhysicalDrc).count, 2);
    }

    #[test]
    fn an_unwinding_call_closes_its_guard() {
        let before = Tallies::current();
        let caught = std::panic::catch_unwind(|| time(Counter::HardMacros, || panic!("rejected")));
        assert!(caught.is_err());
        time(Counter::HardMacros, || ());
        assert_eq!(Tallies::current().since(&before).get(Counter::HardMacros).count, 2);
    }

    #[test]
    fn threads_keep_their_own_counters() {
        let before = Tallies::current();
        std::thread::scope(|scope| {
            scope.spawn(|| time(Counter::ClearanceIndex, || ()));
        });
        assert_eq!(Tallies::current().since(&before).get(Counter::ClearanceIndex).count, 0);
    }

    #[test]
    fn tallies_document_every_counter() {
        let mut tallies = Tallies::default();
        tallies.0[Counter::BypassLinks as usize] = Tally { count: 2, elapsed: Duration::from_micros(1_234_567) };
        let mut sum = Tallies::default();
        sum.add(&tallies);
        sum.add(&tallies);
        let Value::Object(document) = sum.to_value() else { panic!("object") };
        let keys: Vec<&str> = document.keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "clearance_index",
                "physical_drc",
                "explicit_copper_connectivity",
                "verified_bypass_links",
                "materialize_hard_macros",
                "board_digest",
                "board_copy"
            ]
        );
        let links = document["verified_bypass_links"].as_object().expect("object");
        assert_eq!(links["count"], Value::Int(4.into()));
        assert_eq!(links["seconds"], Value::Float(2.469134));
        assert_eq!(document["physical_drc"].as_object().expect("object")["count"], Value::Int(0.into()));
    }
}
