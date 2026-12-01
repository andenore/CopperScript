// Which of a project's listed files to load before the editor opens it.
//
// The session finds a missing file one at a time, and every find repeats the
// open. So small trees are loaded whole up front: the project itself and each
// fetched module that is small. A large module (KiCad's footprint library is
// 121 MB in 12,000 files) stays listed only; the files the board reads from it
// are found together by the module's `plan` call and by the open that follows.

/** What the compiler, the footprint loader and the editor read. */
const READ = /(\.copper|\.kicad_mod|\.json|\.csv|\.dxf|\.svg)$|(^|\/)(copper\.mod|copper\.lock|\.copper)$/i;
const MODULE = /^(.*\/\.copper-cache\/pkg\/[^/]+)\//;
export const LIMITS = {file: 8e6, module: 16e6};

/**
 * `files` is `[[path, size], ...]` as listed. Returns the paths to load first:
 * every readable project file up to `LIMITS.file`, and every readable file of
 * each cached module whose readable files total at most `LIMITS.module`.
 */
export function eagerPaths(files, limits = LIMITS) {
  // A file listed without its size belongs to a tree too large to size up front: it stays lazy.
  const sized = new Map();
  for (const [path, size] of files) {
    const module = MODULE.exec(path)?.[1];
    if (module && size == null) sized.set(module, false);
  }
  const readable = files.filter(([path, size]) => READ.test(path) && size != null && size <= limits.file && sized.get(MODULE.exec(path)?.[1]) !== false);
  const moduleSize = new Map();
  for (const [path, size] of readable) {
    const module = MODULE.exec(path)?.[1];
    if (module) moduleSize.set(module, (moduleSize.get(module) || 0) + size);
  }
  return readable
    .filter(([path]) => {
      const module = MODULE.exec(path)?.[1];
      return !module || moduleSize.get(module) <= limits.module;
    })
    .map(([path]) => path);
}

/**
 * Open `board` in `editor` (an `EditorModule`): load the eager set, let `plan`
 * find the footprints, then open. Returns the open call's response.
 */
export async function openProject(editor, files, request) {
  const eager = eagerPaths(files);
  for (let offset = 0; offset < eager.length; offset += 256) {
    for (const [path, data] of await editor.load(eager.slice(offset, offset + 256))) editor.fs.addFile(path, data);
  }
  editor.loaded += eager.length;
  // `plan` may fail (for instance a source error); the open reports that properly.
  await editor.call({call: 'plan', board: request.board});
  return editor.call({call: 'open', ...request});
}
