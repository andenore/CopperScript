// A minimal WASI (preview 1) host over an in-memory file system: the 23 calls the
// editor module imports, nothing more. It runs in a browser worker and in Node.
//
// The file system is a catalogue of paths. A file may be listed without its bytes
// (`addFile(path, null, {size, mtime})`): it shows in directory listings and stats
// like any file, and when the module opens it the path is recorded in `wanted` and
// the open fails. The host then loads those files and repeats the call. That is how
// a project with a 121 MB footprint library runs with only the files it reads.

const ERRNO = {SUCCESS: 0, BADF: 8, EXIST: 20, INVAL: 28, IO: 29, ISDIR: 31, NOENT: 44, NOSYS: 52, NOTDIR: 54, NOTEMPTY: 55};
const FILETYPE = {CHARACTER_DEVICE: 2, DIRECTORY: 3, REGULAR_FILE: 4};
const OFLAGS = {CREAT: 1, DIRECTORY: 2, EXCL: 4, TRUNC: 8};
const FDFLAGS_APPEND = 1;

const now = () => BigInt(Math.round(Date.now())) * 1000000n;

/** `a/./b/../c` relative to `base` as `/a/c`, or null when it climbs above the root. */
export function resolvePath(base, relative) {
  const parts = base.split('/').filter(Boolean);
  for (const part of relative.split('/')) {
    if (!part || part === '.') continue;
    if (part === '..') {
      if (!parts.length) return null;
      parts.pop();
    } else parts.push(part);
  }
  return '/' + parts.join('/');
}

export class MemoryFs {
  constructor() {
    this.entries = new Map([['/', {kind: 'dir', mtime: now()}]]);
    this.children = new Map([['/', new Set()]]);
    /** Listed files the module tried to read before their bytes were loaded. */
    this.wanted = new Set();
    /** Files the module wrote, created, renamed onto or removed. */
    this.changed = new Set();
  }

  _link(path, entry) {
    const cut = path.lastIndexOf('/'), parent = cut <= 0 ? '/' : path.slice(0, cut);
    if (parent !== path) {
      if (!this.entries.has(parent)) this.addDir(parent);
      this.children.get(parent).add(path.slice(cut + 1));
    }
    this.entries.set(path, entry);
  }

  _unlink(path) {
    const cut = path.lastIndexOf('/'), parent = cut <= 0 ? '/' : path.slice(0, cut);
    this.children.get(parent)?.delete(path.slice(cut + 1));
    this.entries.delete(path);
    this.children.delete(path);
  }

  addDir(path) {
    if (this.entries.has(path)) return;
    this._link(path, {kind: 'dir', mtime: now()});
    this.children.set(path, new Set());
  }

  /** A file with its bytes, or listed without them (`data` null, `size` given). */
  addFile(path, data, {size, mtime} = {}) {
    const known = this.entries.get(path);
    if (known?.kind === 'file') {
      // Loading the bytes of a listed file keeps its listed time.
      known.data = data;
      if (data) known.size = data.length;
      if (mtime !== undefined) known.mtime = mtime;
      return;
    }
    this._link(path, {kind: 'file', data, size: data ? data.length : size || 0, mtime: mtime ?? now()});
  }

  read(path) {
    const entry = this.entries.get(path);
    return entry?.kind === 'file' ? entry.data ?? undefined : undefined;
  }

  has(path) {
    return this.entries.has(path);
  }
}

/**
 * The `wasi_snapshot_preview1` imports for `fs`. `memory()` returns the module's
 * memory (it is only known after instantiation); `print(text)` gets what the
 * module writes to stdout or stderr.
 */
