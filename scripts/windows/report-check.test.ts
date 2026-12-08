import assert from "node:assert/strict";
import { test } from "node:test";
import { eventsIn, imageOf, imagesOf, leaksIn, WORKER_STOPPED } from "./report-check.ts";

const IMAGE = {
  type: "symbolic",
  code_file: "~\\AppData\\Local\\Programs\\ghost-tv\\ghost-tv.exe",
  debug_id: "68c5c829-d5d5-4595-b98e-ec6e00660016-1",
  code_id: "6b1596ca277a000",
  debug_file: "ghost_tv.pdb",
  image_addr: "0x7ff612340000",
  image_size: 41394176,
};

/** An envelope as sentry-rust sends one: its header, then each item's header and payload. */
function envelope(...items: Array<[header: object, payload: object]>): string {
  return [JSON.stringify({ event_id: "1" }), ...items.flatMap(([header, payload]) => [JSON.stringify(header), JSON.stringify(payload)])].join("\n");
}

test("finds the events in an envelope, not its other items", () => {
  const event = { message: WORKER_STOPPED, release: "ghost-tv@0.1.0", debug_meta: { images: [IMAGE] } };
  const sent = eventsIn(envelope([{ type: "session" }, { status: "ok", release: "other" }], [{ type: "event", length: 10 }, event]));
  assert.equal(sent.length, 1);
  assert.equal(sent[0]?.event.release, "ghost-tv@0.1.0");
  assert.ok(sent[0]?.text.includes(WORKER_STOPPED));
  assert.deepEqual(eventsIn("not json\n{}"), []);
  assert.deepEqual(eventsIn(envelope([{ type: "event" }, { debug_meta: "not a list" }])), [], "an event of another shape isn't this one");
});

test("reads the images an event lists and picks the program's", () => {
  const dll = { ...IMAGE, code_file: "C:\\Windows\\System32\\KERNEL32.DLL", debug_id: "11111111-2222-3333-4444-555555555555-1", debug_file: "kernel32.pdb" };
  const [sent] = eventsIn(envelope([{ type: "event" }, { debug_meta: { images: [dll, IMAGE, { type: "symbolic" }] } }]));
  if (sent === undefined) assert.fail("the event parses");
  const { event } = sent;
  assert.equal(imagesOf(event).length, 2);
  assert.deepEqual(imageOf(event, "GHOST-TV.EXE"), {
    codeFile: IMAGE.code_file,
    debugId: IMAGE.debug_id,
    codeId: IMAGE.code_id,
    debugFile: IMAGE.debug_file,
  });
  assert.equal(imageOf(event, "tv.exe"), undefined, "a whole file name, not its end");
  const [bare] = eventsIn(envelope([{ type: "event" }, { debug_meta: { images: [{ name: "ghost-tv.exe", id: IMAGE.debug_id }] } }]));
  assert.equal(bare === undefined ? undefined : imageOf(bare.event, "ghost-tv.exe")?.codeFile, "ghost-tv.exe", "a name without a folder, as the app sends it");
  assert.equal(imageOf({}, "ghost-tv.exe"), undefined, "an event without images");
});

test("reads an image as sentry-rust writes it (name, id)", () => {
  const { code_file: name, debug_id: id, ...rest } = IMAGE;
  const [sent] = eventsIn(envelope([{ type: "event" }, { debug_meta: { images: [{ ...rest, name, id }] } }]));
  if (sent === undefined) assert.fail("the event parses");
  assert.deepEqual(imageOf(sent.event, "ghost-tv.exe"), { codeFile: name, debugId: id, codeId: IMAGE.code_id, debugFile: IMAGE.debug_file });
});

test("finds the machine's folders, its user and drive paths in an event as sent", () => {
  const profile = "C:\\Users\\runneradmin\\AppData\\Local\\Temp\\ghost-tv-report-x\\profile";
  const clean = JSON.stringify({ message: WORKER_STOPPED, debug_meta: { images: [{ name: "ghost-tv.exe" }] }, breadcrumbs: [{ message: "fetched https://example.test/a:/b" }] });
  assert.deepEqual(leaksIn(clean, [profile], "runneradmin"), []);
  const escaped = JSON.stringify({ extra: { path: `${profile}\\Roaming\\ghost-tv` } });
  assert.match(leaksIn(escaped, [profile], "someone").join(), /the folder/);
  assert.match(leaksIn(JSON.stringify({ x: "c:/users/RUNNERADMIN/x" }), [], "runneradmin").join(), /user name.*drive path/);
  assert.match(leaksIn(JSON.stringify({ x: "D:\\Apps\\ghost-tv\\ghost-tv.exe" }), [], "nobody").join(), /drive path \(D:/);
});
