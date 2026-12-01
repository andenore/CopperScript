# Physical, mechanical and definition editor

Status: implemented contract in CopperScript; this guide describes supported
behavior and current limitations. The source and scene protocols remain authoritative.
This is a physical-intent editor, not a schematic editor or another PCB router.

## Ownership and user workflow

The tool, reusable UI assets, CLI, scene protocol and tests belong in the
CopperScript repository. Generic algorithms belong in the `crates/` workspace (the editor is
`crates/copper-editor`); no example part,
reference, path or board geometry may be encoded there. Libraries own reusable
footprints and hard macros; board projects own their source and constraints.

1. Open a board and resolve its pinned packages and actual footprints.
2. Define its outline, cutouts, holes and mechanical clearances.
3. Preview rough automatic placement and apply a chosen result.
4. Enable ratsnest, adjust selected connectors/test points/components and lock
   their intended poses. Use numeric dimensions as well as dragging.
5. Place the remaining movable components while preserving fixed intent.
6. Save reviewed source edits, rebuild, route, refill and run native DRC.

Neither a useful preview nor a short ratsnest establishes routability, electrical
function, impedance, assembly suitability or manufacturing qualification.
Independent CAM qualification is not a prerequisite for editor use.

## Opening boards, macros and profiles

`copper edit design.copper` opens the shared physical editor; `edit-mechanical`
remains a compatible alias. The top-level declaration selects board mode, macro
authoring in local coordinates, or standalone `board_profile` authoring. Macro
view bounds are a viewport, not a manufactured board outline. Placement overlays,
templates and externally supplied hard-macro scenes remain board-only options.

Omitting `--layers` selects the declared source stackup, or the smallest supported
2/4/6-layer stack containing the source's copper layers and macro requirements.
An explicit `--layers` remains strict. Fabrication profiles remain explicit; layer inference does not select
a vendor or certify its processes. Use a board's configured Make `edit` target
when its fabrication profile or other physical settings are supplied by the build.

For example, the full-vertical build requires six layers and its selected profile:

```console
copper edit examples/full_vertical/board.copper --fab-profile jlcpcb-six-layer
```

Open a macro's `.copper` definition rather than an individual `.kicad_mod`
footprint. Managed-cache definitions use the consuming project's dependency pins
and remain read-only. When authoring a separate local library definition, use
`--project PATH` to select the consumer manifest supplying its pinned dependencies.

On initial open, the editor prepares every dependency explicitly declared in the
nearest `copper.mod`, including source packages, footprints and macro assets.
It downloads missing modules into the normal package cache, verifies existing
inventory pins, and atomically adds missing entries to `copper.lock` only after
preparation succeeds. It preserves unrelated entries and rejects changed pinned
content. Missing manifests or undeclared URL dependencies remain explicit errors;
the editor does not choose versions or create manifest requirements.

Use `--offline` for cached/local inputs only, or `--locked` to require all pins
already exist. After preparation, opening geometry, previewing, reviewing and
saving use locked/offline inputs. Reopen after a dependency failure to retry.

## Physical feature authoring

The physical-feature panel exposes source-owned placement and routing constraints,
copper zones, via-in-pad and hole-clearance rules, stackup declarations, and board
artwork. Select an existing feature or a catalog entry, edit its named properties,
then review the source diff before saving. Values use CopperScript expressions
and engineering units; this panel is not a connectivity autorouter or a filled
copper verifier. Stackup changes are reviewed as a complete declaration.

Use **Stage change** for related edits and **Review staged changes** to validate
them atomically, such as a new macro net and its pad assignment or paired routing
rules. Staged forms are temporary and are cleared when the source revision changes.
The shared source diff, Save and undo controls apply to the complete batch.

Macro members can be dragged into a reviewed source pose. **Pick a point on the
canvas** updates a position or an indexed track/polygon vertex; pad-referenced
endpoints require an explicit literal edit before they can be detached. Copper
zones also offer **Draw a polygon boundary**. Distance/alignment dimensions use
resolved physical anchors. Layer-stack rows and zone/corridor/breakout overlays
show source intent, not verified fill or signal-integrity qualification.

