# Physical editor: improvement plan

Status: started 2026-12-01. E1–E4, P0, P1, S0, S2, S3, U1–U5, P2b, R2–R4, R6, the browser-hosted editor and parts of U6, R1 and R5 implemented and released in v0.5.0. Open: the rest of U6, CopperReview's half of R1, R5's KiCad
comparison, and the browser items listed under the browser-hosted editor. S1 was measured and not built.

This plan covers `copper edit-mechanical` (`crates/copper-editor`). The editing
contract is in [mechanical editor](mechanical-editor.md); the browser-hosted
build is planned in [Editor WebAssembly plan](editor-wasm-plan.md), and its
steps are referenced here by their names there (P1, P2b, W1–W7).

## Goals

1. Fewer clicks. A change that is valid is saved; the editor asks only when
   something is wrong.
2. Fast enough that a drag feels direct: open in seconds, a move under 16 ms.
3. The selection and inspection tools a layout editor is expected to have.
4. A realistic board look and a 3D view, drawn by the same code as CopperReview.

## Decisions

- **A lock is a source edit.** Locking a part writes its position, rotation and
  side into the `.copper` file at once. There is no separate review step and no
  session-only lock while the source is writable. Parts that are moved but not
  locked stay session seeds, so the placer may still move them.
- **Validation replaces approval.** Every direct save runs the same checks a
  reviewed save runs (electrical identity, ERC, rebuild, placement legality,
  copper and drill findings, input and reference digests). A failing check
  writes nothing and names the reason.
- **Undo replaces confirmation.** Ctrl+Z reverts the last source write. The
  source diff stays available on request.
- **Reviewed saves stay** as an option for whole-layout saves and for feature
  edits, until E2 and E3 make them direct too.
- **Speed work comes before WebAssembly.** WebAssembly is 1.1–1.2 times slower
  than native on compute. It is worth doing for hosting and a VS Code webview,
  not for speed, and it needs P1 and P2b first.
- **No native rendering.** The measured cost is session compute and rebuilding
  the whole scene, not drawing. If drawing becomes the limit, move the board
  view to canvas or WebGL in the same page.
- **One renderer for the realistic look and 3D.** CopperReview already has both
  (`board-look.js`, `view3d.js`, `model3d.js`, `silk-text.js`, about 750 lines
  without dependencies), and it gets component bodies from CopperScript
  (`generate_body`). The renderer moves into CopperScript as a shared web
  package; CopperReview and the editor both use it.
- **CopperReview stays read-only.** It reviews a finished export. The editor
  works on the live, unrouted session and writes source. They share drawing
  code, not roles.

## Steps

One branch or PR per step. Every step keeps `cargo test --workspace --release`
passing.

### Fewer clicks

| Step | Work | Done when |
|---|---|---|
| E1 | `save_lock`: lock, unlock or re-pose one part and save it in one request. **L** saves position, rotation and side locks; **U** removes them; dragging, rotating, flipping or nudging a locked part saves the new pose. Ctrl+Z and Ctrl+Shift+Z fall through to source undo and redo when the session history is empty. A pose finer than 0.0001 mm (an auto-placed seed) is rounded to the micrometre when saved. A lone constraint is removed with its line. | `crates/copper-editor/tests/save_lock.rs` covers save, re-pose, refusal on an overlapping pose with the file unchanged, unlock and source undo/redo; the browser flow was tried by hand on a three-part board. Implemented 2026-12-01. Not yet: locked parts inside a multi-selection, and members of a locked rigid unit, still cannot be dragged |
| E2 | Save moved parts only. **Save** (and Ctrl+S) writes locks for the parts moved or selected in this session instead of every part, in one step. "Lock whole layout" keeps today's behaviour behind the review. | `save_placement` with no names saves the moved parts, with names those parts; tests cover both, the nothing-moved refusal and that unmoved parts get no constraint. The whole-layout review moved to **More**. Implemented 2026-12-01 |
| E3 | Direct save for mechanical and physical features (holes, keepouts, outline, artwork): valid means saved, invalid means shown. Staging several edits stays for edits that are only valid together. | Feature edits need one action; the review panel opens only on request or on a conflict | Implemented 2026-12-01: the page saves a validated feature review in the same step, and every source edit uses the draft rule |
| E4 | Setting "Review source changes before saving" (off by default) that restores the two-step flow for every source edit. | Both flows covered by tests | Implemented 2026-12-01 as More → Review source changes before saving; `save_lock` and `save_placement` take `review: true` |

