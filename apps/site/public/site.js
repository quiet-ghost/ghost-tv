// The site's only script: the light/dark switch, the download button's platform, the trailer's
// play button, and the download table once release.json names a release. Loaded blocking in <head> so the appearance
// applies before the first paint; the rest waits for the document. Without JavaScript the page is
// complete: dark, with "Coming soon" downloads.

const THEME_KEY = "ghost-tv-theme";
const PAGE_COLOUR = { dark: "#191724", light: "#faf4ed" };
const LIGHT_QUERY = "(prefers-color-scheme: light)";
const RELEASES = "https://github.com/quiet-ghost/ghost-tv/releases/";

/** The appearance the visitor picked with the switch, or null to follow the system. */
function savedTheme() {
  try {
    const saved = localStorage.getItem(THEME_KEY);
    return saved === "light" || saved === "dark" ? saved : null;
  } catch {
    return null;
  }
}

/** @returns {"light" | "dark"} */
function systemTheme() {
  return matchMedia(LIGHT_QUERY).matches ? "light" : "dark";
}

/** @param {"light" | "dark"} theme */
function applyTheme(theme) {
  document.documentElement.dataset.theme = theme;
  document.querySelector('meta[name="theme-color"]')?.setAttribute("content", PAGE_COLOUR[theme]);
  const toggle = document.getElementById("theme-toggle");
  if (toggle !== null) {
    toggle.setAttribute("aria-pressed", String(theme === "light"));
    toggle.setAttribute("aria-label", theme === "light" ? "Switch to dark mode" : "Switch to light mode");
  }
}

function setUpToggle() {
  const toggle = document.getElementById("theme-toggle");
  if (toggle === null) return;
  toggle.hidden = false;
  applyTheme(savedTheme() ?? systemTheme());
  toggle.addEventListener("click", () => {
    const next = document.documentElement.dataset.theme === "light" ? "dark" : "light";
    applyTheme(next);
    try {
      localStorage.setItem(THEME_KEY, next);
    } catch {
      // Storage off (private mode, blocked): the switch still works for this visit.
    }
  });
  // Until the visitor picks one, follow the system as it changes (an evening switch, say).
  matchMedia(LIGHT_QUERY).addEventListener("change", () => {
    if (savedTheme() === null) applyTheme(systemTheme());
  });
}

/** The visitor's platform when it's one ghost-tv ships for, or null. */
function visitorPlatform() {
  const agent = navigator.userAgent;
  if (/Windows/.test(agent)) return "windows";
  if (/Linux/.test(agent) && !/Android/.test(agent)) return "linux";
  return null;
}

const PLATFORM_NAME = { linux: "Linux", windows: "Windows" };

/** Names the visitor's platform on the hero's download button; once a release is known, only
 *  when it has a download for that platform. @param {Release | null} release */
function labelPrimary(release) {
  const label = document.getElementById("primary-label");
  const platform = visitorPlatform();
  if (label === null) return;
  const offered = platform !== null && (release === null || release.downloads.some((d) => d.platform === platform));
  label.textContent = offered ? `Download for ${PLATFORM_NAME[platform]}` : "Download";
}

/**
 * @typedef {{ platform: "linux" | "windows", file: string, url: string, sha256: string, bytes: number }} Download
 * @typedef {{ version: string, notes: string, downloads: Download[] }} Release
 */

/** A string field's value, or null when it's missing or not a string. */
function stringField(value) {
  return value !== null && value !== undefined && String(value) === value ? value : null;
}

/**
 * release.json as the release workflow writes it (see apps/site/README.md), or null when it
 * names no release yet or doesn't parse: the page then keeps "Coming soon".
 * @returns {Release | null}
 */
function parseRelease(json) {
  if (json === null || Object(json) !== json) return null;
  const version = stringField(json.version);
  const notes = stringField(json.notes);
  if (version === null || !/^\d+\.\d+\.\d+(?:-[0-9A-Za-z.]+)?$/.test(version)) return null;
  if (notes === null || !notes.startsWith(RELEASES)) return null;
  if (!Array.isArray(json.downloads)) return null;
  /** @type {Download[]} */
  const downloads = [];
  for (const entry of json.downloads) {
    if (entry === null || Object(entry) !== entry) return null;
    const platform = entry.platform === "linux" || entry.platform === "windows" ? entry.platform : null;
    const file = stringField(entry.file);
    const url = stringField(entry.url);
    const sha256 = stringField(entry.sha256);
    const bytes = Number.isSafeInteger(entry.bytes) && entry.bytes > 0 ? entry.bytes : null;
    if (platform === null || file === null || url === null || sha256 === null || bytes === null) return null;
    if (!url.startsWith(`${RELEASES}download/`) || !/^[0-9a-f]{64}$/.test(sha256)) return null;
    downloads.push({ platform, file, url, sha256, bytes });
  }
  return downloads.length > 0 ? { version, notes, downloads } : null;
}

