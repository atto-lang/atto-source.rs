// Whole files as text, for `std.fs`. Every path is beneath the folder in which the program starts. Options name what it
// may read and write there, and without them it may do neither. The rules, the limits and the names of the errors are
// those of the native programs of atto-source.llvm (docs/SOURCE_FILES_V1.md there).
//
// This is for running your own programs. Node cannot ask the kernel to keep a path beneath a folder, so another process
// that swaps folders for links at the same moment could lead a path elsewhere.
import fs from 'node:fs';
import path from 'node:path';
import { randomBytes } from 'node:crypto';

const LONGEST = 1 << 20; // bytes of a file
const OPTIONS = ['allow-read', 'allow-write', 'deny-read', 'deny-write'];
const { O_RDONLY, O_NOFOLLOW, O_NONBLOCK } = fs.constants;
const KINDS = {
  not_found: ['ENOENT', 'ENOTDIR'],
  invalid_path: ['EINVAL', 'ENAMETOOLONG'],
  not_file: ['EISDIR'],
  permission_denied: ['EACCES', 'EPERM', 'ELOOP', 'EXDEV', 'EROFS'],
  resource_limit: ['EFBIG', 'ENOSPC', 'EDQUOT', 'ENOMEM'],
};

class Refused extends Error {}
const refuse = (kind) => { throw new Refused(kind); };
/** The name of an FsErrorKind. */
function kindOf(error) {
  if (error instanceof Refused) return error.message;
  return Object.keys(KINDS).find((kind) => KINDS[kind].includes(error.code)) ?? 'io_error';
}

const plain = (name) => name.length > 0 && Buffer.byteLength(name) < 4096 && !/^[/-]/.test(name)
  // eslint-disable-next-line no-control-regex
  && !/[\0-\x1f\x7f\\:]/.test(name) && name.split('/').every((part) => !['', '.', '..'].includes(part));
const beneath = (scope, name) => scope === '.' || name === scope || name.startsWith(`${scope}/`);
const ascii = (text) => /^[\0-\x7f]*$/.test(text);

/** What options such as `--allow-read=data,settings.txt` allow. Throws for any other option. */
export function grants(options) {
  const given = Object.fromEntries(OPTIONS.map((option) => [option, []]));
  for (const option of options) {
    const [, name, list] = /^--([a-z-]+)(?:=(.*))?$/s.exec(option) ?? [];
    if (!OPTIONS.includes(name) || (name === 'allow-read' && list === undefined)) throw new Error(`unknown option ${option}`);
    for (const scope of (list ?? '.').split(',').map((scope) => scope.replace(/^\.\/(?=.)/, ''))) {
      if (scope !== '.' && !plain(scope)) throw new Error(`${option}: not a path beneath this folder`);
      given[name].push(scope);
    }
  }
  return given;
}

/** `read(name)` and `write(name, bytes)`, which throw an Error whose message is the name of an FsErrorKind. */
export function files(folder, given) {
  const root = fs.realpathSync(folder);
  const device = fs.statSync(root).dev;
  // A file system may not tell apart names that differ here, so a deny also covers those. macOS folds more than ASCII.
  const folds = process.platform === 'darwin';
  const denied = (scopes, name) => scopes.some((scope) => beneath(scope.toLowerCase(), name.toLowerCase())
    || (folds && !(ascii(name) && ascii(scope))));
  function checked(name, action) {
    if (!plain(name)) refuse('invalid_path');
    if (!given[`allow-${action}`].some((scope) => beneath(scope, name))) refuse('permission_denied');
    if (denied(given[`deny-${action}`], name)) refuse('permission_denied');
    return name.split('/');
  }
  /** No part may be a link or on another file system. */
  function inside(parts) {
    let at = root;
    for (const part of parts) {
      at = path.join(at, part);
      const found = fs.lstatSync(at);
      if (found.isSymbolicLink() || found.dev !== device) refuse('permission_denied');
    }
    return at;
  }
  const own = (found) => {
    if (found.isDirectory()) refuse('not_file');
    if (!found.isFile() || found.nlink !== 1) refuse('permission_denied');
  };
  const named = (operation) => (name, bytes) => {
    try { return operation(name.startsWith('./') ? name.slice(2) : name, bytes); } catch (error) { throw new Error(kindOf(error)); }
  };
  return {
    read: named((name) => {
      const at = inside(checked(name, 'read'));
      const file = fs.openSync(at, O_RDONLY | O_NOFOLLOW | O_NONBLOCK);
      try {
        const found = fs.fstatSync(file);
        own(found);
        if (found.size > LONGEST) refuse('resource_limit');
        // A file can grow meanwhile.
        const bytes = Buffer.alloc(LONGEST + 1);
        let length = 0;
        for (let more = -1; more !== 0 && length < bytes.length; length += more) {
          more = fs.readSync(file, bytes, length, bytes.length - length, null);
        }
        if (length > LONGEST) refuse('resource_limit');
        try { new TextDecoder('utf-8', { fatal: true }).decode(bytes.subarray(0, length)); } catch { refuse('invalid_utf8'); }
        return bytes.subarray(0, length);
      } finally {
        fs.closeSync(file);
      }
    }),
    // The new file takes the place of the old one only when it is complete.
    write: named((name, bytes) => {
      if (bytes.length > LONGEST) refuse('resource_limit');
      const parts = checked(name, 'write');
      const last = parts.pop();
      const parent = inside(parts);
      if (!fs.statSync(parent).isDirectory()) refuse('not_found');
      const at = path.join(parent, last);
      const old = fs.lstatSync(at, { throwIfNoEntry: false });
      if (old) own(old);
      const fresh = path.join(parent, `.atto-t-${randomBytes(16).toString('hex')}`);
      const file = fs.openSync(fresh, 'wx', 0o600);
      try {
        try {
          fs.writeFileSync(file, bytes);
          fs.fsyncSync(file);
        } finally {
          fs.closeSync(file);
        }
        fs.renameSync(fresh, at);
      } catch (error) {
        fs.rmSync(fresh, { force: true });
        throw error;
      }
    }),
  };
}