E1 and E2 follow-up (2026-12-01): a direct save no longer needs the whole
layout to be legal. On CopperAssetTracker the layout opens with 21 overlaps and
7 unmet distance rules among unplaced parts, so no part could be locked at all.
The save is now refused only for problems among source-fixed parts or problems
the edit adds (`Workspace::validate_against`, `rejection_reasons_among`).

`cargo run --release -p copper-editor --example editor_timing -- BOARD.copper`
times open, scene, a move and a lock save on a board, and checks the
incremental ratsnest against a full one.

### Speed

| Step | Work | Done when |
|---|---|---|
| P0 | Hash each package file once per run. Measured on CopperAssetTracker: `copper check` took its CopperLib inventory 24 times, and an editor open took the `kicad-footprints` inventory (12,011 files) 5 times at 1.35 s each; every source save in the editor repeated them. `module_inventory` now keeps a file's hash for the run while its size and modification time are unchanged. | Implemented 2026-12-01. Same scene bytes and lock results; timings in the table below |
| P1 | Verify package files against `copper.lock` where they are read (wasm plan P1). Under `--locked`, a fetched module is no longer inventoried whole: the locked files directly in each imported package directory must be exactly the lock's, and each asset is hashed when resolved. `copper lock` and unlocked runs still inventory whole modules; so do local `replace` directories. | Implemented 2026-12-01 for native reads. Unit tests cover a changed, added and removed file in a read directory, a changed asset, and an unread file that differs. Not done: the `Files` reader the browser build needs (W1) |
| P2b | Incremental legality (wasm plan P2b): a move re-checks only pairs that involve moved parts. | Same reasons as today after every operation; under 16 ms per move on CopperProbe | Done 2026-12-01 for the rejection reasons: `ReasonMemo` keeps each pair's drill and courtyard verdict and each part's stand-alone verdict by pose, dropped when a rigid unit moves or the reserved corridors change, and the enclosure check no longer copies every placement when the board has no tool-access regions. The reasons were identical on 1,500 random layouts of CopperAssetTracker (203,718 lines) and 600 of CopperProbe (100,764 lines). Per layout: 19.6 → 8.0 ms and 42.2 → 9.9 ms; a move and discard on CopperAssetTracker 70 → 50 ms. The 16 ms target per move is not met: the rest of a move is scene assembly |
| S1 | Scene deltas. Operations return the changed components, airwires and validation instead of the whole scene (418–609 KB on the consumer boards), and the page updates those nodes instead of rebuilding the SVG. | Byte-identical full scene after applying deltas, checked in tests; scene bytes per move recorded |
| S2 | Source saves without a full rebuild where the edit cannot change anything but one pose: a direct lock save takes about as long as a source review does today (about 2 s on `full_vertical`). Reuse the compiled design and footprints; recompile only the edited declaration's effect. | A lock save under 300 ms on `full_vertical`, with the same validation results |
| S3 | Live drag feedback (wasm plan W6): legality reasons and exact airwires for the moved parts on each frame. Needs P2b. | Per-frame check under 16 ms on CopperProbe Implemented 2026-12-01 without P2b: a read-only `probe` checks only the moved unit against the others (hard rules), one request at a time; the part is marked and its conflicts named. Exact airwires still update on release |

P0 timings on CopperAssetTracker (83 parts, `--locked --offline`, release
build, one Windows machine, warm disk, 2026-12-01):

| Command | Before | P0 (per-run hashes) | P0 + P1 |
|---|---|---|---|
| `copper check board.copper` | 2.6 s | 0.7 s | 0.16 s |
| `copper edit-mechanical --scene-output` (open and first scene) | 10.8 s | 3.2–4.1 s | 0.6 s |
| The same, first run after a rebuild of `copper` (disk cache largely evicted) | 79 s | 78 s | 1.2 s |

The scene is byte-identical in every column. With P0 alone and
`COPPER_INVENTORY_CACHE=stored` the open took 2.1–3.1 s; that mode stays off by
default because it lets a digest from an earlier run stand in for current
bytes, and P1 made it unnecessary for locked runs. See
[footprint dependencies](footprint-dependencies.md) for what each mode hashes.

