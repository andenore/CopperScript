//! Times the editor session on a board: open, scene, a move with its scene,
//! and (with `--write`) a lock save and its undo.
//!
//! ```text
//! cargo run --release -p copper-editor --example editor_timing -- BOARD.copper [--fab-profile NAME] [--layers N] [--write] [--runs N]
//! ```
//!
//! `--write` edits the board source and restores it; use it on a copy.

use std::path::Path;
use std::time::Instant;

use copper_editor::project::{BuildSettings, Session, document_session};
use copper_json::{Object, Value};

/// The session revision a response leaves: a preview's, or the accepted scene's.
fn revision_of(response: &Object) -> Option<String> {
    let scene = response.get("preview").or_else(|| response.get("scene"))?;
    match scene.get("revision") {
        Some(Value::Int(n)) => Some(n.to_string()),
        _ => None,
    }
}

thread_local! {
    static REVISION: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

/// One operation at the revision the last response left, as the page sends it.
fn operate(session: &mut Session, json: &str) -> copper_editor::Result<Object> {
    let json = json.replace("REVISION", &REVISION.with(|r| r.borrow().clone()));
    let Ok(Value::Object(request)) = copper_json::parse(&json) else { panic!("request {json}") };
    let response = session.operation(&request);
    match response.as_ref().ok().and_then(revision_of) {
        Some(revision) => REVISION.with(|r| *r.borrow_mut() = revision),
        // A refused operation: read the revision as the page does after an error.
        None => resync(session),
    }
    response
}

fn resync(session: &mut Session) {
    if let Value::Int(n) = &session.scene().expect("a scene")["revision"] {
        REVISION.with(|r| *r.borrow_mut() = n.to_string());
    }
}

fn integer(value: &Value) -> i64 {
    match value {
        Value::Int(n) => i64::try_from(n).expect("a coordinate"),
        other => panic!("integer {other:?}"),
    }
}

fn timed<T>(label: &str, runs: usize, mut work: impl FnMut() -> T) -> T {
    let mut times = Vec::new();
    let mut last = None;
    for _ in 0..runs {
        let start = Instant::now();
        last = Some(work());
        times.push(start.elapsed().as_secs_f64() * 1000.0);
    }
    times.sort_by(f64::total_cmp);
    println!("{label:<34} {:>9.1} ms (median of {runs}, min {:.1})", times[times.len() / 2], times[0]);
    last.expect("at least one run")
}

/// On a board whose parts are all locked: save a locked part 10 µm away and
/// undo it, which is what moving a locked part costs.
fn relock(session: &mut Session, components: &[Value], board: &str, runs: usize) {
    let original = std::fs::read(board).expect("the source");
    resync(session);
    let owned = |c: &&Value| {
        ["source_position_locked", "source_rotation_locked", "source_side_locked", "source_lock_owned"]
            .iter()
            .all(|key| c.get(key) == Some(&Value::from(true)))
            && matches!(c.get("macro"), Some(Value::Null))
            && matches!(c.get("lock_owner"), Some(Value::Null))
    };
    let mut refused = 0;
    for part in components.iter().filter(owned) {
        let reference = part.get("reference").and_then(Value::as_str).expect("a reference");
        let position = part.get("position").and_then(Value::as_array).expect("a position");
        let rotation: f64 = part.get("rotation").and_then(Value::as_str).expect("a rotation").parse().expect("degrees");
        let side = part.get("side").and_then(Value::as_str).expect("a side");
        let lock = format!(
            r#"{{"action":"save_lock","revision":REVISION,"reference":"{reference}","x_nm":{},"y_nm":{},"rotation":{rotation},"side":"{side}","locks":["position","rotation","side"]}}"#,
            integer(&position[0]) + 10_000,
            integer(&position[1])
        );
        let start = Instant::now();
        if let Err(error) = operate(session, &lock) {
            refused += 1;
            if refused <= 2 {
                println!("{reference} refused in {:.1} ms: {error:?}", start.elapsed().as_secs_f64() * 1000.0);
            }
            if refused > 8 {
                break;
            }
            continue;
        }
        println!("re-locking {reference} 10 µm away ({refused} parts refused first)");
        operate(session, r#"{"action":"undo_source","revision":REVISION}"#).expect("undo");
        timed("save_lock + undo_source", runs, || {
            operate(session, &lock).expect("the lock saves");
            operate(session, r#"{"action":"undo_source","revision":REVISION}"#).expect("undo");
        });
        break;
    }
    std::fs::write(board, original).expect("the source restored");
}

/// Random single-part moves, each layout's reasons with a kept memo against a fresh computation.
fn verify_memo(board: &copper_pcb::board::PhysicalBoard, count: usize) {
    use copper_drc::legality::{ReasonMemo, placement_rejection_reasons, placement_rejection_reasons_with};
    let mut board = board.clone();
    let mut memo = ReasonMemo::default();
    // A fixed linear congruential sequence: the same moves on every run.
    let mut state: u64 = 0x2545_f491_4f6c_dd1d;
    let mut next = |bound: u64| {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (state >> 33) % bound
    };
    let (mut lines, mut illegal, mut fresh_ms, mut memo_ms) = (0, 0, 0.0, 0.0);
    for step in 0..count {
        let index = next(board.placements.len() as u64) as usize;
        let (dx, dy) = (next(41) as i64 - 20, next(41) as i64 - 20);
        board.placements[index].position.x_nm += dx * 250_000;
        board.placements[index].position.y_nm += dy * 250_000;
        let poses = copper_pcb::keepouts::placement_map(&board);
        let start = Instant::now();
        let fresh = placement_rejection_reasons(&board, &poses).expect("reasons");
        fresh_ms += start.elapsed().as_secs_f64() * 1000.0;
        let start = Instant::now();
        let kept = placement_rejection_reasons_with(&board, &poses, &mut memo).expect("reasons");
        memo_ms += start.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(kept, fresh, "step {step}: moved {}", board.placements[index].reference);
        lines += fresh.len();
        illegal += usize::from(!fresh.is_empty());
    }
    println!(
        "memo verified on {count} layouts ({illegal} not legal, {lines} reason lines): fresh {:.1} ms, with memo {:.1} ms per layout",
        fresh_ms / count as f64,
        memo_ms / count as f64
    );
}

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let board = arguments.iter().find(|a| a.ends_with(".copper")).expect("a board file");
    let write = arguments.iter().any(|a| a == "--write");
    let runs = arguments
        .iter()
        .position(|a| a == "--runs")
        .and_then(|i| arguments.get(i + 1))
        .and_then(|n| n.parse().ok())
        .unwrap_or(5);
    let option = |name: &str| arguments.iter().position(|a| a == name).and_then(|i| arguments.get(i + 1)).cloned();
    let settings = BuildSettings {
        fab_profile: option("--fab-profile").unwrap_or_else(|| "generic".to_owned()),
        layers: option("--layers").and_then(|n| n.parse().ok()),
        ..BuildSettings::default()
    };
    let mut session =
        timed("open", 1, || document_session(Path::new(board), &settings, None, None).expect("the board opens"));
    let scene = timed("first scene", 1, || session.scene().expect("a scene"));
    timed("scene again", runs, || session.scene().expect("a scene"));
    resync(&mut session);
    let components = scene["components"].as_array().expect("components");
    println!(
        "{} components, scene {} bytes",
        components.len(),
        copper_json::Dumps::default().dumps(&Value::Object(scene.clone())).len()
    );
    let free = |c: &&Value| {
        ["source_position_locked", "source_rotation_locked", "source_side_locked"]
            .iter()
            .all(|key| c.get(key) == Some(&Value::from(false)))
            && matches!(c.get("macro"), Some(Value::Null))
            && matches!(c.get("source_attachment"), Some(Value::Null))
            && matches!(c.get("profile_role"), Some(Value::Null))
    };
    if let (Session::Board(board_session), Some(count)) =
        (&session, option("--verify-memo").and_then(|n| n.parse::<usize>().ok()))
    {
        verify_memo(&board_session.state.board, count);
    }
    let Some(part) = components.iter().find(free) else {
        println!("no free part to move");
        if write {
            relock(&mut session, components, board, runs);
        }
        return;
    };
    let reference = part.get("reference").and_then(Value::as_str).expect("a reference").to_owned();
    let position = part.get("position").and_then(Value::as_array).expect("a position");
    let (x, y) = (integer(&position[0]), integer(&position[1]));
    let rotation = part.get("rotation").and_then(Value::as_str).expect("a rotation").to_owned();
    let side = part.get("side").and_then(Value::as_str).expect("a side").to_owned();
    if let Session::Board(board_session) = &session {
        let board = &board_session.state.board;
        let poses = copper_pcb::keepouts::placement_map(board);
        timed("  hard legality of the layout", runs, || {
            copper_drc::legality::placement_solution_is_hard_legal(board, &poses).expect("legality")
        });
        let reasons = timed("  rejection reasons of the layout", runs, || {
            copper_drc::legality::placement_rejection_reasons(board, &poses).expect("reasons")
        });
        println!("  {} rejection reasons", reasons.len());
        timed("  relative violations", runs, || {
            copper_drc::legality::relative_placement_violations(board, &poses).expect("violations")
        });
    }
    println!("moving {reference}");
    let mut step = 0;
    timed("move (preview)", 1, || {
        let request = format!(
            r#"{{"action":"move","revision":REVISION,"reference":"{reference}","x_nm":{},"y_nm":{y},"rotation":"{rotation}","side":"{side}"}}"#,
            x + 5_000
        );
        operate(&mut session, &request).expect("a preview")
    });
    operate(&mut session, r#"{"action":"discard","revision":REVISION}"#).expect("discard");
    timed("move (preview) + discard", runs, || {
        step += 1;
        let request = format!(
            r#"{{"action":"move","revision":REVISION,"reference":"{reference}","x_nm":{},"y_nm":{y},"rotation":"{rotation}","side":"{side}"}}"#,
            x + step * 10_000
        );
        let result = operate(&mut session, &request).expect("a preview");
        operate(&mut session, r#"{"action":"discard","revision":REVISION}"#).expect("discard");
        result
    });
    // The incremental ratsnest of the preview equals a full recomputation.
    let request = format!(
        r#"{{"action":"move","revision":REVISION,"reference":"{reference}","x_nm":{},"y_nm":{},"rotation":"{rotation}","side":"{side}"}}"#,
        x + 3_000_000,
        y + 2_000_000
    );
    let preview = operate(&mut session, &request).expect("a preview");
    if let Session::Board(board_session) = &session {
        let board = &board_session.pending.as_ref().expect("a pending preview").board;
        let full = copper_editor::scene::ratsnest(board, None).expect("a ratsnest");
        let Value::Object(shown) = &preview["preview"] else { panic!("a preview scene") };
        let same = shown["ratsnest"].as_array().is_some_and(|edges| {
            let mut edges: Vec<String> = edges.iter().map(|e| copper_json::Dumps::default().dumps(e)).collect();
            let mut full: Vec<String> = full.iter().map(|e| copper_json::Dumps::default().dumps(e)).collect();
            edges.sort();
            full.sort();
            edges == full
        });
        println!("incremental ratsnest equals a full one: {same} ({} airwires)", full.len());
    }
    operate(&mut session, r#"{"action":"discard","revision":REVISION}"#).expect("discard");
    if !write {
        return;
    }
    let original = std::fs::read(board).expect("the source");
    // The first free part whose pose can be locked where it is.
    let mut refusals = 0;
    for part in components.iter().filter(free) {
        let reference = part.get("reference").and_then(Value::as_str).expect("a reference");
        let position = part.get("position").and_then(Value::as_array).expect("a position");
        let rotation: f64 = part.get("rotation").and_then(Value::as_str).expect("a rotation").parse().expect("degrees");
        let side = part.get("side").and_then(Value::as_str).expect("a side");
        let lock = format!(
            r#"{{"action":"save_lock","revision":REVISION,"reference":"{reference}","x_nm":{},"y_nm":{},"rotation":{rotation},"side":"{side}","locks":["position","rotation","side"]}}"#,
            integer(&position[0]),
            integer(&position[1])
        );
        let start = Instant::now();
        if let Err(error) = operate(&mut session, &lock) {
            refusals += 1;
            if refusals <= 6 {
                println!("{reference} refused in {:.1} ms: {error:?}", start.elapsed().as_secs_f64() * 1000.0);
            }
            continue;
        }
        println!("locking {reference} ({refusals} parts refused first)");
        operate(&mut session, r#"{"action":"undo_source","revision":REVISION}"#).expect("undo");
        timed("save_lock + undo_source", runs, || {
            operate(&mut session, &lock).expect("the lock saves");
            operate(&mut session, r#"{"action":"undo_source","revision":REVISION}"#).expect("undo");
        });
        break;
    }
    std::fs::write(board, original).expect("the source restored");
}
