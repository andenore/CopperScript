# Board renderers

`board-look.js` (realistic 2D look), `view3d.js` (WebGL view), `model3d.js`
(board and body triangles, VRML reading) and `silk-text.js` (silkscreen text)
draw a board scene in millimetres with y down and KiCad layer names.

They were written for CopperReview and are copied here from
`copper_review/web/` at CopperReview commit `8d8c5bc` (2026-11-22). One change
has been made since: `model3d.js` gained `triangulateLoops`, and `buildSoup`
draws the board from `scene.board.outline_loops` (outline, cutouts and holes)
when a scene gives them, instead of the bounding rectangle
(`tests/render-outline.mjs`). The
physical editor serves them as they are and gives them its own scene through
`renderScene` in `editor.js`.

Ownership: this directory is the source. CopperReview keeps copies in its
`copper_review/web/` that must equal these files at the commit in its
`.copperscript-version`; its `npm run sync:render` copies them and its Pages
workflow fails when a copy differs. Change a renderer here, then move
CopperReview's pin and sync.