Select an imported macro/profile feature and choose **Open definition** to open
its owning file. Cached dependency definitions remain read-only. Standalone
opens a separate authenticated local view.

Macro authoring exposes member poses, tracks, vias, polygons and contract geometry
through the same source-review workflow. Profiles expose their mechanical items
and connector roles independently of a consuming board. Existing source comments
and unrelated declarations are retained. Validation rejects malformed definitions
and invalid geometry; consumer-dependent integration and qualification remain
pending. Board instances retain their rigid ownership while definitions are
authored separately. Source changes make downstream generated outputs stale.

## Authoritative data and persistence

`.copper` remains authoritative. Geometry lives in `MechanicalDesign`, alongside
electrical `Board` in `Design`; it never becomes schematic geometry or electrical
connections. Existing physical-intent constraints lower to physical IR. The UI
scene is a derived view, not a second netlist or authoritative floorplan.

Saving changes updates the board's mechanical declarations and relevant physical
constraints. Generated KiCad files, JSON scenes, view state and solver reports
are outputs only. Do not rewrite imported library definitions. Hierarchical
targets identify resolved instance paths and lower back to source-level targets.
Rigid clusters/hard macros move as units; a user cannot detach their members or
discard private copper by dragging a component.

Source edits require complete syntax spans, document revision checks and a
comment-preserving patch layer. Update owned existing declarations rather than
adding competing constraints. Present conflicting/unowned declarations for
resolution; declaration order must not decide which constraint wins. Validate
the prospective complete design before an atomic save, preserving file encoding
and line endings. Source undo/redo must use the same edit transactions.

