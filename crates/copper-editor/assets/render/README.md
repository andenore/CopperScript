# Board renderers

`board-look.js` (realistic 2D look), `view3d.js` (WebGL view), `model3d.js`
(board and body triangles, VRML reading) and `silk-text.js` (silkscreen text)
draw a board scene in millimetres with y down and KiCad layer names.

They were written for CopperReview and are copied here unchanged from
`copper_review/web/` at CopperReview commit `8d8c5bc` (2026-11-22). The
physical editor serves them as they are and gives them its own scene through
`renderScene` in `editor.js`.

Intended ownership: this directory is the source and CopperReview takes the
files from its pinned CopperScript version, so both tools draw alike. Until
CopperReview's build does that, a change made in either copy must be made in
the other.
