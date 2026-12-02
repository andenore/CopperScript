// Assemble the browser-hosted physical editor as static files:
//   cargo build --release -p copper-editor-wasi --target wasm32-wasip1
//   node scripts/build_editor_web.cjs [OUTPUT_DIRECTORY]
// The output (default build/editor-web) can be served by any static host. The
// page, script, styles and renderers are the native editor's own files; only the
// transport differs (a worker instead of the loopback HTTP service).
const fs = require('fs');
const path = require('path');

const root = path.dirname(__dirname);
const out = path.resolve(process.argv[2] || path.join(root, 'build', 'editor-web'));
const assets = path.join(root, 'crates', 'copper-editor', 'assets');
const web = path.join(root, 'crates', 'copper-editor-wasi', 'web');
const wasm = path.join(root, 'target', 'wasm32-wasip1', 'release', 'copper_editor_wasi.wasm');

if (!fs.existsSync(wasm)) {
  console.error(`missing ${path.relative(root, wasm)}: build it with\n  cargo build --release -p copper-editor-wasi --target wasm32-wasip1`);
  process.exit(1);
}
fs.rmSync(out, {recursive: true, force: true});
fs.mkdirSync(path.join(out, 'render'), {recursive: true});

const copy = (from, to) => fs.copyFileSync(from, path.join(out, to));
for (const name of ['editor.js', 'editor.css', 'copper-logo.svg']) copy(path.join(assets, name), name);
for (const name of fs.readdirSync(path.join(assets, 'render')).filter(n => n.endsWith('.js'))) copy(path.join(assets, 'render', name), `render/${name}`);
for (const name of fs.readdirSync(web).filter(n => n.endsWith('.js'))) copy(path.join(web, name), name);
copy(wasm, 'copper_editor_wasi.wasm');

// The native page with relative asset paths, the worker transport and a start panel.
const start = `<div id="web-start" role="dialog" aria-labelledby="web-start-title">
<div class="web-start-panel"><h2 id="web-start-title">Open a board</h2>
<p>The editor runs in this page. A folder you open is read and saved in place; nothing is uploaded.</p>
<p><button id="web-open-folder" class="primary">Open project folder…</button> <button id="web-open-demo">Open the demo board</button></p>
<p id="web-start-status" role="status"></p></div></div>
<style>#web-start{position:fixed;inset:0;z-index:20;display:flex;align-items:center;justify-content:center;background:#0b1117cc}
.web-start-panel{max-width:34rem;padding:1.5rem 2rem;border:1px solid #44515b;border-radius:10px;background:#16212b}</style>`;
let page = fs.readFileSync(path.join(assets, 'index.html'), 'utf8');
const replace = (from, to) => {
  if (!page.includes(from)) throw new Error(`index.html no longer contains ${from}`);
  page = page.split(from).join(to);
};
replace('<html lang="en">', '<html lang="en" data-host="worker">');
replace('<title>', '<meta name="description" content="The CopperScript physical editor running in the browser: open a project folder, move and lock parts, and save back to the source."><title>');
replace('href="/', 'href="');
replace('src="/', 'src="');
replace('<script src="editor.js"></script>', `${start}\n<script src="editor.js"></script>\n<script type="module" src="web-host.js"></script>`);
fs.writeFileSync(path.join(out, 'index.html'), page);

// A small board of built-in parts, so the demo needs no package cache.
const parts = Array.from({length: 6}, (_, i) => `    component R${i + 1}: RESISTOR { footprint = "0402"; }`).join('\n');
const board = `// Demo board for the browser-hosted editor: built-in parts only.
board EditorDemo {
    use library "tiny";
${parts}
    net IN { R1.1; R2.1; R3.1; }
    net MID { R1.2; R4.1; R5.1; }
    net OUT { R2.2; R3.2; R4.2; R5.2; R6.1; }
    mechanical {
        outline rectangle { width = 40mm; height = 30mm; }
        cutout window polygon { vertices = [(27mm,18mm), (33mm,18mm), (33mm,23mm), (27mm,23mm)]; }
        hole H1 { position = (4mm,26mm); diameter = 2.2mm; head_clearance_radius = 2mm; }
    }
    constraint max_distance(R1, R4) { distance = 4mm; }
}
`;
fs.writeFileSync(
  path.join(out, 'demo-project.json'),
  JSON.stringify({board: '/project/board.copper', options: {allow_proxy: true}, files: {'/project/copper.mod': 'module example.com/editor-demo\n', '/project/board.copper': board}}, null, 2),
);

const size = name => fs.statSync(path.join(out, name)).size;
const total = fs.readdirSync(out, {recursive: true}).filter(n => fs.statSync(path.join(out, n)).isFile()).reduce((sum, n) => sum + size(n), 0);
console.log(`${path.relative(root, out)}: ${(total / 1e6).toFixed(1)} MB, of which the module ${(size('copper_editor_wasi.wasm') / 1e6).toFixed(1)} MB`);
