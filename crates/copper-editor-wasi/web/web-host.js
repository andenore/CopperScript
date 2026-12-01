// The browser-hosted editor: the page's side of the worker that runs the session.
//
// It opens a project (a folder through the File System Access API, or the bundled
// demo), answers the worker's requests for file bytes, turns the editor's API
// paths into worker calls, and writes the files a call saved back to the folder.
// `editor.js` reaches it as `window.copperHost.request(path, body)`.

const PROJECT = '/project';
const SKIPPED = new Set(['.git', 'build', 'target', 'node_modules']);
// A tree with more files than this is listed by name only: asking the browser for
// the size and time of 12,000 footprints would take longer than opening the board.
const LARGE_TREE = 2000;

const worker = new Worker(new URL('./editor-worker.js', import.meta.url), {type: 'module'});
const pending = new Map();
let nextId = 0, handles = new Map(), memory = new Map(), boardPath = '', opened = null, ready;
const whenReady = new Promise(resolve => (ready = resolve));

function send(message, transfer = []) {
  return new Promise((resolve, reject) => {
    const id = ++nextId;
    pending.set(id, {resolve, reject});
    worker.postMessage({...message, id}, transfer);
  });
}

worker.onmessage = async event => {
  const message = event.data;
  if (message.type === 'load') {
    try {
      const files = [];
      for (const path of message.paths) {
        const data = memory.get(path) ?? (handles.has(path) ? new Uint8Array(await (await handles.get(path).getFile()).arrayBuffer()) : null);
        if (data) files.push([path, data]);
      }
      worker.postMessage({type: 'loaded', id: message.id, files});
    } catch (error) {
      worker.postMessage({type: 'loaded', id: message.id, error: String(error?.message || error)});
    }
    return;
  }
  const waiting = pending.get(message.id);
  pending.delete(message.id);
  if (message.error) waiting?.reject(new Error(message.error));
  else waiting?.resolve(message);
};

const banner = text => {
  const element = document.getElementById('web-start-status');
  if (element) element.textContent = text;
};

/** Every file below `directory`, as `[path, handle]`, without reading any. */
async function walk(directory, prefix, out) {
  for await (const [name, handle] of directory.entries()) {
    if (SKIPPED.has(name)) continue;
    const path = `${prefix}/${name}`;
    if (handle.kind === 'directory') await walk(handle, path, out);
    else out.push([path, handle]);
  }
  return out;
}

/** The board's build settings the native command reads from its `build` block. */
function boardOptions(text) {
  const profile = /\bfab_profile\s*=\s*"([^"]+)"/.exec(text)?.[1];
  const layers = /\bbuild\s*\{[^}]*?\blayers\s*=\s*(\d+)/s.exec(text)?.[1];
  return {...(profile ? {fab_profile: profile} : {}), ...(layers ? {layers: Number(layers)} : {})};
}

async function start(listing, options) {
  banner('Opening the board…');
  const started = performance.now();
  const result = await send({type: 'start', wasm: new URL('./copper_editor_wasi.wasm', import.meta.url).href, files: listing, open: {board: boardPath, ...options}});
  if (result.response.status !== 200) throw new Error(result.response.body?.error || 'the board did not open');
  opened = result.response.body;
  document.getElementById('web-start')?.remove();
  console.info(`Board opened in ${Math.round(performance.now() - started)} ms: ${result.loaded} of ${listing.length} files loaded in ${result.rounds + 1} rounds.`);
  ready();
}

async function openFolder() {
  await openDirectory(await window.showDirectoryPicker({mode: 'readwrite'}));
}

/** Open the project in `directory`, a `FileSystemDirectoryHandle` the page may write to; `extra` adds open options. */
async function openDirectory(directory, extra = {}) {
  banner('Listing the project…');
  const found = await walk(directory, PROJECT, []);
  handles = new Map(found);
  // Count files per fetched module to tell the large trees from the small.
  const tree = path => /^(.*\/\.copper-cache\/pkg\/[^/]+)\//.exec(path)?.[1] || '';
  const counts = new Map();
  for (const [path] of found) counts.set(tree(path), (counts.get(tree(path)) || 0) + 1);
  const listing = [];
  for (const [path, handle] of found) {
    if (tree(path) && counts.get(tree(path)) > LARGE_TREE) listing.push([path, null, null]);
    else {
      const file = await handle.getFile();
      listing.push([path, file.size, file.lastModified]);
    }
  }
  const boards = found.map(([path]) => path).filter(path => /^\/project\/[^/]+\.copper$/.test(path));
  boardPath = boards.includes(`${PROJECT}/board.copper`) ? `${PROJECT}/board.copper` : boards[0];
  if (!boardPath) throw new Error('this folder has no .copper file at its top level');
  const text = await (await handles.get(boardPath).getFile()).text();
  await start(listing, {...boardOptions(text), ...extra});
}

