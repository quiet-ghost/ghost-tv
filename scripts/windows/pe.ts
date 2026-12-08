/**
 * Reading a Windows program's PE headers: the DLLs it imports (the import and delay-load tables),
 * so the build can check each program in the install finds them, beside it or in Windows itself;
 * and the record that names its PDB, whose ID Sentry matches a report's frames by.
 */
import { readFileSync } from "node:fs";

interface Headers {
  readonly view: DataView;
  /** The file offset of the PE signature. */
  readonly pe: number;
  readonly optional: number;
  /** Each section's characteristics, address and size once loaded. */
  readonly sections: ReadonlyArray<{ readonly characteristics: number; readonly address: number; readonly size: number }>;
  /** A data directory's RVA and size. */
  readonly directory: (index: number) => { rva: number; size: number };
  readonly offsetOf: (rva: number) => number;
}

/** Throws on a file that isn't a 64-bit PE image. */
function headers(bytes: Uint8Array): Headers {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const u16 = (at: number): number => view.getUint16(at, true);
  const u32 = (at: number): number => view.getUint32(at, true);
  if (bytes.length < 0x40 || u16(0) !== 0x5a4d) throw new Error("not a Windows program (no MZ header)");
  const pe = u32(0x3c);
  if (pe + 24 > bytes.length || u32(pe) !== 0x4550) throw new Error("not a Windows program (no PE header)");
  const sections = u16(pe + 6);
  const optionalSize = u16(pe + 20);
  const optional = pe + 24;
  if (u16(optional) !== 0x20b) throw new Error("not a 64-bit Windows program");
  const table = optional + optionalSize;
  return {
    view,
    pe,
    optional,
    sections: Array.from({ length: sections }, (_, i) => table + i * 40).map((s) => ({ characteristics: u32(s + 36), address: u32(s + 12), size: u32(s + 8) })),
    directory: (index) => ({ rva: u32(optional + 112 + index * 8), size: u32(optional + 112 + index * 8 + 4) }),
    offsetOf: (rva) => {
      for (let i = 0; i < sections; i++) {
        const s = table + i * 40;
        const [size, va, raw, pointer] = [u32(s + 8), u32(s + 12), u32(s + 16), u32(s + 20)];
        if (rva >= va && rva < va + Math.max(size, raw)) return rva - va + pointer;
      }
      throw new Error(`address 0x${rva.toString(16)} is in no section`);
    },
  };
}

/** The NUL-terminated string at file offset `start`. */
function text(bytes: Uint8Array, start: number, encoding: "latin1" | "utf-8"): string {
  const end = bytes.indexOf(0, start);
  return new TextDecoder(encoding).decode(bytes.subarray(start, end === -1 ? bytes.length : end));
}

/** The names of the DLLs `bytes` (a PE image) imports, as written in it. Throws on a file that
 * isn't a 64-bit PE image. */
export function imports(bytes: Uint8Array): string[] {
  const { view, directory, offsetOf } = headers(bytes);
  const names: string[] = [];
  // Import descriptors are 20 bytes with the name at +12; delay-load ones 32 bytes, name at +4.
  for (const [index, size, at] of [[1, 20, 12], [13, 32, 4]] as const) {
    const { rva } = directory(index);
    if (rva === 0) continue;
    for (let entry = offsetOf(rva); ; entry += size) {
      const nameRva = view.getUint32(entry + at, true);
      if (nameRva === 0) break;
      names.push(text(bytes, offsetOf(nameRva), "latin1"));
    }
  }
  return names;
}

export function importsOf(file: string): string[] {
  return imports(new Uint8Array(readFileSync(file)));
}

/** What a program says about its PDB, in Sentry's terms. */
export interface DebugRecord {
  /** The PDB's GUID and age as Sentry writes a debug ID (`<guid>-<age in hex>`, lowercase). */
  readonly debugId: string;
  /** The program's own ID: its link timestamp and image size (`<8 hex digits><hex>`, lowercase). */
  readonly codeId: string;
  /** The PDB's path as the linker wrote it (just its name with `/PDBALTPATH:%_PDB%`). */
  readonly pdb: string;
  /** `SizeOfImage`: how many bytes the program takes once loaded, from its load address. */
  readonly sizeOfImage: number;
  /** Where its code ends, from its load address: the end of its last code section. Sentry's Rust
   * SDK sends this as the image's size, the range a frame's address is looked up in. */
  readonly codeEnd: number;
}

const IMAGE_DIRECTORY_ENTRY_DEBUG = 6;
const pad = (n: number, width: number): string => n.toString(16).padStart(width, "0");
const IMAGE_DEBUG_TYPE_CODEVIEW = 2;
const IMAGE_SCN_CNT_CODE = 0x20;
const RSDS = 0x53445352;

/** The CodeView (`RSDS`) record of `bytes`, a 64-bit PE image; throws when it has none. */
export function debugRecord(bytes: Uint8Array): DebugRecord {
  const { view, pe, optional, sections, directory, offsetOf } = headers(bytes);
  const { rva, size } = directory(IMAGE_DIRECTORY_ENTRY_DEBUG);
  if (rva === 0) throw new Error("the program has no debug directory, so no PDB can match it");
  const start = offsetOf(rva);
  for (let entry = start; entry + 28 <= start + size; entry += 28) {
    if (view.getUint32(entry + 12, true) !== IMAGE_DEBUG_TYPE_CODEVIEW) continue;
    const at = view.getUint32(entry + 24, true);
    if (at + 24 > bytes.length || view.getUint32(at, true) !== RSDS) continue;
    const hex = (from: number, to: number): string => Array.from(bytes.subarray(from, to), (b) => b.toString(16).padStart(2, "0")).join("");
    const guid = at + 4;
    const age = view.getUint32(at + 20, true);
    const id = `${pad(view.getUint32(guid, true), 8)}-${pad(view.getUint16(guid + 4, true), 4)}-${pad(view.getUint16(guid + 6, true), 4)}-${hex(guid + 8, guid + 10)}-${hex(guid + 10, guid + 16)}`;
    const sizeOfImage = view.getUint32(optional + 56, true);
    return {
      debugId: age === 0 ? id : `${id}-${age.toString(16)}`,
      codeId: `${pad(view.getUint32(pe + 8, true), 8)}${sizeOfImage.toString(16)}`,
      pdb: text(bytes, at + 24, "utf-8"),
      sizeOfImage,
      codeEnd: Math.max(0, ...sections.filter((s) => (s.characteristics & IMAGE_SCN_CNT_CODE) !== 0).map((s) => s.address + s.size)),
    };
  }
  throw new Error("the program has no CodeView record, so no PDB can match it");
}

const IMAGE_DIRECTORY_ENTRY_SECURITY = 4;

/** Where an Authenticode signature is: the certificate table's file offset and size (that
 * directory holds a file offset, not an address), or `undefined` for an unsigned program. */
export function certificateTable(bytes: Uint8Array): { offset: number; size: number } | undefined {
  const { rva, size } = headers(bytes).directory(IMAGE_DIRECTORY_ENTRY_SECURITY);
  return rva === 0 || size === 0 ? undefined : { offset: rva, size };
}

export function debugRecordOf(file: string): DebugRecord {
  return debugRecord(new Uint8Array(readFileSync(file)));
}

/** The Visual C++ runtime's DLLs: on many PCs, but not part of Windows, so a program ships them. */
export const VC_RUNTIME = /^(vcruntime140(_1)?|msvcp140(_1|_2|_atomic_wait|_codecvt_ids)?|concrt140|vccorlib140)\.dll$/i;
