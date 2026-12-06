import assert from "node:assert/strict";
import { test } from "node:test";
import { imports, VC_RUNTIME } from "./pe.ts";

/** A PE32+ image with one section at RVA 0x1000 (file offset 0x200) holding an import table for
 * `names` and a delay-load table for `delayed`. */
const rva = (offset: number): number => offset - 0x200 + 0x1000;

function image(names: string[], delayed: string[]): Uint8Array {
  const bytes = new Uint8Array(0x800);
  const view = new DataView(bytes.buffer);
  const pe = 0x80;
  const optional = pe + 24;
  const optionalSize = 112 + 16 * 8;
  bytes.set([0x4d, 0x5a], 0);
  view.setUint32(0x3c, pe, true);
  view.setUint32(pe, 0x4550, true);
  view.setUint16(pe + 6, 1, true);
  view.setUint16(pe + 20, optionalSize, true);
  view.setUint16(optional, 0x20b, true);
  const section = optional + optionalSize;
  view.setUint32(section + 8, 0x600, true);
  view.setUint32(section + 12, 0x1000, true);
  view.setUint32(section + 16, 0x600, true);
  view.setUint32(section + 20, 0x200, true);
  let strings = 0x600;
  const put = (text: string): number => {
    const at = strings;
    bytes.set(new TextEncoder().encode(text), at);
    strings += text.length + 1;
    return rva(at);
  };
  names.forEach((n, i) => view.setUint32(0x200 + i * 20 + 12, put(n), true));
  delayed.forEach((n, i) => view.setUint32(0x400 + i * 32 + 4, put(n), true));
  view.setUint32(optional + 112 + 8, rva(0x200), true);
  if (delayed.length > 0) view.setUint32(optional + 112 + 13 * 8, rva(0x400), true);
  return bytes;
}

test("reads the imported and delay-loaded DLLs", () => {
  assert.deepEqual(imports(image(["KERNEL32.dll", "VCRUNTIME140.dll"], ["d3d12.dll"])), ["KERNEL32.dll", "VCRUNTIME140.dll", "d3d12.dll"]);
  assert.deepEqual(imports(image([], [])), []);
});

test("refuses what isn't a 64-bit program", () => {
  assert.throws(() => imports(new Uint8Array(0x100)), /MZ/);
  const pe32 = image(["a.dll"], []);
  new DataView(pe32.buffer).setUint16(0x80 + 24, 0x10b, true);
  assert.throws(() => imports(pe32), /64-bit/);
});

test("knows the Visual C++ runtime from Windows' own DLLs", () => {
  assert.ok(VC_RUNTIME.test("VCRUNTIME140.dll") && VC_RUNTIME.test("vcruntime140_1.dll") && VC_RUNTIME.test("MSVCP140.dll"));
  assert.ok(!VC_RUNTIME.test("ucrtbase.dll") && !VC_RUNTIME.test("api-ms-win-crt-runtime-l1-1-0.dll") && !VC_RUNTIME.test("msvcrt.dll"));
});
