import assert from "node:assert/strict";
import { test } from "node:test";
import { scan, type Binary } from "./dll-scan.ts";
import { VC_RUNTIME } from "./pe.ts";

const WINDOWS = new Set(["kernel32.dll", "user32.dll"]);

test("an import beside the binary, from Windows or an API set is found", () => {
  const files: Binary[] = [
    { path: "ghost-tv.exe", imports: ["KERNEL32.dll", "libmpv-2.dll", "api-ms-win-crt-runtime-l1-1-0.dll"] },
    { path: "libmpv-2.dll", imports: ["kernel32.dll", "avcodec-63.dll"] },
    { path: "avcodec-63.dll", imports: ["user32.dll"] },
  ];
  const result = scan(files, WINDOWS, VC_RUNTIME);
  assert.deepEqual([...result.fromWindows].toSorted(), ["api-ms-win-crt-runtime-l1-1-0.dll", "kernel32.dll", "user32.dll"]);
  assert.deepEqual(result.needVc, []);
  assert.deepEqual(result.unknown, []);
});

test("the Visual C++ runtime is needed until a copy is beside the binary", () => {
  const without: Binary[] = [{ path: "ghost-tv.exe", imports: ["VCRUNTIME140.dll"] }];
  assert.deepEqual(scan(without, WINDOWS, VC_RUNTIME).needVc, [["ghost-tv.exe", "VCRUNTIME140.dll"]]);
  const withCopy: Binary[] = [...without, { path: "vcruntime140.dll", imports: ["kernel32.dll"] }];
  assert.deepEqual(scan(withCopy, WINDOWS, VC_RUNTIME).needVc, []);
});

test("a library loaded with Python gets the runtime beside Python's DLL", () => {
  const streamlink: Binary[] = [
    { path: "tools/streamlink/Python/python315.dll", imports: ["VCRUNTIME140.dll", "kernel32.dll"] },
    { path: "tools/streamlink/Python/vcruntime140.dll", imports: ["kernel32.dll"] },
    { path: "tools/streamlink/Python/DLLs/_ssl.pyd", imports: ["python315.dll", "libcrypto-3.dll", "VCRUNTIME140.dll"] },
    { path: "tools/streamlink/Python/DLLs/libcrypto-3.dll", imports: ["VCRUNTIME140.dll", "kernel32.dll"] },
  ];
  const result = scan(streamlink, WINDOWS, VC_RUNTIME);
  assert.deepEqual(result.needVc, [], "Python's copy serves _ssl.pyd and libcrypto");
  assert.deepEqual(result.unknown, []);
  // Without _ssl.pyd tying it to Python, libcrypto alone has no runtime.
  const alone = streamlink.filter((b) => !b.path.endsWith("_ssl.pyd"));
  assert.deepEqual(scan(alone, WINDOWS, VC_RUNTIME).needVc, [["tools/streamlink/Python/DLLs/libcrypto-3.dll", "VCRUNTIME140.dll"]]);
});

test("an extension module Python loads by name gets Python's runtime", () => {
  const streamlink: Binary[] = [
    { path: "tools/streamlink/Python/python315.dll", imports: ["VCRUNTIME140.dll"] },
    { path: "tools/streamlink/Python/vcruntime140.dll", imports: [] },
    { path: "tools/streamlink/pkgs/Crypto/Cipher/_ARC4.pyd", imports: ["VCRUNTIME140.dll", "kernel32.dll"] },
  ];
  assert.deepEqual(scan(streamlink, WINDOWS, VC_RUNTIME).needVc, []);
  const otherTool: Binary[] = [...streamlink.slice(0, 2), { path: "tools/other/x.pyd", imports: ["VCRUNTIME140.dll"] }];
  assert.deepEqual(scan(otherTool, WINDOWS, VC_RUNTIME).needVc, [["tools/other/x.pyd", "VCRUNTIME140.dll"]], "only its own tool's Python");
});

test("an exe's import in another folder of its own tool isn't found", () => {
  const files: Binary[] = [
    { path: "tools/a/bin/a.exe", imports: ["shared.dll", "VCRUNTIME140.dll"] },
    { path: "tools/a/lib/shared.dll", imports: [] },
    { path: "tools/a/lib/vcruntime140.dll", imports: [] },
  ];
  const result = scan(files, WINDOWS, VC_RUNTIME);
  assert.deepEqual(result.unknown, ["tools/a/bin/a.exe needs shared.dll"]);
  assert.deepEqual(result.needVc, [["tools/a/bin/a.exe", "VCRUNTIME140.dll"]]);
});

test("a copy in another tool's folder doesn't count", () => {
  const files: Binary[] = [
    { path: "tools/a/a.exe", imports: ["shared.dll"] },
    { path: "tools/b/shared.dll", imports: [] },
  ];
  assert.deepEqual(scan(files, WINDOWS, VC_RUNTIME).unknown, ["tools/a/a.exe needs shared.dll"]);
});

test("a DLL that isn't Windows' and isn't shipped is unknown", () => {
  const result = scan([{ path: "ghost-tv.exe", imports: ["mfplat.dll", "dxcore.dll"] }], WINDOWS, VC_RUNTIME);
  assert.deepEqual(result.unknown, ["ghost-tv.exe needs mfplat.dll", "ghost-tv.exe needs dxcore.dll"]);
});