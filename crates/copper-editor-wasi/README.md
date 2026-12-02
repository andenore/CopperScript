# copper-editor-wasi

The physical editor session as a WASI module, for a browser-hosted editor
without a server. The session is the native one from `copper-editor`; this
crate adds one entry point, and `web/` holds the page side.

```text
cargo build --release -p copper-editor-wasi --target wasm32-wasip1
node scripts/build_editor_web.cjs          # static site in build/editor-web (the website uses site/editor)
node tests/editor-wasi.mjs                 # the module under Node, on a built-in board
node tests/editor-wasi.mjs PROJECT_DIR FAB_PROFILE [NATIVE_SCENE.json]
```

## How it works

- **One export.** `copper_call()` reads `/copper-ipc/request.json`, answers it
  and writes `/copper-ipc/response.json`. Nothing crosses the boundary as a
  pointer. Calls: `plan`, `open`, `scene`, `operation`, `bodies` (see `src/lib.rs`).
- **`web/wasi.js`** is a minimal WASI host over an in-memory file system: the
  23 functions the module imports. A file can be listed without its bytes;
  when the module opens one, its path is recorded and the open fails.
- **`web/editor-module.js`** repeats a call after loading the files it asked
  for. **`web/project-loader.js`** decides what to load up front: the project
  and small fetched modules whole, large modules on demand. `plan` resolves
  every footprint of the board in one pass so a large library's files are
  found together.
- **`web/editor-worker.js`** runs the module in a worker; **`web/web-host.js`**
  opens a folder (File System Access API) or the bundled demo, serves file
  bytes to the worker, maps the editor's API paths to calls, and writes saved
  files back to the folder.

The editor's page, script, styles and renderers are the native ones
(`crates/copper-editor/assets`). `editor.js` uses the worker instead of HTTP
when the page carries `data-host="worker"`, which the build script sets.

## Limits

- No background auto-placement: the target has no threads. The scene reports
  `capabilities.auto_place = false` and the button is hidden.
- Locked and offline only: nothing is fetched, and `copper.lock` is not written.
  The project folder must already hold its `.copper-cache`.
- Saving to disk needs the File System Access API (Chromium browsers). Other
  browsers can open the demo and download the board source.
- The module is 8.8 MB, 2.6 MB gzipped, without `wasm-opt`.
- Definition (macro, board_profile) sessions, the routed overlay and
  open-definition are not wired up.

Measured on CopperAssetTracker under Node (88 parts, 12,630 files, 132 MB on
disk): listing 1.2–3.1 s, open 1.9–2.8 s in 4 rounds with 427 files (9 MB)
loaded; a scene after that 12 ms. Apart from key order the scene equals the
native one except where a path shows.
