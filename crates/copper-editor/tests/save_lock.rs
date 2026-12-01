//! `save_lock`: a lock that validates is written to the source in one request.

use std::path::{Path, PathBuf};

use copper_editor::project::{BuildSettings, Session, document_session};
use copper_json::{Object, Value};

const BOARD: &str = "board B {\n    use library \"tiny\";\n    component R1: RESISTOR { footprint = \"0402\"; }\n    \
     component R2: RESISTOR { footprint = \"0402\"; }\n    net N { R1.1; R2.1; }\n    \
     mechanical {\n        outline rectangle { width = 40mm; height = 30mm; }\n    }\n}\n";

/// A board of built-in parts in a module of its own, so nothing is fetched.
fn project(name: &str) -> PathBuf {
    let directory = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).expect("a scratch directory");
    std::fs::write(directory.join("copper.mod"), "module example.com/save-lock\n").unwrap();
    std::fs::write(directory.join("board.copper"), BOARD).unwrap();
    directory.join("board.copper")
}

fn open(source: &Path) -> Session {
    let settings = BuildSettings { allow_proxy: true, fab_profile: "generic".to_owned(), ..BuildSettings::default() };
    document_session(source, &settings, None, None).expect("the board opens")
}

/// One operation at the session's current revision.
fn operate(session: &mut Session, json: &str) -> copper_editor::Result<Object> {
    let revision = match &session.scene().expect("a scene")["revision"] {
        Value::Int(n) => n.to_string(),
        other => panic!("revision {other:?}"),
    };
    let Ok(Value::Object(request)) = copper_json::parse(&json.replace("REVISION", &revision)) else {
        panic!("request {json}")
    };
    session.operation(&request)
}

fn place(session: &mut Session, reference: &str, x_mm: i64, y_mm: i64) {
    let request = format!(
        r#"{{"action":"move","revision":REVISION,"reference":"{reference}","x_nm":{},"y_nm":{},"rotation":"0","side":"front"}}"#,
        x_mm * 1_000_000,
        y_mm * 1_000_000
    );
    operate(session, &request).expect("a preview");
    operate(session, r#"{"action":"apply","revision":REVISION}"#).expect("the pose applies");
}

fn save_lock(session: &mut Session, x_mm: i64, locks: &str) -> copper_editor::Result<Object> {
    let request = format!(
        r#"{{"action":"save_lock","revision":REVISION,"reference":"R1","x_nm":{},"y_nm":10000000,"rotation":0,"side":"front","locks":{locks}}}"#,
        x_mm * 1_000_000
    );
    operate(session, &request)
}

fn component<'a>(scene: &'a Object, reference: &str) -> &'a Value {
    scene["components"]
        .as_array()
        .expect("components")
        .iter()
        .find(|c| c.get("reference").and_then(Value::as_str) == Some(reference))
        .expect("the component")
}

const ALL: &str = r#"["position","rotation","side"]"#;

