import { readdir } from "node:fs/promises";
import { join } from "node:path";
import { brotliCompressSync, constants, gzipSync } from "node:zlib";

// Compression is build-time work; the request path only selects an existing file.
let files = 0;
for (const relative of ["../../overlay/dist/assets"]) {
  const directory = join(import.meta.dirname, relative);
  for (const name of await readdir(directory)) {
    if (!/\.(?:js|css)$/.test(name)) continue;
    const path = join(directory, name);
    const bytes = new Uint8Array(await Bun.file(path).arrayBuffer());
    await Promise.all([
      Bun.write(`${path}.gz`, gzipSync(bytes, { level: 9 })),
      Bun.write(
        `${path}.br`,
        brotliCompressSync(bytes, {
          params: { [constants.BROTLI_PARAM_QUALITY]: 9 },
        }),
      ),
    ]);
    files += 1;
  }
}
console.log(`Precompressed ${files} JavaScript/CSS assets (Brotli + gzip).`);