/** @param {string} tag @param {string} className @param {string} text */
function element(tag, className, text) {
  const node = document.createElement(tag);
  if (className !== "") node.className = className;
  node.textContent = text;
  return node;
}

/** @param {number} bytes */
function megabytes(bytes) {
  return `${(bytes / 1_000_000).toFixed(0)} MB`;
}

const PLATFORM_NOTE = {
  linux: "make it executable (chmod +x), then run it",
  windows: "per user, no admin rights needed",
};

/** A button that copies a checksum, and says whether it worked. @param {Download} download */
function copyButton(download) {
  const button = element("button", "copy", "Copy");
  button.type = "button";
  button.setAttribute("aria-label", `Copy the SHA-256 of ${download.file}`);
  button.addEventListener("click", () => {
    navigator.clipboard.writeText(download.sha256).then(
      () => (button.textContent = "Copied"),
      () => (button.textContent = "Select it instead"),
    );
    setTimeout(() => (button.textContent = "Copy"), 2000);
  });
  return button;
}

/** Fills each platform's row with its file, size, checksum and download link. @param {Release} release */
function showRelease(release) {
  const status = document.getElementById("hero-status");
  const title = document.getElementById("download-title");
  const summary = document.getElementById("download-summary");
  const platforms = Object.keys(PLATFORM_NAME).filter((p) => release.downloads.some((d) => d.platform === p));
  if (status !== null) status.textContent = `v${release.version} for ${platforms.map((p) => PLATFORM_NAME[p]).join(" and ")}`;
  // A platform the release has no download for isn't offered.
  for (const row of document.querySelectorAll("#platforms tr[data-platform]")) {
    row.hidden = !platforms.includes(row.getAttribute("data-platform") ?? "");
  }
  for (const link of document.querySelectorAll("[data-download-platform]")) {
    link.hidden = !platforms.includes(link.getAttribute("data-download-platform") ?? "");
  }
  labelPrimary(release);
  if (title !== null) title.textContent = `ghost-tv v${release.version}`;
  if (summary !== null) {
    summary.textContent = "Check a file against its SHA-256 before you run it, if you like. ";
    const notes = element("a", "", "Release notes");
    notes.href = release.notes;
    summary.append(notes);
  }
  for (const download of release.downloads) {
    const row = document.querySelector(`#platforms tr[data-platform="${download.platform}"]`);
    const file = row?.querySelector(".file");
    const hash = row?.querySelector(".hash");
    const action = row?.querySelector(".act");
    if (file === null || file === undefined || hash === null || hash === undefined || action === null || action === undefined) continue;
    const size = megabytes(download.bytes);
    file.replaceChildren(element("code", "", download.file), element("small", "", `${size} · ${PLATFORM_NOTE[download.platform]}`));
    hash.replaceChildren(element("code", "", download.sha256), copyButton(download));
    const link = element("a", "btn sm primary", "Download");
    link.href = download.url;
    link.setAttribute("aria-label", `Download ${download.file}, ${size}`);
    action.replaceChildren(link);
  }
}

/** The trailer: its poster and a play button; a click plays it with sound and the player's own
 *  controls. Without this script it's a plain player with controls. */
function setUpTrailer() {
  const film = document.getElementById("film");
  const video = film?.querySelector("video");
  const play = film?.querySelector("button");
  if (!video || !play) return;
  video.controls = false;
  play.hidden = false;
  play.addEventListener("click", () => {
    play.hidden = true;
    video.controls = true;
    video.play().catch(() => {
      // Playback refused (a policy, no network): the controls stay for another try.
    });
    video.focus();
  });
}

async function loadRelease() {
  try {
    const response = await fetch("/release.json", { headers: { accept: "application/json" } });
    if (!response.ok) return;
    const release = parseRelease(await response.json());
    if (release !== null) showRelease(release);
  } catch {
    // Offline or a bad manifest: "Coming soon" and the GitHub link stay, which is still true.
  }
}

applyTheme(savedTheme() ?? systemTheme());
document.addEventListener("DOMContentLoaded", () => {
  setUpToggle();
  labelPrimary(null);
  setUpTrailer();
  void loadRelease();
});