#[test]
fn a_valid_lock_is_saved_at_once_and_an_invalid_one_writes_nothing() {
    let source = project("save-lock");
    let mut session = open(&source);
    place(&mut session, "R1", 10, 10);
    place(&mut session, "R2", 20, 10);

    // Lock: one request writes the constraint; nothing is left to review.
    let result = save_lock(&mut session, 10, ALL).expect("a legal lock saves");
    let locked = std::fs::read_to_string(&source).unwrap();
    assert!(
        locked.contains("constraint fixed_placement(R1) { x = 10mm; y = 10mm; rotation = 0; side = front; }"),
        "{locked}"
    );
    let Value::Object(scene) = &result["scene"] else { panic!("a scene") };
    assert_eq!(scene["source_review"], Value::Null);
    assert_eq!(scene["can_source_undo"], Value::from(true));
    assert_eq!(component(scene, "R1").get("source_position_locked"), Some(&Value::from(true)));
    // R2 was moved but not locked: it keeps its pose and stays unsaved.
    assert_eq!(component(scene, "R2").get("source_position_locked"), Some(&Value::from(false)));
    assert_eq!(
        component(scene, "R2").get("position"),
        Some(&Value::Array(vec![Value::from(20_000_000i64), Value::from(10_000_000i64)]))
    );
    assert_eq!(scene["placement_unsaved"], Value::from(true));
    assert!(!locked.contains("fixed_placement(R2)"));

    // A pose on top of R2 is refused and the file keeps its bytes.
    let refused = save_lock(&mut session, 20, ALL);
    assert!(refused.is_err(), "an overlapping pose must not save");
    assert_eq!(std::fs::read_to_string(&source).unwrap(), locked);

    // Moving the locked part saves its new pose.
    save_lock(&mut session, 12, ALL).expect("a legal move of a locked part saves");
    let moved = std::fs::read_to_string(&source).unwrap();
    assert!(moved.contains("fixed_placement(R1) { x = 12mm; y = 10mm;"), "{moved}");

    // Unlock removes the constraint; the part stays where it was.
    let result = save_lock(&mut session, 12, "[]").expect("unlocking saves");
    assert_eq!(std::fs::read_to_string(&source).unwrap(), BOARD);
    let Value::Object(scene) = &result["scene"] else { panic!("a scene") };
    assert_eq!(component(scene, "R1").get("source_position_locked"), Some(&Value::from(false)));
    assert_eq!(
        component(scene, "R1").get("position"),
        Some(&Value::Array(vec![Value::from(12_000_000i64), Value::from(10_000_000i64)]))
    );

    // Source undo takes the unlock back, redo applies it again.
    operate(&mut session, r#"{"action":"undo_source","revision":REVISION}"#).expect("undo");
    assert_eq!(std::fs::read_to_string(&source).unwrap(), moved);
    operate(&mut session, r#"{"action":"redo_source","revision":REVISION}"#).expect("redo");
    assert_eq!(std::fs::read_to_string(&source).unwrap(), BOARD);
}

fn save_placement(session: &mut Session, references: &str) -> copper_editor::Result<Object> {
    operate(session, &format!(r#"{{"action":"save_placement","revision":REVISION,"references":{references}}}"#))
}

#[test]
fn save_writes_locks_for_the_moved_parts_only() {
    let source = project("save-moved");
    let mut session = open(&source);
    // Nothing moved: nothing to save.
    assert!(save_placement(&mut session, "[]").is_err());
    assert_eq!(std::fs::read_to_string(&source).unwrap(), BOARD);

    place(&mut session, "R1", 10, 10);
    let result = save_placement(&mut session, "[]").expect("the moved part saves");
    let text = std::fs::read_to_string(&source).unwrap();
    assert!(
        text.contains("constraint fixed_placement(R1) { x = 10mm; y = 10mm; rotation = 0; side = front; }"),
        "{text}"
    );
    assert!(!text.contains("fixed_placement(R2)"), "{text}");
    assert_eq!(result["placement_saved"], Value::Array(vec![Value::from("R1")]));
    let Value::Object(scene) = &result["scene"] else { panic!("a scene") };
    assert_eq!(scene["placement_unsaved"], Value::from(false));
    assert_eq!(scene["source_review"], Value::Null);
}

#[test]
fn save_can_lock_named_parts_and_leave_other_moves_as_drafts() {
    let source = project("save-named");
    let mut session = open(&source);
    place(&mut session, "R1", 10, 10);
    place(&mut session, "R2", 20, 10);
    let result = save_placement(&mut session, r#"["R2"]"#).expect("the named part saves");
    let text = std::fs::read_to_string(&source).unwrap();
    assert!(text.contains("fixed_placement(R2) { x = 20mm; y = 10mm;"), "{text}");
    assert!(!text.contains("fixed_placement(R1)"), "{text}");
    let Value::Object(scene) = &result["scene"] else { panic!("a scene") };
    assert_eq!(scene["placement_unsaved"], Value::from(true));
    assert_eq!(
        component(scene, "R1").get("position"),
        Some(&Value::Array(vec![Value::from(10_000_000i64), Value::from(10_000_000i64)]))
    );
    assert!(save_placement(&mut session, r#"["NOPE"]"#).is_err());
}

fn lock_at(session: &mut Session, reference: &str, x_mm: i64, y_mm: i64) -> copper_editor::Result<Object> {
    let request = format!(
        r#"{{"action":"save_lock","revision":REVISION,"reference":"{reference}","x_nm":{},"y_nm":{},"rotation":0,"side":"front","locks":{ALL}}}"#,
        x_mm * 1_000_000,
        y_mm * 1_000_000
    );
    operate(session, &request)
}

#[test]
fn a_draft_problem_among_unlocked_parts_does_not_block_a_lock() {
    let directory = Path::new(env!("CARGO_TARGET_TMPDIR")).join("save-draft");
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(directory.join("copper.mod"), "module example.com/save-draft\n").unwrap();
    let source = directory.join("board.copper");
    let text = BOARD.replace(
        "    net N { R1.1; R2.1; }\n",
        "    component R3: RESISTOR { footprint = \"0402\"; }\n    net N { R1.1; R2.1; R3.1; }\n    \
         constraint max_distance(R2, R3) { distance = 1mm; }\n",
    );
    std::fs::write(&source, &text).unwrap();
    let mut session = open(&source);
    place(&mut session, "R1", 5, 5);
    place(&mut session, "R2", 10, 10);
    place(&mut session, "R3", 30, 20);
    let scene = session.scene().unwrap();
    assert_eq!(scene["placement_legal"], Value::from(false), "R2 and R3 are further apart than their rule allows");

    // R1 has nothing to do with the unmet rule between two unlocked parts.
    lock_at(&mut session, "R1", 5, 5).expect("an unrelated part locks");
    // R2 is one end of the rule, but R3 is still a draft the placer may move.
    lock_at(&mut session, "R2", 10, 10).expect("one end of an unmet rule locks");
    let saved = std::fs::read_to_string(&source).unwrap();
    assert!(saved.contains("fixed_placement(R1)") && saved.contains("fixed_placement(R2)"), "{saved}");
    // Locking R3 there would fix both ends of the rule in violation of it.
    let refused = lock_at(&mut session, "R3", 30, 20).expect_err("both ends locked apart is refused");
    assert!(format!("{refused:?}").contains("maximum distance"), "{refused:?}");
    assert_eq!(std::fs::read_to_string(&source).unwrap(), saved);
    // A lock may not add a problem either: R1 moved onto the draft R3.
    let refused = lock_at(&mut session, "R1", 30, 20).expect_err("a new overlap is refused");
    assert!(format!("{refused:?}").contains("R3 / R1") || format!("{refused:?}").contains("R1 / R3"), "{refused:?}");
    assert_eq!(std::fs::read_to_string(&source).unwrap(), saved);
}

#[test]
fn move_many_previews_each_part_at_its_own_position() {
    let source = project("move-many");
    let mut session = open(&source);
    place(&mut session, "R1", 10, 10);
    place(&mut session, "R2", 20, 12);
    let moves = r#"{"action":"move_many","revision":REVISION,"moves":[{"reference":"R1","x_nm":10000000,"y_nm":15000000},{"reference":"R2","x_nm":20000000,"y_nm":15000000}]}"#;
    let result = operate(&mut session, moves).expect("a preview");
    let Value::Object(preview) = &result["preview"] else { panic!("a preview") };
    for (reference, x) in [("R1", 10_000_000i64), ("R2", 20_000_000)] {
        assert_eq!(
            component(preview, reference).get("position"),
            Some(&Value::Array(vec![Value::from(x), Value::from(15_000_000i64)]))
        );
    }
    operate(&mut session, r#"{"action":"apply","revision":REVISION}"#).expect("the arrangement applies");
    // One undo takes the whole arrangement back.
    let undone = operate(&mut session, r#"{"action":"undo","revision":REVISION}"#).expect("undo");
    let Value::Object(scene) = &undone["scene"] else { panic!("a scene") };
    assert_eq!(
        component(scene, "R2").get("position"),
        Some(&Value::Array(vec![Value::from(20_000_000i64), Value::from(12_000_000i64)]))
    );
    let twice = r#"{"action":"move_many","revision":REVISION,"moves":[{"reference":"R1","x_nm":1,"y_nm":1},{"reference":"R1","x_nm":2,"y_nm":2}]}"#;
    assert!(operate(&mut session, twice).is_err());
    assert_eq!(std::fs::read_to_string(&source).unwrap(), BOARD);
}

#[test]
fn feature_edits_and_reviews_follow_the_draft_rule() {
    let directory = Path::new(env!("CARGO_TARGET_TMPDIR")).join("save-feature");
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(directory.join("copper.mod"), "module example.com/save-feature\n").unwrap();
    let source = directory.join("board.copper");
    let text = BOARD.replace(
        "    net N { R1.1; R2.1; }\n",
        "    component R3: RESISTOR { footprint = \"0402\"; }\n    net N { R1.1; R2.1; R3.1; }\n    \
         constraint max_distance(R2, R3) { distance = 1mm; }\n",
    );
    std::fs::write(&source, &text).unwrap();
    let mut session = open(&source);
    place(&mut session, "R1", 5, 5);
    place(&mut session, "R2", 10, 10);
    place(&mut session, "R3", 30, 20);

    // With `review`, a lock is shown as a diff and saved by a second request.
    let request = format!(
        r#"{{"action":"save_lock","revision":REVISION,"reference":"R1","x_nm":5000000,"y_nm":5000000,"rotation":0,"side":"front","locks":{ALL},"review":true}}"#
    );
    let result = operate(&mut session, &request).expect("a review");
    assert_eq!(std::fs::read_to_string(&source).unwrap(), text, "a review writes nothing");
    let Value::Object(scene) = &result["scene"] else { panic!("a scene") };
    let id = scene["source_review"].get("id").and_then(Value::as_str).expect("a pending review").to_owned();
    assert!(scene["source_review"].get("diff").and_then(Value::as_str).unwrap().contains("fixed_placement(R1)"));
    // The layout still has the unmet rule between two drafts; the save goes through.
    operate(&mut session, &format!(r#"{{"action":"save_source","revision":REVISION,"review_id":"{id}"}}"#))
        .expect("the reviewed lock saves on a draft layout");
    let locked = std::fs::read_to_string(&source).unwrap();
    assert!(locked.contains("fixed_placement(R1)"), "{locked}");

    // A feature edit is reviewed and saved the same way.
    let hole = r#"{"action":"prepare_mechanical","revision":REVISION,"kind":"hole","name":"H1","shape":"","parameters":{"position":"(35mm,25mm)","diameter":"2.2mm"},"remove":false}"#;
    let result = operate(&mut session, hole).expect("a feature review on a draft layout");
    let Value::Object(scene) = &result["scene"] else { panic!("a scene") };
    let id = scene["source_review"].get("id").and_then(Value::as_str).expect("a pending review").to_owned();
    operate(&mut session, &format!(r#"{{"action":"save_source","revision":REVISION,"review_id":"{id}"}}"#))
        .expect("the feature saves");
    assert!(std::fs::read_to_string(&source).unwrap().contains("hole H1"));

    // Source undo works on a draft layout too.
    operate(&mut session, r#"{"action":"undo_source","revision":REVISION}"#).expect("undo on a draft layout");
    assert_eq!(std::fs::read_to_string(&source).unwrap(), locked);
}

#[test]
fn probe_reports_a_pose_without_changing_the_session() {
    let source = project("probe");
    let mut session = open(&source);
    place(&mut session, "R1", 10, 10);
    place(&mut session, "R2", 20, 10);
    let before = session.scene().unwrap()["revision"].clone();
    let probe = |session: &mut Session, x_mm: i64| {
        let request = format!(
            r#"{{"action":"probe","revision":REVISION,"reference":"R1","x_nm":{},"y_nm":10000000,"rotation":"0","side":"front"}}"#,
            x_mm * 1_000_000
        );
        operate(session, &request).expect("a verdict")
    };
    let free = probe(&mut session, 12);
    assert_eq!(free["hard_legal"], Value::from(true));
    let onto = probe(&mut session, 20);
    assert_eq!(onto["hard_legal"], Value::from(false));
    assert_eq!(onto["allowed_here"], Value::from(true));
    assert_eq!(onto["conflicts"], Value::Array(vec![Value::from("R2")]));
    let outside = probe(&mut session, 500);
    assert_eq!(outside["allowed_here"], Value::from(false));
    let scene = session.scene().unwrap();
    assert_eq!(scene["revision"], before, "a probe is not an edit");
    assert_eq!(scene["pending_preview"], Value::Null);
    assert_eq!(
        component(&scene, "R1").get("position"),
        Some(&Value::Array(vec![Value::from(10_000_000i64), Value::from(10_000_000i64)]))
    );
}

#[test]
fn every_placed_footprint_has_a_generated_body() {
    let source = project("bodies");
    let session = open(&source);
    let served = session.bodies().expect("bodies");
    let Value::Object(bodies) = &served["bodies"] else { panic!("bodies") };
    assert_eq!(bodies.len(), 1, "R1 and R2 share one footprint");
    let body = bodies.values().next().unwrap();
    assert!(body.get("wrl").and_then(Value::as_str).unwrap().starts_with("#VRML V2.0"));
    assert!(body.get("kind").and_then(Value::as_str).is_some());
}

#[test]
fn a_move_applies_when_it_adds_no_problem_to_a_layout_that_has_some() {
    let source = project("apply-draft");
    let mut session = open(&source);
    place(&mut session, "R1", 5, 5);
    place(&mut session, "R2", 10, 10);
    // An external edit puts a hole under R1; the reload keeps R1's draft pose there.
    let holed = BOARD.replace(
        "        outline rectangle { width = 40mm; height = 30mm; }\n",
        "        outline rectangle { width = 40mm; height = 30mm; }\n        hole H1 { position = (5mm,5mm); diameter = 2.2mm; }\n",
    );
    std::fs::write(&source, &holed).unwrap();
    operate(&mut session, r#"{"action":"reload_source","revision":REVISION}"#).expect("reload");
    let scene = session.scene().unwrap();
    assert_eq!(scene["placement_hard_legal"], Value::from(false), "R1 now sits on a hole");
    assert_eq!(
        component(&scene, "R1").get("position"),
        Some(&Value::Array(vec![Value::from(5_000_000i64), Value::from(5_000_000i64)]))
    );

    // Moving another part to a free place adds nothing: it previews as applicable and applies.
    let moved = operate(
        &mut session,
        r#"{"action":"move","revision":REVISION,"reference":"R2","x_nm":20000000,"y_nm":10000000,"rotation":"0","side":"front"}"#,
    )
    .expect("a preview");
    let Value::Object(preview) = &moved["preview"] else { panic!("a preview") };
    assert_eq!(preview["placement_hard_legal"], Value::from(false));
    assert_eq!(preview["placement_applicable"], Value::from(true));
    operate(&mut session, r#"{"action":"apply","revision":REVISION}"#).expect("a clean move applies");

    // A move that adds a problem names it and does not apply.
    let moved = operate(
        &mut session,
        r#"{"action":"move","revision":REVISION,"reference":"R2","x_nm":5000000,"y_nm":5000000,"rotation":"0","side":"front"}"#,
    )
    .expect("a preview");
    let Value::Object(preview) = &moved["preview"] else { panic!("a preview") };
    assert_eq!(preview["placement_applicable"], Value::from(false));
    let added = format!("{:?}", preview["placement_added_problems"]);
    assert!(added.contains("R2"), "{added}");
    assert!(operate(&mut session, r#"{"action":"apply","revision":REVISION}"#).is_err());
    operate(&mut session, r#"{"action":"discard","revision":REVISION}"#).expect("discard");

    // Moving the part off the hole fixes the layout.
    let fixed = operate(
        &mut session,
        r#"{"action":"move","revision":REVISION,"reference":"R1","x_nm":30000000,"y_nm":20000000,"rotation":"0","side":"front"}"#,
    )
    .expect("a preview");
    let Value::Object(preview) = &fixed["preview"] else { panic!("a preview") };
    assert_eq!(preview["placement_hard_legal"], Value::from(true));
    assert_eq!(preview["placement_applicable"], Value::from(true));
}