async function openDemo() {
  banner('Fetching the demo board…');
  const demo = await (await fetch(new URL('./demo-project.json', import.meta.url))).json();
  const encoder = new TextEncoder();
  memory = new Map(Object.entries(demo.files).map(([path, text]) => [path, encoder.encode(text)]));
  boardPath = demo.board;
  await start([...memory].map(([path, data]) => [path, data.length, Date.now() - 60000]), demo.options || {});
}

/** Write the files a call saved back to the folder; a demo keeps them in memory. */
async function persist(changes) {
  for (const [path, data] of changes || []) {
    if (!data) continue;
    if (memory.has(path)) memory.set(path, data);
    const handle = handles.get(path);
    if (!handle) continue;
    const writable = await handle.createWritable();
    await writable.write(data);
    await writable.close();
    synced.set(path, (await handle.getFile()).lastModified);
  }
}

// The source on disk may change under the editor (another editor, git). Before a
// call, a changed board file is handed to the session, which then reports it as
// changed externally exactly as the native editor does.
const synced = new Map();
async function syncFromDisk() {
  const handle = handles.get(boardPath);
  if (!handle) return;
  const file = await handle.getFile();
  if (!synced.has(boardPath)) synced.set(boardPath, file.lastModified);
  if (synced.get(boardPath) === file.lastModified) return;
  synced.set(boardPath, file.lastModified);
  const data = new Uint8Array(await file.arrayBuffer());
  await send({type: 'sync', path: boardPath, data}, [data.buffer]);
}

const CALLS = {'/api/scene': () => ({call: 'scene'}), '/api/bodies': () => ({call: 'bodies'}), '/api/operation': body => ({call: 'operation', request: body})};

window.copperHost = {
  /** The editor's `api(path, body)`: the response body, or an error carrying its status. */
  async request(path, body) {
    await whenReady;
    const call = CALLS[path];
    if (!call) {
      const error = new Error('This action needs the desktop editor (copper edit-mechanical).');
      error.status = 501;
      throw error;
    }
    await syncFromDisk();
    const result = await send({type: 'call', request: call(body)});
    await persist(result.changes);
    if (result.response.status !== 200) {
      const error = new Error(result.response.body?.error || 'Editor request failed');
      error.status = result.response.status;
      throw error;
    }
    return result.response.body;
  },
  /** The current bytes of the board source, for a download when there is no folder to save to. */
  source: () => memory.get(boardPath) || null,
  openDirectory,
  get savesToDisk() {
    return handles.size > 0;
  },
};
window.dispatchEvent(new Event('copper-host'));

// Without a folder a save stays in the page: offer the source as a download.
const download = document.createElement('button');
download.id = 'web-download-source';
download.textContent = 'Download board source';
download.onclick = async () => {
  await whenReady;
  const handle = handles.get(boardPath);
  const data = handle ? new Uint8Array(await (await handle.getFile()).arrayBuffer()) : memory.get(boardPath);
  const link = document.createElement('a');
  link.href = URL.createObjectURL(new Blob([data], {type: 'text/plain'}));
  link.download = boardPath.split('/').pop();
  link.click();
  URL.revokeObjectURL(link.href);
};
document.querySelector('#file-menu .menu-content')?.append(download);

const run = action => async () => {
  for (const button of document.querySelectorAll('#web-start button')) button.disabled = true;
  try {
    await action();
  } catch (error) {
    banner(error?.name === 'AbortError' ? 'No folder was chosen.' : `Could not open: ${error.message}`);
    for (const button of document.querySelectorAll('#web-start button')) button.disabled = false;
    document.getElementById('web-open-folder').disabled = !window.showDirectoryPicker;
  }
};
document.getElementById('web-open-folder').onclick = run(openFolder);
document.getElementById('web-open-demo').onclick = run(openDemo);
if (!window.showDirectoryPicker) {
  document.getElementById('web-open-folder').disabled = true;
  banner('This browser cannot open a folder for editing (it needs the File System Access API, as in Chrome or Edge). The demo board works everywhere.');
}
if (new URLSearchParams(location.search).has('demo')) run(openDemo)();