S0 (2026-12-01), measured with `editor_timing` on CopperAssetTracker (88
parts, 479 KB scene, a layout with 28 rejection reasons):

| Step | Before | After |
|---|---|---|
| Scene of an unchanged session | 14.5 ms | 7.4 ms |
| Move preview (one request) | about 58 ms | about 45 ms |
| Move preview and discard | 92 ms | 70 ms |
| Lock save or its refusal | 450–700 ms | not changed |

What S0 changed, with the same scene bytes:
- The parts of the scene that come from the source text alone (power nets,
  source features, mechanical features, lock ownership) are computed once per
  source revision instead of on every scene.
- The static scene parts of the accepted board, the preview and a source
  review are all kept; one slot made a preview and the accepted board evict
  each other.
- The ratsnest stays incremental on boards with hard macros unless a macro
  member moved, and its cache shares the board instead of copying it.
- Input digests checked before every operation are kept while a file's size
  and modification time are unchanged (the lock file alone is 2 MB).

Where a move preview's 45 ms goes now: rejection reasons 21 ms, ratsnest cache
bookkeeping about 6 ms, components 2.5 ms, the rest assembling and copying the
scene. The reasons run only while the layout is not legal: a legal layout
costs 1.4 ms for the hard check. That changes P2b's value: it pays on
unplaced boards, not on placed ones, and the scene size (S1) is now the larger
cost for a placed board, in the server and in the page.

S1 measured, not built (2026-12-01). In the page, on CopperAssetTracker: a
full redraw of the board (3,971 SVG nodes) takes 11 ms, fetching and parsing
the 479 KB scene 17 ms, and a move request 54 ms round trip, of which about
45 ms is the server. Sending deltas would save about 10 ms per operation and
the redraw is already cheap, so the protocol stays as it is. Revisit if a
board's redraw passes one frame (16 ms) by a wide margin.

S2 (2026-12-01), measured with `editor_timing --write` on a copy of
CopperProbe (168 parts, all locked, so every move there is a source save):

| Step | Before | After |
|---|---|---|
| Open the session | 1.8–4.3 s | 0.57 s |
| Lock save of a moved part, with its undo | 4.6 s | 1.4 s |

- A source compile walked the local `replace` directory of CopperLib (538
  files) about 26 times, 24 ms each: 95% of a 0.65 s compile. A resolver now
  inventories each directory once per compile.
- After writing, the session compiled and built the source again to learn the
  poses it gives. The validation had just done both; its result is reused.
- Copper and drill findings the layout already had no longer block a save.
  CopperProbe's working copy has pad-spacing findings between unrelated parts,
  so no source edit could be saved there at all.

A save is now about 0.7 s on that board: build 0.13 s, legality 0.14 s, the
copper check 0.17 s (twice while the layout has findings), the scene 0.08 s.

### Usage

| Step | Work |
|---|---|
| U1 | Marquee selection; align and distribute for the selection. Implemented 2026-12-01: a left drag on empty board selects the parts inside, and four arrange actions move the selection in one `move_many` preview. Arranging works on part origins, not body edges |
| U2 | Net highlighting from a pad or the net list. Implemented 2026-12-01 (double-click a pad, or View → Highlight net) |
| U3 | Persistent problems panel with click-to-zoom; distance readouts while dragging. Implemented 2026-12-01; the readout gives landing position, movement and airwire length, not distances to rule partners |
| U4 | Touch and pinch gestures. Implemented 2026-12-01: one finger drags or pans, two fingers pinch and pan. Tried with synthetic pointer events only, not on a touch screen |
| U5 | `copper place BOARD.copper --json`: apply move, lock and save operations from a file and print the source diff, legality and constraint results without a server. Implemented 2026-12-01 as `copper place BOARD --operations FILE [--write] [--json]` |
| U6 | Placement conflicts as `copper issues`-style records, so `copper view` and CopperReview can frame them. Partly done 2026-12-01: `copper place --json` reports each problem as such a record with a frame, and a layout summary. Not done: `copper issues` and `copper view` do not read a placement report yet |

### Realistic look and 3D

