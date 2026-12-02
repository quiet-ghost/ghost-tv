/** The viewer's changelog without the streamer tools' `stream`-scoped entries. */

/** An entry release-please writes for a commit scoped `stream`: `* **stream:** …`. */
const STREAM_ENTRY = /^[*-] \*\*stream:\*\* /;
const BULLET = /^[*-] /;
const HEADING = /^#{1,6} /;

/** The text without `stream` entries (and their continuation lines), and without emptied sections. */
export function hideStream(text: string): string {
  const kept: string[] = [];
  let skipping = false;
  for (const line of text.split("\n")) {
    if (STREAM_ENTRY.test(line)) {
      skipping = true;
      continue;
    }
    // An entry's body continues on indented lines until a blank line, a bullet or a heading.
    if (skipping && line.startsWith("  ") && line.trim() !== "") continue;
    skipping = false;
    kept.push(line);
  }
  // Drop a `###` section with no entries left (up to the next heading).
  const out: string[] = [];
  for (let i = 0; i < kept.length; i += 1) {
    const line = kept[i] ?? "";
    if (line.startsWith("### ")) {
      const end = kept.findIndex((next, j) => j > i && HEADING.test(next));
      const body = kept.slice(i + 1, end === -1 ? kept.length : end);
      if (!body.some((next) => BULLET.test(next))) {
        i = (end === -1 ? kept.length : end) - 1;
        continue;
      }
    }
    out.push(line);
  }
  return out.join("\n").replace(/\n{4,}/g, "\n\n\n");
}

/** One version's section of a release-please CHANGELOG.md: its `## ` heading up to the next. */
export function section(changelog: string, version: string): string | null {
  const lines = changelog.split("\n");
  const start = lines.findIndex((line) => line.startsWith(`## [${version}]`) || line.startsWith(`## ${version} `));
  if (start === -1) return null;
  const end = lines.findIndex((line, i) => i > start && line.startsWith("## "));
  return lines.slice(start, end === -1 ? lines.length : end).join("\n").trim();
}
