// Starts the compiled service (`bun run build:service` first) from an empty working directory with an isolated
// per-user data directory, then checks that it serves the API (and no web dashboard) without touching the working
// directory.
import { existsSync, readdirSync } from "node:fs";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { z } from "zod";
import { readServiceRegistration } from "@ghost-stream/service/server/service-registration.ts";

const executable = resolve(
  "build/service",
  process.platform === "win32" ? "ghost-stream-service.exe" : "ghost-stream-service",
);
if (!existsSync(executable)) {
  console.error(`No compiled service at ${executable}. Run \`bun run build:service\` first.`);
  process.exit(1);
}

function freePort(): number {
  const probe = Bun.serve({ hostname: "127.0.0.1", port: 0, fetch: () => new Response() });
  const port = probe.port;
  probe.stop(true);
  if (port === undefined) throw new Error("Could not reserve a loopback port for the smoke test.");
  return port;
}

const workingDirectory = await mkdtemp(join(tmpdir(), "rainbet-service-cwd-"));
const dataHome = await mkdtemp(join(tmpdir(), "rainbet-service-data-"));
const port = freePort();
let vitePort = freePort();
while (vitePort === port) vitePort = freePort();
const origin = `http://127.0.0.1:${port}`;

// Only what the service needs: no inherited app settings, Twitch configuration or database path.
const service = Bun.spawn([executable], {
  cwd: workingDirectory,
  env: {
    PATH: process.env["PATH"] ?? "",
    HOME: process.env["HOME"] ?? "",
    // Off, so the smoke never reaches Twitch: the built-in client would otherwise configure sign-in.
    GHOST_STREAM_TWITCH_CLIENT_ID: "",
    LOCALAPPDATA: dataHome,
    XDG_DATA_HOME: dataHome,
    PORT: String(port),
    VITE_PORT: String(vitePort),
  },
  stdout: "pipe",
  stderr: "pipe",
});

async function waitForService(): Promise<void> {
  const deadline = Date.now() + 15_000;
  while (Date.now() < deadline) {
    if (service.exitCode !== null) {
      throw new Error(
        `The service exited with ${service.exitCode} before listening.\n${await new Response(service.stderr).text()}`,
      );
    }
    try {
      await fetch(`${origin}/api/profiles`);
      return;
    } catch {
      await Bun.sleep(100);
    }
  }
  throw new Error(`The service did not listen on ${origin} within 15 seconds.`);
}

const registrationFile = join(dataHome, "ghost-stream", "service.json");
async function waitForRegistration() {
  const deadline = Date.now() + 5_000;
  while (Date.now() < deadline) {
    const registration = await readServiceRegistration(registrationFile);
    if (registration.ok) return registration.value;
    await Bun.sleep(50);
  }
  throw new Error(`The service did not write ${registrationFile} within 5 seconds.`);
}

const failures: string[] = [];
try {
  await waitForService();
  // The web dashboard is gone (ghost-tv owner decision 9): the desktop app is the only client.
  const root = await fetch(`${origin}/`);
  if (root.status !== 404)
    failures.push(`/ returned ${root.status}, expected 404 (no web dashboard)`);
  await root.arrayBuffer();
  const registration = await waitForRegistration();
  const owner = { Authorization: `Bearer ${registration.secret}` };
  if (registration.origin !== origin)
    failures.push(`service.json advertises ${registration.origin}, expected ${origin}`);

  const anonymous = await fetch(`${origin}/api/profiles`);
  if (anonymous.status !== 403)
    failures.push(`/api/profiles without a credential returned ${anonymous.status}, expected 403`);
  await anonymous.arrayBuffer();
  const profiles = await fetch(`${origin}/api/profiles`, { headers: owner });
  if (profiles.status !== 200)
    failures.push(`/api/profiles with the owner secret returned ${profiles.status}`);
  await profiles.arrayBuffer();

  const link = await fetch(`${origin}/api/host/dashboard-link`, { method: "POST", headers: owner });
  const { url } = z.object({ url: z.url() }).parse(await link.json());
  const connected = await fetch(url, { redirect: "manual" });
  const cookie = connected.headers.get("Set-Cookie")?.split(";")[0];
  if (connected.status !== 303 || !cookie)
    failures.push(`connect link returned ${connected.status}`);
  else {
    const browser = await fetch(`${origin}/api/profiles`, { headers: { Cookie: cookie } });
    if (browser.status !== 200)
      failures.push(`dashboard session cookie returned ${browser.status}`);
    await browser.arrayBuffer();
  }

  const signIn = await fetch(`${origin}/api/host/sign-in`, { headers: owner });
  if (signIn.status !== 503)
    failures.push(`unconfigured Twitch sign-in returned ${signIn.status}, expected 503`);
  await signIn.arrayBuffer();

  const database = join(dataHome, "ghost-stream", "ledger.sqlite");
  if (!existsSync(database)) failures.push(`no database at ${database}`);
  const stray = readdirSync(workingDirectory);
  if (stray.length > 0)
    failures.push(`the service wrote to its working directory: ${stray.join(", ")}`);
} finally {
  service.kill("SIGTERM");
  const exitCode = await service.exited;
  if (exitCode !== 0) failures.push(`the service exited with ${exitCode} after SIGTERM`);
  if (existsSync(registrationFile)) failures.push("service.json was left behind after shutdown");
  await rm(workingDirectory, { recursive: true, force: true });
  await rm(dataHome, { recursive: true, force: true });
}

if (failures.length > 0) {
  console.error(`Compiled service smoke failed:\n- ${failures.join("\n- ")}`);
  process.exit(1);
}
console.log(`Compiled service smoke passed: ${executable}`);