| Step | Work | Done when |
|---|---|---|
| R1 | Move CopperReview's renderers into a CopperScript web package beside `copper-web`, with their tests. CopperReview consumes the package at its pinned CopperScript version. | CopperReview draws the same images from the package | Half done 2026-12-01: the four renderer modules are in `crates/copper-editor/assets/render/`, copied unchanged from CopperReview `8d8c5bc`. CopperReview still has its own copies; switching its build to take them from its pinned CopperScript needs this branch merged first |
| R2 | Editor scene adapter and a body endpoint: the server returns generated bodies and cached STEP or VRML models for the session's footprints. | Bodies for the demo board and CopperAssetTracker load in the editor | Done 2026-12-01: `renderScene` in `editor.js` converts the editor scene in the page, and `GET /api/bodies` returns the generated body of each placed footprint. Vendor STEP or VRML models are not served |
| R3 | Realistic look as a view mode in the editor (mask, silkscreen, pads), on the live session. Editing works in it. | Screenshots checked against CopperReview for the same board | Done 2026-12-01 (Realistic, **V**). Looked at on CopperAssetTracker; not compared pixel for pixel with CopperReview |
| R4 | 3D as an inspect-only view in the editor, with CopperReview's view keys. | Same camera and bodies as CopperReview for an exported board | Done 2026-12-01 (3D, **3**), with CopperReview's camera and view keys but without its axis indicator |
| R5 | Fix the shared limits once: the real outline with cutouts and holes, the stackup's board thickness, back-side parts and rotated or offset models checked against KiCad. | Compared with `kicad-cli pcb render` on two boards | Partly done 2026-12-01: the 3D board follows the outline, cutouts, holes and slots (`triangulateLoops` in the shared `model3d.js`, `tests/render-outline.mjs`) at the stackup thickness. Not done: back-side parts and rotated or offset models compared with `kicad-cli pcb render` |
| R6 | Enclosure inspection in 3D: height limits and tool-access regions from source drawn as volumes, with the parts that break them marked. | The deferred item in the mechanical editor guide is closed | Done 2026-12-01: amber frames for height limits, blue frames for tool-access regions, breaking parts in red. Checked on a copy of `examples/mechanical_anchors` with one part made too tall |

### WebAssembly

Done 2026-12-01 by a shorter route than the [WebAssembly plan](editor-wasm-plan.md):
the native session compiled to WASI (`crates/copper-editor-wasi`) over an
in-memory file system in a worker, with no change to the compiler. The
direct-save rule carries over: on Chromium a valid lock writes the opened file;
other browsers get the demo and a download.

- Checked under Node on CopperAssetTracker: the scene equals the native one
  apart from paths; open 1.9–2.8 s with 427 of 12,630 files (9 of 132 MB)
  loaded in 4 rounds (`node tests/editor-wasi.mjs`).
- Checked in a browser: the demo board (move, lock, undo, 3D), and the folder
  path against the browser's private file system, which has the same API: a
  lock was written to the file, nothing else was left in the folder, and an
  outside edit was reloaded. The folder picker itself and a real project
  folder in a browser were not tried.
- Published 2026-12-02: the Pages workflow builds and tests the module and
  serves the editor at `https://andenore.github.io/CopperScript/editor/`.
- Not done: auto-placement in the browser, the VS Code
  webview, and the plan's file abstraction (W1, W2), which would make the
  module smaller and let dependencies be fetched.

Also from this work, for both editors: a move is applied when it adds no hard
placement problem, instead of only when the whole layout is hard legal. The
demo board opens with one part on a cutout, and no move could be applied until
every problem was fixed inside one preview.

## Order

1. E1, then E2 (fewer clicks, small).
2. P1 and P2b (they also unblock WebAssembly and live feedback).
3. S1, S2, S3.
4. U1–U3.
5. R1–R4, then R5 and R6.
6. E3, E4, U4–U6 as they come up.
7. W1–W7.

## Open questions

- R1 has not been sized against the renderers' assumptions about CopperReview's
  scene shape; the adapter in R2 is the unknown part.
- S2 needs a rule for which edits may skip the rebuild. Start with fixed
  placements of parts that no relative constraint, attachment or macro names.
- **Save** in E2 locks parts moved by an applied auto-placement as well as
  parts moved by hand, because the session does not record who moved a part.
  Decide whether auto-placed parts should stay drafts.
