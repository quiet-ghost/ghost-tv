/**
 * The DLLs a Windows program imports, read from its PE headers (the import and delay-load
 * tables), so the build can check each program in the install finds them: beside it or in
 * Windows itself.
 */
import { readFileSync } from "node:fs";

/** The names of the DLLs `bytes` (a PE image) imports, as written in it. Throws on a file that
 * isn't a 64-bit PE image. */
export function imports(bytes: Uint8Array): string[] {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const u16 = (at: number): number => view.getUint16(at, true);
  const u32 = (at: number): number => view.getUint32(at, true);
  if (bytes.length < 0x40 || u16(0) !== 0x5a4d) throw new Error("not a Windows program (no MZ header)");
  const pe = u32(0x3c);
  if (u32(pe) !== 0x4550) throw new Error("not a Windows program (no PE header)");
  const sections = u16(pe + 6);
  const optionalSize = u16(pe + 20);
  const optional = pe + 24;
  if (u16(optional) !== 0x20b) throw new Error("not a 64-bit Windows program");
  const directory = (index: number): number => u32(optional + 112 + index * 8);
  const table = optional + optionalSize;
  const offsetOf = (rva: number): number => {
    for (let i = 0; i < sections; i++) {
      const s = table + i * 40;
      const [size, va, raw, pointer] = [u32(s + 8), u32(s + 12), u32(s + 16), u32(s + 20)];
      if (rva >= va && rva < va + Math.max(size, raw)) return rva - va + pointer;
    }
    throw new Error(`address 0x${rva.toString(16)} is in no section`);
  };
  const name = (rva: number): string => {
    const start = offsetOf(rva);
    const end = bytes.indexOf(0, start);
    return new TextDecoder("latin1").decode(bytes.subarray(start, end === -1 ? bytes.length : end));
  };
  const names: string[] = [];
  // Import descriptors are 20 bytes with the name at +12; delay-load ones 32 bytes, name at +4.
  for (const [index, size, at] of [[1, 20, 12], [13, 32, 4]] as const) {
    const rva = directory(index);
    if (rva === 0) continue;
    for (let entry = offsetOf(rva); ; entry += size) {
      const nameRva = u32(entry + at);
      if (nameRva === 0) break;
      names.push(name(nameRva));
    }
  }
  return names;
}

export function importsOf(file: string): string[] {
  return imports(new Uint8Array(readFileSync(file)));
}

/** The Visual C++ runtime's DLLs: on many PCs, but not part of Windows, so a program ships them. */
export const VC_RUNTIME = /^(vcruntime140(_1)?|msvcp140(_1|_2|_atomic_wait|_codecvt_ids)?|concrt140|vccorlib140)\.dll$/i;