Automatic placement is a preview, with explicit apply/discard. Applying poses
does NOT create fixed constraints for every component. Movable poses are session
seeds. Only deliberate locks are persistent design intent. Reopening a board
may regenerate movable poses. After dragging or auto-placement, the top action
**Save moved parts** locks the parts that moved (see
[Direct source locks](#direct-source-locks)), and **More → Lock whole layout
(review)…** proposes position, rotation and side locks for every part: inspect
the source diff, then **Save reviewed changes**. Either is an explicit decision
to fix those poses; move a locked part and its new pose is saved. Rigid macros save their anchors only; their members
and private copper remain immutable. Existing imported/attachment ownership is
preserved, and ambiguous ownership is reported before saving. Invalid placement
cannot be saved. Discarding a source review retains the placement draft.

The **Placement unsaved** indicator compares the layout with source-derived
poses. Saving an unrelated feature does not claim to save temporary placement;
the indicator remains until placement is saved.

**Reload source** (after an external save, for example from VS Code) discards
previews and undo history but keeps unsaved positions for parts that still exist
with the same footprint and that the new source does not fix; parts not moved in
this session take the new source's poses. The status line names the parts kept,
kept parts that now break a rule of the new source (for example a new allowed
orientation), and those reset because the new source fixes or changed them;
nothing is written to the source. The editor runs this reload automatically when
its tab regains focus, or when a drag finds the source changed, unless a source
review is pending or auto-placement is running; then use **Reload source** after
saving or discarding the review.

## Mechanical editing

The initial geometry palette uses supported circles, rectangles, simple polygons,
polygonal cutouts and named round NPTH holes. Holes expose finished diameter and
optional screw-head placement clearance. Distinguish substrate voids, placement
keepouts and copper keepouts; creating one must not silently create the others.
Plated/net-connected holes remain component pads, not unconnected NPTH features.

Named datums, dimension/edge-relative attachment, rounded corners, bounded exact
arc paths and NPTH slots are supported as described below. Unsupported geometry
fails rather than being silently approximated. References to
arbitrary edges must be stable IDs, not unstable polygon vertex indices.
Explicit connector-body overhang must be separate from copper-to-edge legality.
Enclosure/DXF overlays are reference data with explicit units/transforms and
asset identities; never silently heal a drawing into manufacturing geometry.
Full enclosure solid modelling, panels and general MCAD constraints are deferred.

## Component editing and placement

Render actual pads, courtyards, conservative body envelopes, mechanical holes,
regions, keepouts and footprint provenance. Front and rear share authoritative
board coordinates; the rear view is not mirrored (rear parts are drawn as seen
from the front, in the same coordinates). Include hierarchy,
reference search, zoom/fit, measurement, grid snapping and exact numeric editing.
Footprint origins and pad anchors must be labelled rather than confused with
component body centroids.

Support position-only, rotation-only and full-pose locks, side choice, placement
regions, alignment and allowed angles, including explicitly allowed 45-degree
increments. Honour existing source constraints and macro ownership. Explicit
editing of a source lock requires a reviewed source transaction; an ordinary
auto-placement or drag must not bypass it. Session locks must be visibly distinct
from source locks and must not be described as saved before source persistence.

Auto-placement reuses the existing connectivity-aware estimator,
legalizer and refinement engine. 'Place remaining' retains manual/source locks,
regions, allowed orientations, fixed sides and rigid geometry. Candidate
selection is deterministic; preview is cancellable and cannot mutate accepted
state on failure. Interactive hints may be approximate, but apply/save checks
use authoritative material/hard-geometry predicates; source saves and automatic
placement additionally enforce represented relative constraints. Validation reports
must explain the reference and rule involved, not merely say 'illegal'.

## Ratsnest

Offer global, selected-component and selected-net views; power/GND and side
filters reduce clutter without changing connectivity. Recompute as components
move or rotate, including nearest physical lands on repeated terminal numbers.

Build a deterministic Euclidean minimum spanning tree between explicit physical
connectivity islands. Edge weights use the nearest pad-centre pair between islands,
not component centres. Use shared copper-contact roots: repeated pad numbers alone
do not imply an internal conductive connection; declared internal pad groups do.
Already connected explicit macro/track/via copper joins islands. Zone outlines do
not. Initial endpoints are pads; arbitrary free-track/via endpoints and verified
native-filled islands are later extensions. Therefore a pad-anchored tree is a
guide, not the minimum physical route or a copper continuity certificate.

Distinguish electrical guides from routed copper. A routed-board overlay must
identify the exact board revision; stale copper is visibly stale and cannot hide
new airwires. Filter state changes only presentation, never compilation/ERC.

## Architecture and local security

The `copper edit-mechanical` binary serves a loopback HTTP service and a bundled
HTML/CSS/JavaScript SVG UI. Keep transport, scene, session operations and source
editing separate.

Bind only `127.0.0.1`, default to an ephemeral port, check Host and Origin, require
a random per-session capability header for every API request and reject cross-
origin requests. No CORS, arbitrary filesystem endpoint, shell endpoint or remote
UI/CDN resources. Send the token in the launch URL fragment, not query strings or
server access logs. Require bounded JSON bodies, explicit operation fields and
revision checks; serialize mutations. Asset/package resolution respects explicit
locked/offline options and search roots. A preview must not fetch new dependencies.

The scene contract carries integer nanometre geometry, decimal-angle strings,
source revision, session revision, source/session lock status, footprint warnings,
macro ownership and truthful feature capabilities. Convert to millimetres only
for presentation. Derived scene fingerprints are not manufacturing signoff.

Undo/redo is bounded. A new successful edit discards redo, whereas previewing or
rejecting a candidate leaves history intact. Successful mutations invalidate
older pending previews. Async jobs are bound to revisions and cancelled
or discarded when their input changes; stale results cannot apply.

## Launch and source editing

```console
copper edit-mechanical board.copper --locked --offline --footprint-root <root>
```

Keep the terminal alive for the local UI; Ctrl+C stops it. `--no-browser` prints
a private loopback launch URL. `--scene-output <new.json>` supports headless
inspection; `--layers`, `--fab-profile`, `--placement-templates` and repeatable
`--hard-macro` select the physical build. Proxy footprints are inspection-only.

Terminal startup reports source checking, footprint/dependency resolution and
session preparation before printing the private launch URL. Locked dependency
verification reads current relevant file bytes; it skips ignored Git/cache trees
without changing the inventory or lock checksum. Unnumbered NPTH pads remain
non-electrical and render their round or slotted drills normally.

## Direct source locks

With a writable board source, locking a part is a source edit. **L** (or **Lock
(save to source)**) writes the selected part's position, rotation and side into
its board-owned `fixed_placement` constraint in one request (`save_lock`);
**U** or **Shift+L** removes the constraint. Dragging, rotating, flipping,
nudging or typing a pose for a part that is already locked saves the new pose
the same way. No review step is shown.

The save runs every check a reviewed save runs: electrical identity, ERC, a
rebuild, placement legality, copper and drill findings, and the input and
reference digests. If one fails, nothing is written, the part returns to its
saved pose and the status line gives the reason. Ownership conflicts (imported
module, profile, attachment, shared constraint) are reported the same way. A
rigid unit locks through its anchor; a member cannot be locked on its own.

A direct save does not need the whole layout to be legal. Unlocked parts are
seeds, and a board often opens with some of them overlapping or far from the
part they must be near. The save is refused only when the source-fixed parts
would not be legal among themselves (their own poses, the pairs among them and
the relative rules that name only fixed parts), or when it adds a problem the
layout did not have before. Problems that only involve unlocked parts stay
listed under placement problems and do not block. The reviewed whole-layout
lock still needs a fully legal layout.

Parts that are moved but not locked stay session seeds. **Undo** and
**Ctrl/Cmd+Z** undo placement changes first and then the last source save;
redo works the same way. A pose with more than four decimals of a millimetre
(an auto-placed seed such as `28.333333mm`) is rounded to the micrometre when
it is locked; values on a grid are written exactly.

**Save moved parts** (the top **Save** button, or **Ctrl/Cmd+S**) locks every
part whose pose differs from the source, in one source edit (`save_placement`)
with the same checks. Parts that were not moved get no constraint, so the
placer may still move them. **L** on a multi-selection locks the selection the
same way. Parts moved by an applied auto-placement count as moved.

Feature edits (holes, keepouts, outline, artwork, saved source locks) are
saved the same way: the button says **Save …**, the server validates the edit
and writes it in the same step, and an invalid edit writes nothing. Staging
several edits still validates them together.

**More → Review source changes before saving** restores the two-step flow for
every source edit: locks, Save and feature edits then show their diff and wait
for **Save reviewed changes**. The choice is remembered in the browser.

Read-only scenes keep the session-only lock. **More → Lock whole layout
(review)…** always locks every part through a reviewed diff; see the
[improvement plan](editor-improvement-plan.md).

## Reviewed persistent editing

The local editor now supports reviewed source saves. Select a component, enable
**Edit source locks**, choose position/rotation/side independently (rotation and
side are under **Rotation and side locks**), enter the intended pose, and choose
**Review pose and locks**. Review the complete source diff and geometry before
**Save reviewed changes**. Clearing
a lock removes only its owned properties. Imported module/profile poses require
editing their public binding or original owner; the editor reports this conflict.

Board-owned constraints may address resolved descendants as `MODULE/COMPONENT`.
Electrical connections still cross module ports. Movable automatic placements
remain session seeds and are never silently converted into fixed constraints.

Mechanical features have stable IDs and exact CopperScript literal properties.
The palette supports circle/rectangle/polygon outlines, NPTH holes with screw-head
clearance, polygon cutouts, side-specific placement keepouts and layer-specific
copper keepouts. Select a feature to update its properties or review its removal.
Polygon vertices can be entered numerically or clicked on the snap grid. The
measurement tool reports distance and coordinate deltas between snapped points.

Refreshing or reopening the browser view retains pending
placement and source reviews in the running session, including the proposed
geometry and apply/save controls. The save hint explains which changes persist;
a successful save is explicitly reported. Restarting the service reconstructs
only persisted source intent.

The sidebar has **Components**, **Mechanics**, **Properties** and **View** tabs. Left/right arrows
and Home/End switch tabs with keyboard focus. Component selection on the board
opens Components; switching tabs preserves typed pose values. Leaving Mechanics
turns off active polygon drawing and measurement so hidden tools cannot consume
board gestures.

The top bar contains board identity, source status and reviewed Save. **More**
contains source reload/history and a view refresh; temporary placement Undo/Redo
stays above the board. Board selection stays with the CLI launch command. Pending placement
Apply/Discard appears beside the board, while pending source diffs and their
Discard action appear under the file bar. These are separate transactions.

Advanced drag, ratsnest and lock settings are collapsible. The mechanics form
offers only the supported shapes for its feature type, hides shape/name selectors
where they do not apply, and shows absolute/relative and pad/mating-face anchor
fields only for the selected mode. Hidden incompatible fields are excluded from
review requests; exact source literals and existing validation remain authoritative.

Contributor browser verification uses disposable copies and fresh sessions. The
Python browser smoke runner (`tests/browser/run-editor-smokes`) was removed
with the Python implementation; `cargo test -p copper-editor` covers the
sessions and transactions.

Install Playwright/Chromium in the test environment first, or set
`COPPER_PLAYWRIGHT_MODULE` and `COPPER_BROWSER_EXECUTABLE` to existing local tools.
The runner never downloads tools and writes only disposable `build/` copies and
screenshots. The browser checks assert source-byte preservation or exact undo.

Every source candidate is compiled and physicalized in memory using offline,
locked dependencies. Electrical identity, placement rules, substrate topology,
pad/drill clearances and copper keepouts are checked. Saving checks the revision
again and uses a same-directory fsynced temporary file and atomic replacement,
with an exclusive lock between cooperating editor sessions. Source history is
bounded and uses the same checks. **Reload source** explicitly discards session
previews/history after an external edit. No background source merge occurs.

Placement and source history are separate. Successful source changes rebuild
unrouted physical intent and flag routing/fill/manufacturing outputs stale.
Reopening reconstructs source locks; movable seeds can change. Re-run the build
before using existing manufacturing output. These checks are not routing signoff.

Automatic placement runs in a cancellable process without a time limit, with
phase progress, elapsed time and a cumulative performance profile. It continues
until the planner completes, reports an error or the user presses Cancel placement.
The service remains usable during computation. Manual edits cancel older work, and a changed source/session
revision discards the result. Only incident ratsnest nets are recomputed for pose
changes; exact graph semantics remain unchanged.

Hard-macro preview copper (and its whole-board DRC acceptance) is rebuilt only
when the board changes in anything other than the poses of parts outside the
macros; moving those parts reuses it, and their clearance to macro copper is
reported by placement legality. A failed materialization is retried whenever
anything on the board changes. Via-in-pad arrays are always
recomputed. On examples/full_vertical (55 parts) a move or discard takes about
0.3 s instead of 2-3 s; the remaining time is the per-part legality explanation.

Saving holds a `<file>.editor-lock` while it re-checks inputs and writes the file.
A lock older than 120 s is left over from a crashed save and is removed
automatically (atomically, so a live lock is never removed); a fresh one means
another editor is saving, so retry.

## Routed reference and connectivity evidence

The compiler writes a route-intent sidecar and the shared Make runner records its
digest. After a fresh `make route`, export an editor reference with native KiCad
Python (on Linux typically `/usr/bin/python3`; on Windows KiCad's `bin/python.exe`):

```sh
make EXAMPLE=mechanical-editor editor-overlay RUN_DIR=build/my-run KICAD_PYTHON="C:/Program Files/KiCad/10.0/bin/python.exe"
make EXAMPLE=mechanical-editor edit EDITOR_ARGS="--overlay build/my-run/editor-overlay.json"
```

Direct CLI equivalent: `copper editor-overlay build/my-run/run.json
--kicad-python <interpreter> -o build/my-run/editor-overlay.json`. The output must
be a new JSON file beside the run manifest; evidence files are never overwritten.
Old builds without the intent sidecar must be rerun. A failure draft may be
inspected, but missing saved-fill/native-DRC evidence grants no plane connectivity.

Actual filled rings (including holes/fractured boundaries) are extracted read-only
from the native board. **Zone intent outlines never count as filled copper.** The
reference has source, electrical/dependency, physical, PCB, DRC and content digests.
The native report applies only to those exact saved PCB bytes. A zero-open matching
report closes presentation airwires; partial reports retain native-open markers and
explicit-copper island airwires. This is connectivity evidence, not release signoff.

Router poses seed the session without freezing components. Moving a part or
changing source, dependencies, footprints or rules fades/labels the reference
STALE and restores unrouted source airwires. Undo/discard can restore the exact
matching state. Persistent edits always rebuild unrouted intent, not old copper.
Layer/side/net/component/signal-supply filters and optional airwire labels/costs
help inspect the result. Costs are straight-line MST estimates, not detailed route
predictions.

## VS Code

The VS Code mechanical custom editor was removed in extension 0.4.0 with the
Python document backend. Use the browser editor
(`copper edit-mechanical BOARD.copper`); the extension keeps the language
server and syntax highlighting.
Advanced mechanical intent is specified in
[advanced mechanical intent](advanced-mechanical-intent.md) and its supported
source forms in [mechanical language](mechanical-language.md).

## Responsiveness and keyboard access

Ratsnest island MST uses an exact spatial Boruvka search. Bounding boxes and
uniform-component labels eliminate unnecessary distance checks while preserving
the exhaustive Kruskal tree and its deterministic tie ordering. Memory remains
linear; pathological coincident/interleaved islands may still need quadratic work.
Incident-net caching remains in place. Immutable geometry and full placement
legality are also reused for unchanged job-status polls.

Footprints expose accessible button names/selection and a roving keyboard focus.
Use arrows (Shift: ten snaps), R for the next explicitly allowed rotation, +/− for
zoom, F for fit, and Escape to cancel/reset gestures/measurement. Each partial
source lock restricts only its own dimensions. source edits require review as
before. SVG is assembled off-document before one DOM replacement.

## Advanced mechanical authoring

Named datums/edges attach component origins, pads or audited mating-face points.
Dependency/conflicting-owner checks prevent silent retargeting. Body-only overhang
allowances never relax copper containment. Enclosure height limits reject unknown
heights; moving tool-access regions are distinct from copper keepouts.

Rounded outlines and closed ordered line/arc paths retain exact manufacturing
primitives. Edit all joined endpoints in the Closed line/arc path panel and
review/save one transaction; invalid intermediate joins never enter accepted
state. Initial curved queries require convex paths/arcs <=180 degrees; unsupported
geometry fails. Board-owned NPTH slots exclude material and export oval/G85 drills.

Locked DXF guides use explicit units/frame/transform and SHA-256, never material
or copper credit. The view toggle and side filter affect display only. Guide
geometry cannot be dragged; project-owned declaration transforms can be reviewed
like other source edits. Imported owners stay read-only. Changed asset bytes stale
the guide and block edits until reload, with no silent checksum update. Native
manufacturing excludes guides entirely. Enclosure limits and tool-access
regions can be inspected in the 3D view; DXF guides are 2D only.


## Selecting and arranging several parts

Drag on empty board with the left button to draw a selection box: the visible
parts whose origin lies inside it are selected. Shift adds to the selection; a
click on empty board clears it. Shift-click still toggles one part.

With two or more parts selected, **Arrange selection** in the Components tab
offers **Align in a column** and **Align in a row** (the selected parts take
the X or the Y of the part selected last) and, with three or more,
**Distribute across** and **Distribute down** (even spacing of the origins
between the outermost two). Each is one move (`move_many`) and one undo step,
checked like a drag. A locked or attached part, or a member of a rigid unit,
in the selection stops the arrangement and is named.

## Without a browser: `copper place`

`copper place BOARD.copper --operations FILE.json` runs the same session
operations from a file, for scripts and agents. The file is a JSON array of
operations without their `revision`:

```json
[
  {"action": "move", "reference": "R1", "x_nm": 10000000, "y_nm": 10000000, "rotation": "0", "side": "front"},
  {"action": "move_many", "moves": [{"reference": "R2", "x_nm": 20000000, "y_nm": 10000000}]},
  {"action": "save_placement", "references": []}
]
```

A move that passes the hard rules is applied; one that does not is refused
with its reasons, the run continues, and the exit status is 1. A source edit
(`save_lock`, `save_placement`, a feature edit) is validated and its diff
printed; `--write` saves it, and without `--write` the source is left
unchanged and later operations do not see it. The run ends with the layout's
legality, its placement problems and its unmet relative rules. `--json` prints
the same as a `copperscript.place/v1` document, which also carries a
`summary` (part, locked-part and airwire counts and the unrouted length) and
`issues`: each placement problem as a record with the fields `copper issues`
uses (`id`, `stage` = `placement`, `code`, `title`, `objects`, `window_mm`),
so a viewer can list and frame it. Build options (`--locked`,
`--offline`, `--fab-profile`, `--layers`, `--footprint-root`,
`--allow-proxy-footprints`) are those of `edit-mechanical`.

## In the browser, without a server

`node scripts/build_editor_web.cjs` (after `cargo build --release -p
copper-editor-wasi --target wasm32-wasip1`) writes a static site to
`build/editor-web`. It is the same editor: the same page, script and session,
with the session compiled to WebAssembly and run in a worker.

**Open project folder…** asks for a folder (Chromium browsers) and edits it in
place: a lock or Save is written to the board file, and a change made to the
file elsewhere is picked up as in the desktop editor. Nothing is uploaded. The
folder must already have its dependencies in `.copper-cache`; nothing is
fetched. Only the files the board reads are loaded. **Open the demo board**
needs no folder; its saves stay in the page, and **More → Download board
source** gives the result.

Auto-placement, macro and profile definition sessions and the routed overlay
are not available there. See `crates/copper-editor-wasi/README.md`.

## Realistic look and 3D

**Realistic** (or **V**) draws the side in view as the board looks: solder
mask, silkscreen, metal pads, paste and lit part bodies, under the same
selection, drag and lock handling as the plain view. It follows every move and
view change. It is a picture, not a check: mask expansion and paste reduction
are not modelled, and each body is a box sized from its pads.

**3D** (or **3**) shows the board and a generated body for every part: drag
orbits, Shift-drag or right-drag pans, the wheel zooms, **7**, **1** and **3**
look from the top, front and right (with Shift from the bottom, back and
left), **5** switches between perspective and orthographic, and Escape
returns. The view is for inspection; editing stays in 2D, and the 3D view
follows the layout when it changes. The bodies are the approximate ones the
KiCad export writes for every footprint (`/api/bodies`), not vendor STEP
models. The board is drawn with its outline, cutouts, holes and slots at the
stackup thickness.

The 3D view also shows the enclosure intent from source: each `enclosure`
height limit as an amber frame at its height over its outline, on its side of
the board, and each `assembly_access` region as a blue frame 5 mm tall. A part
the session reports as breaking a limit or a region is drawn red and named in
the status line. The generated body keeps its own height; a `component_height`
changes the check, not the drawing.

Both views are drawn by the renderers CopperReview uses
(`crates/copper-editor/assets/render/`), from the editor's own scene.

## Nets, problems and drag readout

Double-click a pad, or choose **Highlight net** in the View tab, to highlight
a net: its pads and airwires are drawn bright and the rest dimmed, and the
status line gives its pad, part and airwire counts and the unrouted length.
Escape or a second double-click clears it.

While the layout has placement problems, a **placement problems** list sits
above the board for the accepted layout or the preview on screen. Each entry
is a button that selects the parts it names and frames them.

While dragging, the status line shows where the part will land on the snap
grid, how far it has moved, and the number and total length of its airwires at
that position. The session is asked whether the part may stand there (`probe`,
which changes nothing): while it may not, the part is drawn as invalid and the
status line names the parts it would conflict with, or says the position is
not allowed. The check covers the hard rules for the moved part or rigid unit;
the release is still what decides.

On a touch screen one finger drags a part or, on empty board, pans; two
fingers pinch to zoom and pan together. Selection boxes need a mouse.

## Inspection and temporary moves

Board silkscreen, generated Cu/name/version branding and imported footprint
silkscreen graphics are visible by default. The View tab offers separate
silkscreen/branding and decorative copper-artwork toggles, both respecting the
front/rear filter. Footprint graphics follow component poses; board artwork stays
in its accepted source position. Native geometry is used for shapes and source
version labels; text uses a preview font rather than KiCad's stroke font.
Visibility filters preserve unreviewed numeric pose drafts.
Source-owned board artwork is editable through the physical-feature panel;
imported footprint graphics remain owned by their footprint definition. Neither
grants connectivity or manufacturing credit. Existing copper reservations and
process checks still apply.

Wheel zoom is cursor-anchored; right-button drag pans. Numeric pose changes
require Apply/Discard; optional preview drags use the same revision protocol.
Shift-click selects a group; dragging or arrow movement translates it atomically.
Rigid members expand automatically. Unknown, source-position-locked, temporarily
locked or structurally invalid member edits reject the whole move without replacing
the current draft. Rigid ownership and source locks remain authoritative.

A move is applied when it adds no hard placement problem. The layout itself
need not be clean: a board that opens with unplaced parts in conflict can be
put right one part at a time. A pose that adds a problem (outside the board,
overlapping, in a keepout, at a disallowed orientation) stays a red temporary
draft that names what it added. Continue dragging, editing coordinates or
rotating that draft; it cannot be applied until it adds nothing. Valid default drags apply normally. Manual previews remain
editable until Apply/Discard, while automatic-placement candidates still require
Apply/Discard before manual adjustment. Escape discards a manual draft and restores
the accepted session poses. Refreshing the view retains the pending draft.

**Rotate left/right** and `R` / `Shift+R` cycle the selected component's supported
orientations, including while correcting an invalid draft. Keyboard focus follows
component selection on the canvas. Source rotation locks still require the
explicit source-lock workflow.

Apply checks hard-geometry legality. Relative distance/alignment
violations remain visible with measurements, limits and participating references;
automatic placement and source-save validation still enforce all represented
constraints. A temporary inspection pose is not saved intent.

Hovering a pad shows its electrical name, or physical number when unnamed; the
complete reference/net tooltip remains available. Visual body envelopes preserve
offset footprint origins and derive from graphics/pads, with a conservative proxy
fallback. Courtyards remain the placement authority.

| Shortcut | Action |
| --- | --- |
| `L` | Lock the selected part and save its pose to the source (session-only lock in a read-only scene) |
| `Shift+L` or `U` | Unlock the selected part and remove its source lock |
| `R` / `Shift+R` | Rotate to the next / previous allowed orientation |
| `S` | Toggle front/back when the side is not constrained |
| `Ctrl/Cmd+Z` | Undo |
| `Ctrl/Cmd+Shift+Z` or `Ctrl/Cmd+Y` | Redo |
| `Home` or `F` | Fit the board |
