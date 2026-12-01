// The editor session module (`copper_editor_wasi.wasm`) over a `MemoryFs`.
//
// `call(request)` writes the request file, runs the module's one entry point and
// reads the response file. When the module tried to read listed files whose bytes
// are not loaded, `load(paths)` is asked for them and the call is repeated: the
// project's files arrive as the session needs them.
import {MemoryFs, wasiImports} from './wasi.js';

export const REQUEST = '/copper-ipc/request.json';
export const RESPONSE = '/copper-ipc/response.json';
// A board that reads thousands of files a few at a time would be a loader bug.
const MAX_ROUNDS = 64;

export class EditorModule {
  /**
   * `wasm` is the module's bytes or a compiled `WebAssembly.Module`. `load(paths)`
   * resolves to `[[path, Uint8Array], ...]` for the listed files it could read.
   */
  static async start(wasm, {fs = new MemoryFs(), load = async () => [], print} = {}) {
    const editor = new EditorModule();
    editor.fs = fs;
    editor.load = load;
    editor.output = [];
    editor.rounds = 0;
    editor.loaded = 0;
    const module = wasm instanceof WebAssembly.Module ? wasm : await WebAssembly.compile(wasm);
    const imports = wasiImports(fs, {memory: () => editor.instance.exports.memory, print: print || (text => editor.output.push(text))});
    editor.instance = await WebAssembly.instantiate(module, imports);
    editor.instance.exports._initialize?.();
    fs.addDir('/copper-ipc');
    return editor;
  }

  /** One request: `{status, body}` as the native editor's HTTP service answers. */
  async call(request) {
    const encoded = new TextEncoder().encode(JSON.stringify(request));
    for (let round = 0; round < MAX_ROUNDS; round++) {
      this.fs.wanted.clear();
      this.fs.addFile(REQUEST, encoded);
      this.fs.addFile(RESPONSE, new Uint8Array(0));
      const failed = this.instance.exports.copper_call();
      const response = this.fs.read(RESPONSE);
      if (!this.fs.wanted.size) {
        if (failed || !response?.length) throw new Error(`the editor module wrote no response${this.output.length ? ': ' + this.output.join('') : ''}`);
        return JSON.parse(new TextDecoder().decode(response));
      }
      // Files the module needed but did not have: load them and ask again.
      const wanted = [...this.fs.wanted];
      const files = await this.load(wanted);
      for (const [path, data] of files) this.fs.addFile(path, data);
      this.rounds += 1;
      this.loaded += files.length;
      const missing = wanted.filter(path => !this.fs.read(path));
      if (missing.length) throw new Error(`could not load ${missing.slice(0, 4).join(', ')}${missing.length > 4 ? ` and ${missing.length - 4} more` : ''}`);
    }
    throw new Error('the editor kept asking for more files; giving up');
  }
}