export function wasiImports(fs, {memory, print = () => {}}) {
  // 0-2 are the standard streams, 3 is the one preopened directory, the root.
  const fds = new Map([[3, {path: '/', kind: 'dir'}]]);
  let nextFd = 4;
  const view = () => new DataView(memory().buffer);
  const bytes = (ptr, len) => new Uint8Array(memory().buffer, ptr, len);
  const text = (ptr, len) => new TextDecoder().decode(bytes(ptr, len));
  const encoder = new TextEncoder();

  const lookup = (dirfd, ptr, len) => {
    const dir = fds.get(dirfd);
    if (!dir || dir.kind !== 'dir') return {errno: ERRNO.BADF};
    const path = resolvePath(dir.path, text(ptr, len));
    return path === null ? {errno: ERRNO.NOENT} : {path, entry: fs.entries.get(path)};
  };
  const writeFilestat = (ptr, entry) => {
    const out = view();
    for (let offset = 0; offset < 64; offset += 8) out.setBigUint64(ptr + offset, 0n, true);
    out.setUint8(ptr + 16, entry.kind === 'dir' ? FILETYPE.DIRECTORY : FILETYPE.REGULAR_FILE);
    out.setBigUint64(ptr + 24, 1n, true);
    out.setBigUint64(ptr + 32, BigInt(entry.kind === 'dir' ? 0 : entry.size), true);
    for (const offset of [40, 48, 56]) out.setBigUint64(ptr + offset, entry.mtime, true);
  };
  // A listed file whose bytes are not loaded cannot be read yet: note it and fail.
  const contents = (path, entry) => {
    if (entry.data) return entry.data;
    if (entry.size === 0) return (entry.data = new Uint8Array(0));
    fs.wanted.add(path);
    return null;
  };
  const iovecs = (ptr, count) => {
    const out = view(), list = [];
    for (let i = 0; i < count; i++) list.push([out.getUint32(ptr + i * 8, true), out.getUint32(ptr + i * 8 + 4, true)]);
    return list;
  };

  const calls = {
    environ_sizes_get(countPtr, sizePtr) {
      view().setUint32(countPtr, 0, true);
      view().setUint32(sizePtr, 0, true);
      return ERRNO.SUCCESS;
    },
    environ_get: () => ERRNO.SUCCESS,
    clock_time_get(_id, _precision, timePtr) {
      view().setBigUint64(timePtr, now(), true);
      return ERRNO.SUCCESS;
    },
    random_get(ptr, len) {
      const target = bytes(ptr, len);
      for (let offset = 0; offset < len; offset += 65536) {
        // getRandomValues needs its own buffer when the memory is shared, and at most 64 KiB.
        const chunk = new Uint8Array(Math.min(65536, len - offset));
        globalThis.crypto.getRandomValues(chunk);
        target.set(chunk, offset);
      }
      return ERRNO.SUCCESS;
    },
    sched_yield: () => ERRNO.SUCCESS,
    proc_exit(code) {
      throw new Error(`the editor module exited with status ${code}`);
    },

    fd_prestat_get(fd, ptr) {
      if (fd !== 3) return ERRNO.BADF;
      view().setUint8(ptr, 0);
      view().setUint32(ptr + 4, 1, true);
      return ERRNO.SUCCESS;
    },
    fd_prestat_dir_name(fd, ptr, len) {
      if (fd !== 3) return ERRNO.BADF;
      bytes(ptr, len).set(encoder.encode('/').subarray(0, len));
      return ERRNO.SUCCESS;
    },
    fd_fdstat_get(fd, ptr) {
      const open = fds.get(fd);
      if (!open && fd > 2) return ERRNO.BADF;
      const out = view();
      for (let offset = 0; offset < 24; offset += 8) out.setBigUint64(ptr + offset, 0n, true);
      out.setUint8(ptr, !open ? FILETYPE.CHARACTER_DEVICE : open.kind === 'dir' ? FILETYPE.DIRECTORY : FILETYPE.REGULAR_FILE);
      out.setUint16(ptr + 2, open?.append ? FDFLAGS_APPEND : 0, true);
      out.setBigUint64(ptr + 8, 0xffffffffffffffffn, true);
      out.setBigUint64(ptr + 16, 0xffffffffffffffffn, true);
      return ERRNO.SUCCESS;
    },
    fd_filestat_get(fd, ptr) {
      const open = fds.get(fd), entry = open && fs.entries.get(open.path);
      if (!entry) return ERRNO.BADF;
      writeFilestat(ptr, entry);
      return ERRNO.SUCCESS;
    },
    fd_close(fd) {
      return fds.delete(fd) || fd <= 2 ? ERRNO.SUCCESS : ERRNO.BADF;
    },
    fd_sync: fd => (fds.has(fd) ? ERRNO.SUCCESS : ERRNO.BADF),
    fd_read(fd, iovsPtr, iovsLen, nreadPtr) {
      const open = fds.get(fd);
      if (fd === 0) {
        view().setUint32(nreadPtr, 0, true);
        return ERRNO.SUCCESS;
      }
      if (!open) return ERRNO.BADF;
      if (open.kind === 'dir') return ERRNO.ISDIR;
      const entry = fs.entries.get(open.path);
      if (!entry) return ERRNO.BADF;
      const data = contents(open.path, entry);
      if (!data) return ERRNO.IO;
      let read = 0;
      for (const [ptr, len] of iovecs(iovsPtr, iovsLen)) {
        const chunk = data.subarray(open.position, open.position + len);
        bytes(ptr, chunk.length).set(chunk);
        open.position += chunk.length;
        read += chunk.length;
        if (chunk.length < len) break;
      }
      view().setUint32(nreadPtr, read, true);
      return ERRNO.SUCCESS;
    },
    fd_write(fd, iovsPtr, iovsLen, nwrittenPtr) {
      const open = fds.get(fd);
      if (fd !== 1 && fd !== 2 && !open) return ERRNO.BADF;
      if (open?.kind === 'dir') return ERRNO.ISDIR;
      const entry = open && fs.entries.get(open.path);
      if (open && !entry) return ERRNO.BADF;
      let written = 0;
      for (const [ptr, len] of iovecs(iovsPtr, iovsLen)) {
        if (!open) print(text(ptr, len));
        else {
          const data = entry.data || new Uint8Array(0), at = open.append ? data.length : open.position;
          const grown = new Uint8Array(Math.max(data.length, at + len));
          grown.set(data);
          grown.set(bytes(ptr, len), at);
          entry.data = grown;
          entry.size = grown.length;
          entry.mtime = now();
          open.position = at + len;
          fs.changed.add(open.path);
        }
        written += len;
      }
      view().setUint32(nwrittenPtr, written, true);
      return ERRNO.SUCCESS;
    },
    fd_readdir(fd, bufPtr, bufLen, cookie, usedPtr) {
      const open = fds.get(fd);
      if (!open || open.kind !== 'dir') return ERRNO.BADF;
      const names = [...(fs.children.get(open.path) || [])].sort();
      const out = view();
      let used = 0;
      for (let index = Number(cookie); index < names.length; index++) {
        const name = encoder.encode(names[index]), entry = fs.entries.get(resolvePath(open.path, names[index]));
        const record = new Uint8Array(24 + name.length), fields = new DataView(record.buffer);
        fields.setBigUint64(0, BigInt(index + 1), true);
        fields.setBigUint64(8, BigInt(index + 1), true);
        fields.setUint32(16, name.length, true);
        fields.setUint8(20, entry?.kind === 'dir' ? FILETYPE.DIRECTORY : FILETYPE.REGULAR_FILE);
        record.set(name, 24);
        // A record that does not fit is cut short; a full buffer tells the caller to ask again.
        const fit = Math.min(record.length, bufLen - used);
        bytes(bufPtr + used, fit).set(record.subarray(0, fit));
        used += fit;
        if (fit < record.length) break;
      }
      out.setUint32(usedPtr, used, true);
      return ERRNO.SUCCESS;
    },

    path_open(dirfd, _dirflags, pathPtr, pathLen, oflags, _rightsBase, _rightsInheriting, fdflags, fdPtr) {
      const found = lookup(dirfd, pathPtr, pathLen);
      if (found.errno) return found.errno;
      let {path, entry} = found;
      if (entry && oflags & OFLAGS.CREAT && oflags & OFLAGS.EXCL) return ERRNO.EXIST;
      if (!entry) {
        if (!(oflags & OFLAGS.CREAT)) return ERRNO.NOENT;
        const parent = fs.entries.get(resolvePath(path, '..'));
        if (!parent) return ERRNO.NOENT;
        if (parent.kind !== 'dir') return ERRNO.NOTDIR;
        fs.addFile(path, new Uint8Array(0));
        fs.changed.add(path);
        entry = fs.entries.get(path);
      }
      if (oflags & OFLAGS.DIRECTORY && entry.kind !== 'dir') return ERRNO.NOTDIR;
      if (entry.kind === 'file' && oflags & OFLAGS.TRUNC) {
        entry.data = new Uint8Array(0);
        entry.size = 0;
        entry.mtime = now();
        fs.changed.add(path);
      }
      const fd = nextFd++;
      fds.set(fd, {path, kind: entry.kind, position: 0, append: !!(fdflags & FDFLAGS_APPEND)});
      view().setUint32(fdPtr, fd, true);
      return ERRNO.SUCCESS;
    },
    path_filestat_get(dirfd, _flags, pathPtr, pathLen, ptr) {
      const found = lookup(dirfd, pathPtr, pathLen);
      if (found.errno) return found.errno;
      if (!found.entry) return ERRNO.NOENT;
      writeFilestat(ptr, found.entry);
      return ERRNO.SUCCESS;
    },
    path_create_directory(dirfd, pathPtr, pathLen) {
      const found = lookup(dirfd, pathPtr, pathLen);
      if (found.errno) return found.errno;
      if (found.entry) return ERRNO.EXIST;
      if (!fs.entries.has(resolvePath(found.path, '..'))) return ERRNO.NOENT;
      fs.addDir(found.path);
      return ERRNO.SUCCESS;
    },
    path_remove_directory(dirfd, pathPtr, pathLen) {
      const found = lookup(dirfd, pathPtr, pathLen);
      if (found.errno) return found.errno;
      if (!found.entry) return ERRNO.NOENT;
      if (found.entry.kind !== 'dir') return ERRNO.NOTDIR;
      if (fs.children.get(found.path)?.size) return ERRNO.NOTEMPTY;
      fs._unlink(found.path);
      return ERRNO.SUCCESS;
    },
    path_unlink_file(dirfd, pathPtr, pathLen) {
      const found = lookup(dirfd, pathPtr, pathLen);
      if (found.errno) return found.errno;
      if (!found.entry) return ERRNO.NOENT;
      if (found.entry.kind === 'dir') return ERRNO.ISDIR;
      fs._unlink(found.path);
      fs.changed.add(found.path);
      return ERRNO.SUCCESS;
    },
    path_rename(oldFd, oldPtr, oldLen, newFd, newPtr, newLen) {
      const from = lookup(oldFd, oldPtr, oldLen), to = lookup(newFd, newPtr, newLen);
      if (from.errno || to.errno) return from.errno || to.errno;
      if (!from.entry) return ERRNO.NOENT;
      if (from.entry.kind === 'dir') return ERRNO.NOSYS; // The editor renames files only.
      if (to.entry?.kind === 'dir') return ERRNO.ISDIR;
      if (!fs.entries.has(resolvePath(to.path, '..'))) return ERRNO.NOENT;
      fs._unlink(from.path);
      if (to.entry) fs._unlink(to.path);
      fs._link(to.path, from.entry);
      fs.changed.add(from.path);
      fs.changed.add(to.path);
      return ERRNO.SUCCESS;
    },
    path_link(oldFd, _oldFlags, oldPtr, oldLen, newFd, newPtr, newLen) {
      const from = lookup(oldFd, oldPtr, oldLen), to = lookup(newFd, newPtr, newLen);
      if (from.errno || to.errno) return from.errno || to.errno;
      if (!from.entry) return ERRNO.NOENT;
      if (from.entry.kind === 'dir') return ERRNO.ISDIR;
      if (to.entry) return ERRNO.EXIST;
      // A hard link: both names are the same file.
      fs._link(to.path, from.entry);
      fs.changed.add(to.path);
      return ERRNO.SUCCESS;
    },
    // There are no symbolic links in this file system.
    path_readlink: () => ERRNO.INVAL,
  };
  return {wasi_snapshot_preview1: calls};
}
