// The editor session in a worker: the WASI module over an in-memory file system.
// The page lists the project's files, answers requests for their bytes, and gets
// back each response together with the project files the call changed.
import {MemoryFs} from './wasi.js';
import {EditorModule} from './editor-module.js';
import {openProject} from './project-loader.js';

let editor = null, files = [], nextLoad = 0;
const loads = new Map();
// Save scaffolding the session creates beside the source and removes again.
const SCAFFOLD = /\.editor-lock($|\.)|\/\.copper-edit-[^/]*$/;

/** Ask the page for the bytes of listed files. */
function load(paths) {
  return new Promise((resolve, reject) => {
    const id = ++nextLoad;
    loads.set(id, {resolve, reject});
    self.postMessage({type: 'load', id, paths});
  });
}

/** The project files the last call wrote, with their bytes, or null for a removed file. */
function takeChanges() {
  const changes = [];
  for (const path of editor.fs.changed) {
    if (path.startsWith('/copper-ipc/') || SCAFFOLD.test(path)) continue;
    const data = editor.fs.read(path);
    changes.push([path, data ? data.slice() : null]);
  }
  editor.fs.changed.clear();
  return changes;
}

self.onmessage = async event => {
  const message = event.data;
  if (message.type === 'loaded') {
    const pending = loads.get(message.id);
    loads.delete(message.id);
    if (message.error) pending?.reject(new Error(message.error));
    else pending?.resolve(message.files);
    return;
  }
  try {
    if (message.type === 'start') {
      const fs = new MemoryFs();
      files = message.files;
      for (const [path, size, mtime] of files) fs.addFile(path, null, {size: size ?? 1, mtime: BigInt(mtime ?? 946684800000) * 1000000n});
      const response = await fetch(message.wasm);
      if (!response.ok) throw new Error(`the editor module could not be fetched (${response.status})`);
      // Streaming compilation needs the application/wasm type; fall back for hosts that do not send it.
      const compiled = await WebAssembly.compileStreaming(response.clone()).catch(async () => WebAssembly.compile(await response.arrayBuffer()));
      editor = await EditorModule.start(compiled, {fs, load});
      const opened = await openProject(editor, files.map(([path, size]) => [path, size]), message.open);
      editor.fs.changed.clear();
      self.postMessage({type: 'result', id: message.id, response: opened, loaded: editor.loaded, rounds: editor.rounds});
    } else if (message.type === 'sync') {
      // The page found a file changed on disk: the session sees the new bytes.
      editor.fs.addFile(message.path, message.data, {mtime: BigInt(Date.now()) * 1000000n});
      editor.fs.changed.delete(message.path);
      self.postMessage({type: 'result', id: message.id, response: {status: 200, body: {}}});
    } else if (message.type === 'call') {
      const response = await editor.call(message.request);
      const changes = takeChanges();
      self.postMessage({type: 'result', id: message.id, response, changes}, changes.filter(([, data]) => data).map(([, data]) => data.buffer));
    }
  } catch (error) {
    self.postMessage({type: 'result', id: message.id, error: String(error?.message || error)});
  }
};
