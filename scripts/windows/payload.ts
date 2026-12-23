/**
 * The setup's payload as `apps/setup/src/payload.rs` writes it: the update zip appended to the setup
 * program, then its SHA-256, its length (u64, little-endian) and `GTVSETUP`, before any Authenticode
 * signature. The release workflow checks with it that the setup carries the very zip it publishes.
 *
 * Usage: node scripts/windows/payload.ts <setup.exe> <zip>
 */
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { basename, resolve } from "node:path";
import { certificateTable } from "./pe.ts";

const MAGIC = "GTVSETUP";
const TRAILER = 32 + 8 + 8;

export interface Payload {
  readonly offset: number;
  readonly length: number;
  /** What the trailer says the payload's SHA-256 is, lowercase hex. */
  readonly sha256: string;
}

const hex = (bytes: Uint8Array): string => Buffer.from(bytes).toString("hex");
const sha = (bytes: Uint8Array): string => createHash("sha256").update(bytes).digest("hex");

/** The payload `setup` carries, or `undefined` for a program without one (the uninstaller). Throws
 * when the trailer names bytes the file doesn't have. */
export function payload(setup: Uint8Array): Payload | undefined {
  // As payload.rs: a file that isn't a PE image has no signature to skip.
  const signature = (() => {
    try {
      return certificateTable(setup);
    } catch {
      return undefined;
    }
  })();
  const end = signature !== undefined && signature.offset + signature.size === setup.length ? signature.offset : setup.length;
  if (end < TRAILER) return undefined;
  const trailer = setup.subarray(end - TRAILER, end);
  if (new TextDecoder("latin1").decode(trailer.subarray(40)) !== MAGIC) return undefined;
  const length = new DataView(trailer.buffer, trailer.byteOffset + 32, 8).getBigUint64(0, true);
  if (length > BigInt(end - TRAILER)) throw new Error(`the trailer names a ${length}-byte payload, more than the ${end - TRAILER} bytes before it`);
  return { offset: end - TRAILER - Number(length), length: Number(length), sha256: hex(trailer.subarray(0, 32)) };
}

/** Why `setup` doesn't carry exactly `zip`, or `undefined` when it does. */
export function mismatch(setup: Uint8Array, zip: Uint8Array): string | undefined {
  const found = payload(setup);
  if (found === undefined) return "it has no payload trailer";
  const carried = setup.subarray(found.offset, found.offset + found.length);
  if (sha(carried) !== found.sha256) return `its payload has SHA-256 ${sha(carried)}, but its trailer says ${found.sha256}`;
  if (found.length !== zip.length || found.sha256 !== sha(zip)) return `its payload (${found.length} bytes, SHA-256 ${found.sha256}) isn't the zip (${zip.length} bytes, SHA-256 ${sha(zip)})`;
  return undefined;
}

if (process.argv[1] !== undefined && resolve(process.argv[1]) === resolve(import.meta.filename)) {
  const [setupFile, zipFile] = process.argv.slice(2);
  if (setupFile === undefined || zipFile === undefined) {
    console.error("usage: node scripts/windows/payload.ts <setup.exe> <zip>");
    process.exit(2);
  }
  const setup = new Uint8Array(readFileSync(setupFile));
  const zip = new Uint8Array(readFileSync(zipFile));
  const why = mismatch(setup, zip);
  if (why !== undefined) {
    console.error(`::error::${basename(setupFile)} doesn't carry ${basename(zipFile)}: ${why}. Nothing was checked or uploaded from them; rebuild both in one run of build.ts.`);
    process.exit(1);
  }
  const found = payload(setup);
  console.log(`${basename(setupFile)} carries ${basename(zipFile)} byte for byte (${found?.length} bytes at offset ${found?.offset}, SHA-256 ${found?.sha256})`);
}
