/** Browser-facing randomness comes from unsigned Web Crypto words, never Math.random or modulo bias. */
export function readGamePickerRandom(): number {
  const bytes = crypto.getRandomValues(new Uint8Array(4));
  return new DataView(bytes.buffer).getUint32(0);
}
