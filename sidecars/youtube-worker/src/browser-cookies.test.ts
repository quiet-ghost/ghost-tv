import { describe, expect, it } from "@effect/vitest";
import { chromiumScheme, decryptChromiumGcm, isLockedFileError, openGcm, type StoredCookie } from "./browser-cookies.js";

const hex = (s: string) => Buffer.from(s, "hex");
const error = (code: string) => Object.assign(new Error("synthetic"), { code });
const stored = (host: string, encrypted: Uint8Array): StoredCookie => ({ host, name: "n", value: "", encrypted });

describe("Windows Chromium values (AES-256-GCM)", () => {
  it("opens the GCM specification's test case 15 laid out as a v10 value", () => {
    // McGrew and Viega, "The Galois/Counter Mode of Operation", test case 15 (256-bit key, no AAD).
    const key = hex("feffe9928665731c6d6a8f9467308308feffe9928665731c6d6a8f9467308308");
    const value = Buffer.concat([Buffer.from("v10"), hex("cafebabefacedbaddecaf888"),
      hex("522dc1f099567d07f47f37a32a84427d643a8cdcbfe5c0c97598a2bd2555d1aa8cb08e48590dbb3da7b08b1056828838c5f61e6393ba7a0abcc9f662898015ad"),
      hex("b094dac5d93471bdec1a502270e3cc6c")]);
    expect(openGcm(value, key)?.toString("hex")).toBe(
      "d9313225f88406e5a55909c5aff5269a86a7a9531534f7da2e4c303d8a318a721c3c0c95956809532fcf0e2449a6b525b16aedf5aa0de657ba637b391aafd255");
    // A flipped tag bit, a short value or a wrong-sized key: nothing.
    const tampered = Buffer.from(value);
    tampered[tampered.length - 1] = (tampered[tampered.length - 1] ?? 0) ^ 1;
    expect(openGcm(tampered, key)).toBeNull();
    expect(openGcm(value.subarray(0, 20), key)).toBeNull();
    expect(openGcm(value, key.subarray(0, 16))).toBeNull();
  });

  it("decrypts a pinned v10 value with the host hash (cookie DB v24+)", () => {
    // Synthetic: key 00..1f, nonce a0..ab, plaintext SHA-256(".youtube.com") + "synthetic/value=1".
    const key = Buffer.from([...Array(32).keys()]);
    const value = hex("763130a0a1a2a3a4a5a6a7a8a9aaabdaaa1d73ece39a09cd005550925beba48b65423a6fb14cedffdf0ec9fcc19a48a10f298bc74727543cb372a9650fe6c476c4fdd233315bd926a9274a646201d290");
    expect(decryptChromiumGcm(stored(".youtube.com", value), key, true)).toBe("synthetic/value=1");
    // Another host's hash, or the wrong key: nothing.
    expect(decryptChromiumGcm(stored(".google.com", value), key, true)).toBeNull();
    expect(decryptChromiumGcm(stored(".youtube.com", value), Buffer.alloc(32, 7), true)).toBeNull();
    expect(chromiumScheme(stored(".youtube.com", value))).toBe("v10");
  });

  it("tells app-bound (v20) values apart", () => {
    expect(chromiumScheme(stored("x", Buffer.from("v20aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")))).toBe("v20");
    expect(chromiumScheme(stored("x", Buffer.from("v12aaaa")))).toBe("other");
    expect(chromiumScheme({ host: "x", name: "n", value: "plain", encrypted: new Uint8Array() })).toBe("plain");
  });
});

describe("a cookie database the browser holds locked", () => {
  it("is EBUSY anywhere, and access errors only on Windows", () => {
    expect(isLockedFileError(error("EBUSY"), "linux")).toBe(true);
    expect(isLockedFileError(error("EBUSY"), "win32")).toBe(true);
    expect(isLockedFileError(error("EPERM"), "win32")).toBe(true);
    expect(isLockedFileError(error("EACCES"), "win32")).toBe(true);
    expect(isLockedFileError(error("EACCES"), "linux")).toBe(false);
    expect(isLockedFileError(error("ENOENT"), "win32")).toBe(false);
    expect(isLockedFileError("EBUSY", "win32")).toBe(false);
  });
});
