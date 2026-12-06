/**
 * Which DLLs the Windows install's programs and libraries need and where each comes from: beside
 * the binary, from a binary loaded together with it, from Windows, or nowhere. Pure, for build.ts
 * and its tests.
 *
 * An import table names what loads when the binary loads; a DLL loaded by name at run time
 * (`LoadLibrary`, Python's extension modules, libmpv's GPU drivers) isn't in it, so a scan can't
 * see those, only what each of them imports once it's in the package.
 */

/** A shipped binary: its path in the install folder (with `/`) and the DLL names it imports. */
export interface Binary {
  readonly path: string;
  readonly imports: readonly string[];
}

export interface Scan {
  /** Windows' own DLLs the package uses. */
  readonly fromWindows: ReadonlySet<string>;
  /** Visual C++ runtime DLLs a binary needs that nothing loaded with it provides: `[binary, dll]`. */
  readonly needVc: readonly (readonly [string, string])[];
  /** Everything else that can't be found: `"<binary> needs <dll>"`. */
  readonly unknown: readonly string[];
}

const dirOf = (path: string): string => path.slice(0, Math.max(0, path.lastIndexOf("/")));
const nameOf = (path: string): string => path.slice(path.lastIndexOf("/") + 1).toLowerCase();
/** A tool's own folder (`tools/<name>`), or the install's top for the app's files. */
const groupOf = (path: string): string => (path.startsWith("tools/") ? path.split("/").slice(0, 2).join("/") : "");

/**
 * Scans `binaries`. A binary's import is satisfied by a file of that name beside it; or beside a
 * binary loaded together with it: the binaries it imports and that import it, and for a `.pyd`
 * the tool's Python DLL (Windows loads a DLL once per process, so a later import of the same name
 * gets the copy already loaded: Python's `_ssl.pyd` imports `python3xx.dll`, whose folder has
 * `vcruntime140.dll`, so the `libcrypto-3.dll` it also imports gets that one); or by Windows
 * (`windows`, and API sets). Only Python's binaries find imports elsewhere in their tool's folder;
 * an `.exe`'s and other DLLs' must be beside them, where the loader looks.
 */
export function scan(binaries: readonly Binary[], windows: ReadonlySet<string>, vcRuntime: RegExp): Scan {
  const byName = new Map<string, Binary[]>();
  for (const b of binaries) byName.set(nameOf(b.path), [...(byName.get(nameOf(b.path)) ?? []), b]);
  /** Loaded by Python, into a process whose Python DLL already brought its own imports: a `.pyd`
   * or the tool's `python3xx.dll`. Only these may find an import elsewhere in their tool. */
  const python = (b: Binary): boolean => /\.pyd$/i.test(b.path) || /^python3\d*\.dll$/.test(nameOf(b.path));
  /** What `dll` imported by `from` resolves to in the package: beside it, as the Windows loader
   * looks; for Python's binaries, else anywhere in its tool. */
  const resolveImport = (from: Binary, dll: string): Binary | undefined => {
    const candidates = byName.get(dll.toLowerCase()) ?? [];
    const beside = candidates.find((c) => dirOf(c.path) === dirOf(from.path));
    return beside ?? (python(from) ? candidates.find((c) => groupOf(c.path) === groupOf(from.path)) : undefined);
  };
  // Binaries loaded together: connected through imports that resolve in the package. An import of
  // the runtime itself joins nothing: whether a copy of it is loaded first is what's being asked.
  const links = new Map<string, Set<string>>(binaries.map((b) => [b.path, new Set<string>()]));
  for (const b of binaries) {
    for (const dll of b.imports.filter((name) => !vcRuntime.test(name))) {
      const target = resolveImport(b, dll);
      if (target === undefined) continue;
      links.get(b.path)?.add(target.path);
      links.get(target.path)?.add(b.path);
    }
    // Python loads its extension modules (`.pyd`) into its own process by name, with no import of
    // its DLL needed (pycryptodome's): one is loaded with the tool's `python3xx.dll`.
    if (/\.pyd$/i.test(b.path)) {
      for (const pythonDll of binaries.filter((p) => /^python3\d*\.dll$/.test(nameOf(p.path)) && groupOf(p.path) === groupOf(b.path))) {
        links.get(b.path)?.add(pythonDll.path);
        links.get(pythonDll.path)?.add(b.path);
      }
    }
  }
  const together = (start: string): Set<string> => {
    const seen = new Set<string>([start]);
    const queue = [start];
    for (let next = queue.pop(); next !== undefined; next = queue.pop()) {
      for (const linked of links.get(next) ?? []) {
        if (!seen.has(linked)) {
          seen.add(linked);
          queue.push(linked);
        }
      }
    }
    return seen;
  };
  const fromWindows = new Set<string>();
  const needVc: [string, string][] = [];
  const unknown: string[] = [];
  for (const b of binaries) {
    const dirs = new Set([...together(b.path)].map(dirOf));
    for (const dll of b.imports) {
      const lower = dll.toLowerCase();
      const provided = (byName.get(lower) ?? []).some((c) => dirs.has(dirOf(c.path)));
      if (provided) continue;
      if (/^(api|ext)-ms-win-/.test(lower) || windows.has(lower)) {
        fromWindows.add(lower);
      } else if (vcRuntime.test(dll)) {
        needVc.push([b.path, dll]);
      } else {
        unknown.push(`${b.path} needs ${dll}`);
      }
    }
  }
  return { fromWindows, needVc, unknown };
}