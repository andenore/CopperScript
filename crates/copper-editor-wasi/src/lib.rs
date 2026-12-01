//! The physical editor session behind one entry point, for a WASI host that
//! keeps the project in an in-memory file system (a browser worker).
//!
//! The host writes a request to [`REQUEST`], calls the exported `copper_call`
//! and reads [`RESPONSE`]. Nothing crosses the boundary as a pointer, so the
//! host needs no knowledge of the module's memory. The session is the native
//! one (`copper_editor::project::Session`); its files are whatever the host's
//! file system holds.
//!
//! Requests are JSON objects with a `call`:
//! - `{"call": "plan", "board": PATH}`: resolve every footprint the board uses
//!   and ignore the failures, so a host that loads files on demand learns all
//!   of them in one pass instead of one per attempt to open
//! - `{"call": "open", "board": PATH, "fab_profile"?, "layers"?, "allow_proxy"?}`
//! - `{"call": "scene"}`
//! - `{"call": "operation", "request": {...}}`: one editor operation
//! - `{"call": "bodies"}`
//!
//! A response is `{"status": 200, "body": {...}}`, or a status of 400 (the
//! request was refused), 409 (stale revision) or 501 (not available in this
//! build) with `{"error": TEXT}` as its body: the statuses and bodies the
//! native editor's HTTP service gives.

use std::path::Path;
use std::sync::Mutex;

use copper_editor::Error;
use copper_editor::project::{BuildSettings, Session, document_session};
use copper_json::{Dumps, Object, Value};

pub const REQUEST: &str = "/copper-ipc/request.json";
pub const RESPONSE: &str = "/copper-ipc/response.json";

static SESSION: Mutex<Option<Session>> = Mutex::new(None);

fn object(entries: Vec<(&str, Value)>) -> Object {
    entries.into_iter().map(|(key, value)| (key.to_owned(), value)).collect()
}

fn failure(status: i64, message: &str) -> Object {
    object(vec![
        ("status", Value::from(status)),
        ("body", Value::Object(object(vec![("error", Value::from(message))]))),
    ])
}

fn outcome(result: copper_editor::Result<Object>) -> Object {
    match result {
        Ok(body) => object(vec![("status", Value::from(200i64)), ("body", Value::Object(body))]),
        Err(Error::Stale(message)) => failure(409, &message),
        Err(Error::NotImplemented(what)) => failure(501, &what),
        Err(error) => failure(400, &error.to_string()),
    }
}

/// The scene as this build can serve it: no background placement (the target has no threads).
fn without_background_jobs(mut scene: Object) -> Object {
    if let Some(Value::Object(capabilities)) = scene.get_mut("capabilities") {
        capabilities.insert("auto_place".to_owned(), Value::from(false));
    }
    scene
}

fn open(request: &Object) -> copper_editor::Result<Object> {
    let Some(board) = request.get("board").and_then(Value::as_str) else {
        return Err(Error::Value("open requires a board path".to_owned()));
    };
    let layers = match request.get("layers") {
        Some(Value::Int(count)) => i64::try_from(count).ok(),
        _ => None,
    };
    let settings = BuildSettings {
        footprint_roots: Vec::new(),
        layers,
        fab_profile: request.get("fab_profile").and_then(Value::as_str).unwrap_or("generic").to_owned(),
        templates: None,
        macros: Vec::new(),
        allow_proxy: request.get("allow_proxy") == Some(&Value::from(true)),
    };
    // Dependencies are whatever the host put in the file system: nothing is fetched.
    let mut session = document_session(Path::new(board), &settings, None, None)?;
    let scene = session.scene()?;
    *SESSION.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(session);
    Ok(without_background_jobs(scene))
}

/// Touch every footprint file the board will read. Each one that is missing is
/// a failure this ignores; the host sees which files were asked for.
fn plan(request: &Object) -> copper_editor::Result<Object> {
    let Some(board) = request.get("board").and_then(Value::as_str) else {
        return Err(Error::Value("plan requires a board path".to_owned()));
    };
    let path = copper_lang::paths::resolve(Path::new(board));
    let text = std::fs::read_to_string(&path).map_err(|error| Error::Value(error.to_string()))?;
    let design = copper_lang::compiler::compile_design_source(&text, &copper_lang::paths::display(&path), true, true)?;
    let flat = copper_lang::elaborate::elaborate(&design.electrical).map_err(Error::Value)?;
    let mut references: Vec<String> = Vec::new();
    for component in &flat.components {
        let chosen = component
            .footprint
            .clone()
            .filter(|footprint| !footprint.is_empty())
            .or_else(|| flat.library.get(&component.part).and_then(|part| part.footprints.first().cloned()));
        if let Some(reference) = chosen
            && !references.contains(&reference)
        {
            references.push(reference);
        }
    }
    let base = path.parent().unwrap_or(Path::new("/"));
    let mut resolved = 0i64;
    for reference in &references {
        // A fresh resolver each time: one footprint's failure must not stop the next.
        let mut resolver = copper_lang::footprints::FootprintResolver::new(base, &[], false, true, true);
        resolved += i64::from(resolver.resolve(reference).is_ok());
    }
    Ok(object(vec![("footprints", Value::from(references.len() as i64)), ("resolved", Value::from(resolved))]))
}

/// Answer one request. Public so a native test can drive the same code.
pub fn call(request: &Object) -> Object {
    let name = request.get("call").and_then(Value::as_str).unwrap_or("");
    if name == "open" {
        return outcome(open(request));
    }
    if name == "plan" {
        return outcome(plan(request));
    }
    let mut session = SESSION.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(session) = session.as_mut() else {
        return failure(400, "no board is open");
    };
    match name {
        "scene" => outcome(session.scene().map(without_background_jobs)),
        "bodies" => outcome(session.bodies()),
        "operation" => {
            let Some(Value::Object(operation)) = request.get("request") else {
                return failure(400, "operation requires a request object");
            };
            // Background placement runs on a thread, which this target does not have.
            if matches!(operation.get("action").and_then(Value::as_str), Some("start_auto_place" | "cancel_auto_place"))
            {
                return failure(501, "automatic placement is not available in the browser build");
            }
            outcome(session.operation(operation).map(|mut response| {
                for key in ["scene", "preview"] {
                    if let Some(Value::Object(scene)) = response.get_mut(key) {
                        *scene = without_background_jobs(std::mem::take(scene));
                    }
                }
                response
            }))
        }
        _ => failure(400, "unknown call"),
    }
}

/// Read the request file, answer it and write the response file.
pub fn exchange() -> std::io::Result<()> {
    let text = std::fs::read_to_string(REQUEST)?;
    let response = match copper_json::parse(&text) {
        Ok(Value::Object(request)) => call(&request),
        _ => failure(400, "the request is not a JSON object"),
    };
    std::fs::write(RESPONSE, Dumps::new().dumps(&Value::Object(response)))
}

/// The module's entry point: 0 when a response was written, 1 when the
/// request file could not be read or the response file not written.
#[allow(unsafe_code)] // Exporting a symbol is the one thing this crate needs it for.
#[unsafe(no_mangle)]
pub extern "C" fn copper_call() -> i32 {
    i32::from(exchange().is_err())
}
