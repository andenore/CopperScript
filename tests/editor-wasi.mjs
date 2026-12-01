// The editor session as a WASI module over an in-memory file system:
//   cargo build --release -p copper-editor-wasi --target wasm32-wasip1
//   node tests/editor-wasi.mjs [PROJECT_DIRECTORY [FAB_PROFILE [NATIVE_SCENE.json]]]
//
// Without arguments it opens a two-part board of built-in parts, moves a part,
// locks it (a source save through the module's file system) and undoes that.
// With a project directory it opens that project's board.copper instead, loading
// only the files the session reads, and reports how many that took; with a scene
// written by `copper edit-mechanical --scene-output` it checks the two agree.
import {readFileSync, readdirSync, statSync, mkdtempSync, writeFileSync, rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import path from 'node:path';
import {fileURLToPath} from 'node:url';
import {MemoryFs} from '../crates/copper-editor-wasi/web/wasi.js';
import {EditorModule} from '../crates/copper-editor-wasi/web/editor-module.js';
import {openProject} from '../crates/copper-editor-wasi/web/project-loader.js';

const root = path.dirname(path.dirname(fileURLToPath(import.meta.url)));
const wasm = readFileSync(path.join(root, 'target/wasm32-wasip1/release/copper_editor_wasi.wasm'));
const SKIPPED = new Set(['.git', 'build', 'target', 'node_modules']);

/** List `directory` under `mount` in `fs` without reading any file; returns the loader for `EditorModule`. */
function mount(fs, directory, mountPoint) {
  const files = [];
  const walk = (real, virtual) => {
    fs.addDir(virtual);
    for (const entry of readdirSync(real, {withFileTypes: true})) {
      if (SKIPPED.has(entry.name)) continue;
      const realPath = path.join(real, entry.name), virtualPath = `${virtual}/${entry.name}`;
      if (entry.isDirectory()) walk(realPath, virtualPath);
      else if (entry.isFile()) {
        const stat = statSync(realPath);
        fs.addFile(virtualPath, null, {size: stat.size, mtime: BigInt(Math.round(stat.mtimeMs)) * 1000000n});
        files.push([virtualPath, stat.size]);
      }
    }
  };
  walk(directory, mountPoint);
  // As the page does: a fetched module with thousands of files is listed by name only.
  const tree = p => /^(.*\/\.copper-cache\/pkg\/[^/]+)\//.exec(p)?.[1] || '';
  const counts = new Map();
  for (const [p] of files) counts.set(tree(p), (counts.get(tree(p)) || 0) + 1);
  for (const file of files) {
    if (tree(file[0]) && counts.get(tree(file[0])) > 2000) {
      file[1] = null;
      const entry = fs.entries.get(file[0]);
      entry.size = 1;
      entry.mtime = 946684800000000000n;
    }
  }
  const load = async paths => paths.filter(p => p.startsWith(mountPoint + '/')).map(p => [p, new Uint8Array(readFileSync(path.join(directory, p.slice(mountPoint.length + 1))))]);
  return {load, files};
}

let failed = 0;
const check = (ok, what) => {
  if (!ok) failed += 1;
  console.log(`${ok ? 'ok  ' : 'FAIL'} ${what}`);
};
const ok = (response, what) => {
  if (response.status !== 200) throw new Error(`${what}: ${response.status} ${response.body?.error}`);
  return response.body;
};

async function builtIn() {
  const directory = mkdtempSync(path.join(tmpdir(), 'copper-editor-wasi-'));
  const board = 'board B {\n    use library "tiny";\n    component R1: RESISTOR { footprint = "0402"; }\n    component R2: RESISTOR { footprint = "0402"; }\n    net N { R1.1; R2.1; }\n    mechanical {\n        outline rectangle { width = 40mm; height = 30mm; }\n    }\n}\n';
  writeFileSync(path.join(directory, 'copper.mod'), 'module example.com/editor-wasi\n');
  writeFileSync(path.join(directory, 'board.copper'), board);
  try {
    const fs = new MemoryFs(), {load} = mount(fs, directory, '/project');
    const editor = await EditorModule.start(wasm, {fs, load});
    const scene = ok(await editor.call({call: 'open', board: '/project/board.copper', allow_proxy: true}), 'open');
    check(scene.components.length === 2, 'the board opens with its two parts');
    check(scene.capabilities.auto_place === false, 'background placement is reported as unavailable');
    const operate = async request => editor.call({call: 'operation', request});
    let revision = scene.revision;
    const moved = ok(await operate({action: 'move', revision, reference: 'R1', x_nm: 10000000, y_nm: 10000000, rotation: '0', side: 'front'}), 'move');
    revision = ok(await operate({action: 'apply', revision: moved.preview.revision}), 'apply').scene.revision;
    const probe = ok(await operate({action: 'probe', revision, reference: 'R2', x_nm: 10000000, y_nm: 10000000, rotation: '0', side: 'front'}), 'probe');
    check(probe.hard_legal === false && probe.conflicts.join() === 'R1', 'a pose on top of another part is reported as a conflict');
    const locked = ok(await operate({action: 'save_lock', revision, reference: 'R1', x_nm: 10000000, y_nm: 10000000, rotation: 0, side: 'front', locks: ['position', 'rotation', 'side']}), 'save_lock');
    const saved = new TextDecoder().decode(fs.read('/project/board.copper'));
    check(saved.includes('constraint fixed_placement(R1) { x = 10mm; y = 10mm; rotation = 0; side = front; }'), 'a lock is written to the source in the file system');
    check(fs.changed.has('/project/board.copper'), 'the saved file is reported as changed');
    check([...fs.entries.keys()].filter(p => p.includes('.editor-lock') || p.includes('.copper-edit-')).length === 0, 'the save leaves no lock or temporary file');
    const refused = await operate({action: 'start_auto_place', revision: locked.scene.revision});
    check(refused.status === 501, 'background placement is refused with 501');
    ok(await operate({action: 'undo_source', revision: locked.scene.revision}), 'undo_source');
    check(new TextDecoder().decode(fs.read('/project/board.copper')) === board, 'source undo restores the file');
    const bodies = ok(await editor.call({call: 'bodies'}), 'bodies');
    check(Object.values(bodies.bodies)[0].wrl.startsWith('#VRML V2.0'), 'bodies are generated');
  } finally {
    rmSync(directory, {recursive: true, force: true});
  }
}

async function project(directory, profile, nativeScene) {
  const fs = new MemoryFs(), started = performance.now(), {load, files} = mount(fs, directory, '/project');
  const listing = performance.now() - started;
  const editor = await EditorModule.start(wasm, {fs, load});
  const opening = performance.now();
  const scene = ok(await openProject(editor, files, {board: '/project/board.copper', fab_profile: profile}), 'open');
  const opened = performance.now() - opening;
  const bytes = [...fs.entries.values()].reduce((sum, e) => sum + (e.kind === 'file' && e.data ? e.data.length : 0), 0);
  console.log(`${scene.board}: ${scene.components.length} parts; ${files.length} files listed in ${listing.toFixed(0)} ms; open ${opened.toFixed(0)} ms in ${editor.rounds + 1} rounds, ${editor.loaded} files (${(bytes / 1e6).toFixed(2)} MB) loaded`);
  const again = performance.now();
  ok(await editor.call({call: 'scene'}), 'scene');
  console.log(`scene again ${(performance.now() - again).toFixed(1)} ms`);
  if (nativeScene) {
    const native = JSON.parse(readFileSync(nativeScene, 'utf8'));
    // Key order aside, the scenes may differ only where a path shows: the source owner of a
    // feature, a digest in a footprint name that covers its model path, and the one capability
    // this build lacks.
    const canon = v => (Array.isArray(v) ? v.map(canon) : v && typeof v === 'object' ? Object.fromEntries(Object.keys(v).sort().map(k => [k, canon(v[k])])) : v);
    const text = v => JSON.stringify(canon(v)).replace(/__3d_[0-9a-f]{12}/g, '__3d_');
    const expected = new Set(['capabilities', 'source_features']);
    const differing = [...new Set([...Object.keys(native), ...Object.keys(scene)])].filter(key => !expected.has(key) && text(native[key]) !== text(scene[key]));
    check(differing.length === 0, `the scene equals the native scene${differing.length ? ' except ' + differing.join(', ') : ''}`);
    check(scene.capabilities.auto_place === false && native.capabilities.auto_place === true, 'only background placement is missing from the capabilities');
  }
}

const [directory, profile = 'generic', nativeScene] = process.argv.slice(2);
if (directory) await project(directory, profile, nativeScene);
else await builtIn();
process.exit(failed ? 1 : 0);
