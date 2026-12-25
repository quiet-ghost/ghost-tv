/**
 * The dev channel's pointer, read through GitHub's API: the file `latest` on the branch
 * `dev-channel`, holding the number of the newest published build.
 */
import { ghApi } from "./gh.ts";
import { DEV_NUMBER_MAX } from "./version.ts";

/** What the dev channel points at: the newest build machines see, 0 before the first. */
export type DevPointer = { readonly ok: true; readonly number: number } | { readonly ok: false; readonly error: string };

/** Reads `repo`'s pointer; needs `gh` with GH_TOKEN set. */
export function readDevPointer(repo: string): DevPointer {
  const answer = ghApi(`repos/${repo}/contents/latest?ref=dev-channel`);
  if (!answer.ok) {
    if (answer.missing) return { ok: true, number: 0 };
    return { ok: false, error: `couldn't read the dev channel's pointer, so nothing is decided: ${answer.error}. Run this job again.` };
  }
  const file: { readonly content?: string } = JSON.parse(answer.body);
  const text = Buffer.from(file.content ?? "", "base64").toString("latin1");
  // The app's rule: digits and at most one final newline.
  const digits = /^([1-9][0-9]{0,11})\n?$/.exec(text)?.[1];
  if (digits === undefined || text.length > 32 || Number(digits) > DEV_NUMBER_MAX) {
    return { ok: false, error: `the dev-channel branch's "latest" isn't a build number (${JSON.stringify(text.slice(0, 40))}), so no app follows it. Put the newest published build's number in it.` };
  }
  return { ok: true, number: Number(digits) };
}
