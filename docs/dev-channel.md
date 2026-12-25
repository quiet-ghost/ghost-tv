# The development channel

Every merge to `master` makes a build of ghost-tv that anyone can install and that keeps itself up to
date: `0.0.0-dev-34`, then `0.0.0-dev-35`, and so on. It's how changes are tried on real machines
between stable releases. Stable releases (`docs/releasing.md`) are separate: their own version
numbers, address and keys.

- [Installing one](#installing-one)
- [Going back](#going-back)
- [Moving to stable](#moving-to-stable)
- [How a build is made](#how-a-build-is-made)
- [When the update tests run](#when-the-update-tests-run)
- [The number](#the-number)
- [How a machine finds the next one](#how-a-machine-finds-the-next-one)
- [Trust](#trust)
- [Trying a pull request](#trying-a-pull-request)
- [Turning it on](#turning-it-on)
- [Turning it off, and keys](#turning-it-off-and-keys)
- [When something fails](#when-something-fails)
- [Checking it](#checking-it)

## Installing one

Once per machine; after that it updates itself. From the newest `0.0.0-dev-N` on the
[releases page](https://github.com/quiet-ghost/ghost-tv/releases) (marked "Pre-release"):

- **Linux:** download `ghost-tv-0.0.0-dev-N-x86_64.AppImage`, make it executable, and put it where
  your ghost-tv already is, under the name it already has (for example
  `~/Applications/ghost-tv.AppImage`). Updates replace the file at that same path, so its name and
  the launcher entry that points at it stay as they are. Quit ghost-tv first, or restart it after.
- **Windows:** close ghost-tv and run `ghost-tv-0.0.0-dev-N-windows-x86_64-setup.exe` (`--silent`
  for no questions). It replaces the installed copy.

A dev build uses the same settings, queue, history and sign-ins as any other ghost-tv on the machine,
and counts as the same app (one window at a time on Windows), so it takes the place of a stable or
test build with nothing lost.

**What you see.** The corner of the window and Settings › About say which build this is (`dev-34`,
"Version 0.0.0-dev-34"), and About has one line on what changed in it. ghost-tv looks for the next
build 10 seconds after it starts and every 30 minutes, downloads it in the background, and says
"ghost-tv dev-35 is ready" with a Restart button. Without Restart, the new build runs the next time
ghost-tv starts. Settings › General › Updates turns the checks off, or makes ghost-tv ask before it
downloads; that choice is a dev build's own and doesn't change what a stable build does.

After an update is ready, ghost-tv looks no further until it restarts. If several builds came out
meanwhile, it restarts into the one it downloaded and offers the newest shortly after.

## Going back

- **A build that doesn't start** is undone without you: on Linux the new AppImage must answer
  `--version` before it replaces the old one, on Windows right after the swap; and one that crashes
  within its first 10 seconds is replaced by the previous build at the next start. ghost-tv says so,
  and doesn't fetch that build by itself again; the next one it does. (One that only didn't answer in
  time is tried once more first.)
- **A download that fails** changes nothing. The same build is tried again after 30 minutes, then an
  hour, two, and so on up to a day; a newer build, or Check now, is fetched at once.
- **A build that starts but misbehaves:** first turn off Settings › General › "Check for updates", or
  the earlier build would update itself again within seconds (every build on the machine shares the
  setting). Then install an earlier one from the releases page, the same way as the first time. The ten
  newest are kept. Turn the setting back on when a fixed build is out.

## Moving to stable

Nothing moves a machine from one channel to the other by itself: a dev build never offers a stable
release, and a stable release never offers a dev build. To leave the channel, install the stable
AppImage over the file, or run the stable setup. Settings and sign-ins stay, and from then on the
machine follows stable releases. (Any stable version counts as newer than every dev build, so nothing
treats it as a downgrade.)

## How a build is made

`.github/workflows/dev.yml` ("Dev build") runs on every push to `master`:

| Job | What it does |
| --- | --- |
| Plan | The build's number and the line on what changed (`scripts/dev-channel/version.ts`), whether there's anything to do (`state.ts`), and whether the update tests run (`update-tests.ts`, [below](#when-the-update-tests-run)). While publishing is off it stops here. |
| Runtime | `.github/workflows/dev-runtime.yml`: libmpv and FFmpeg for both platforms. Each is reused from an earlier `master` build when its provenance checks out ([The reused runtime](#the-reused-runtime)), and otherwise built from source, with no Actions cache. |
| Attest | Only when a published build built a runtime from source, and after its Build passed: signs the runtime's provenance, for later builds. So only a runtime that the player checks and tests passed with is ever signed. No checkout; it's the only job in the repository that can sign. Nothing waits for it, so publishing isn't delayed. |
| Build | `.github/workflows/build.yml`, shared with stable releases: the AppImage and the Windows setup, with that runtime, tested on clean systems. `stamp.ts` first writes the version into `Cargo.toml` and `Cargo.lock`, in the job's checkout only. The player checks (the player starts with the runtime's libraries and draws frames) are jobs of their own, "The player on Linux" and "The player on Windows", beside the AppImage's and the setup's builds. Those builds check that what they ship carries the same libraries byte for byte. The Linux start check (`start-linux`) then opens the finished AppImage's window on a headless desktop. When the update tests run, the Windows one has two jobs of its own too: "Test builds for the update check (Windows)", beside the setup's build, and then "The in-app update on Windows", on a clean Windows. |
| Tested | Waits for CI on the same commit (`ci-passed.ts`). A merge whose tests fail isn't published. |
| Publish | Signs and publishes (`publish.sh`, below). The only job that reads a secret or can write releases and branches, and only on `master`. |

**Every build** makes the AppImage and the Windows setup, and checks on each system:

- **Linux:** the player starts with the runtime's libraries; on clean Ubuntu 22.04 and 24.04 the
  AppImage answers `--version`, every library resolves, its tools and worker run, and release mode
  holds; on a headless desktop the app's own window is drawn, stays up 12 seconds and closes cleanly
  (the Linux start check).
- **Windows:** the player starts with the runtime's DLLs; on a clean Windows the setup installs, the
  app's window opens and keeps running, and the setup upgrades and uninstalls.

**Only when it's relevant:**

- the in-app update tested end to end, and the test builds it needs, when something that can affect
  updating changed;
- the runtime built from source, when there's no earlier one to reuse.

A failure in any of this fails the build, so nothing is published.

`publish.sh` goes in this order, so what machines read is never half there:

1. If a newer build is already out, it stops: this one is superseded.
2. It writes `dev.json`, the feed for this build, checks it names exactly the files the build jobs
   made, signs it with the dev key and checks the signature against the public key built into the app.
3. It fills a **draft** release `dev-N` with every file, reads every digest back from GitHub, and
   only then publishes it: a pre-release, never "latest".
4. It moves the pointer (the file `latest` on the branch `dev-channel`) to N. This is the moment
   machines see the build.
5. It deletes older `dev-N` releases past the ten newest, only ones this workflow made.

A release has the same files as a stable one: the AppImage, the Windows setup and update zip, the
notices, the LGPL and yt-dlp sources, `SHA256SUMS`, and the signed feed.

**It leaves everything else alone.** `releases/latest`, the stable feed's address, never names a
pre-release. The tag `dev-N` doesn't match the release workflow's `v*.*.*`, and release-please skips
tags without a version like `1.2.3`. The site is built from the latest stable release. Nothing goes to
Sentry: no release is made there, and dev builds carry no DSN, because Sentry would make a release out
of the first report that names one.

**Merges close together** build side by side and may finish in any order. The pointer only moves
forward, by a push that git refuses if someone moved it meanwhile, so a build that finishes after a
newer one publishes nothing. Its number isn't used again. The same goes for a build overtaken by a
merge that changed `.github/workflows/`: GitHub doesn't let a workflow's own token make a release of a
commit whose workflows differ from `master`'s, so it ends as superseded and the later merge's build
carries both changes.

**Cost.** The repository is public, so runners are free. From the merge to the published build:

| The merge | Takes |
| --- | --- |
| An ordinary change | about 20 minutes |
| One that can affect updating | about 26 minutes |
| One that changes the runtime (it's built, and the update tests run) | about 35 minutes |

Worked out from the job times of test builds on 25 December 2026; runners differ by several minutes.
When only the stored runtime is missing or too old, an ordinary change takes about 8 minutes more.

A dev build is compiled with the same Cargo release profile as a stable one. Measured on 25 December
2026 on an RTX 4090 desktop, leaving LTO out would save about a minute and a half of the Windows build
but cost 18% more CPU while scrolling (3.1 to 3.7% of a core), 15 ms more to the first frame (31 to
46 ms) and a 3 to 4% larger program. So only the test builds of the Windows update check, which nobody
installs, do without it.

## When the update tests run

The end-to-end update tests install a build, update it to a later one and break the update in several
ways, on both platforms. They take long, so a dev build runs them only when something that can affect
updating changed. A stable release is not affected: it runs its Windows update test every time.

**Compared with what.** A published build is compared with the **last published** dev build, the one
the pointer names. Not with the last commit: a merge whose build failed, was cancelled or was
superseded would then never be tested. So every change that can affect updating has passed the tests
before a published build carries it. A test build is compared with where its branch left `master`.

**What counts.** Could the change alter finding, downloading, checking, swapping, confirming or undoing
an update, or the files an update must keep (settings, queue, history)? Whether a new version opens at
all isn't left to these tests: every dev build's own window is opened on both systems (on Linux on a
headless desktop, sway: the window is drawn, stays up 12 seconds and closes cleanly; on Windows by the
smoke test), and an update that doesn't start is [undone](#going-back).
`CANNOT_AFFECT_UPDATING` in `scripts/dev-channel/update-tests.ts` lists what can't: docs, the site,
the streamer tools, and code such as most of the app's pages. Everything else runs the tests: the
updater and the setup, the app's start and quit code, settings, the saved queue and history, `Cargo.toml`
and `Cargo.lock`, the build's scripts and workflows. **A new file runs them until it's listed.**
`dev.yml`'s `paths-ignore` for pull requests is the same list, and a test keeps the two equal.

**Unsure means run**: the pointer or the last build can't be read, its commit isn't in the history of
the one being built, git fails, there's no published build yet, or a build run by hand on `master` has
nothing to compare with.

**To run them anyway:**

- Actions › Dev build › Run workflow, on a branch, with **Run the end-to-end update tests even if
  nothing that affects updating changed** ticked;
- or put a line `Update-tests: full` in the merge's message.

A message can only ask for more testing, never for less. The Plan job's summary says whether the tests
run, and why.

## The number

`N` is the number of commits on `master` up to the merge, counting along its first parents:

```sh
git rev-list --count --first-parent <commit>
```

`master` takes squash merges only, so that's one per merge. It comes from the commit alone: running a
workflow again, a failed build or merges close together don't change it, and the same commit always has
the same number. A workflow's run number would count re-runs' siblings, manual runs and pull requests,
and give one commit several numbers. `master` can't be force-pushed (the repository's ruleset); if its
history were ever rewritten, publishing stops when a number is already taken by another commit.

A number can be missing from the releases page: a build that failed or was superseded.

Dev builds are ordered by number (`dev-9` before `dev-10`), and all of them come before any stable
version. `crates/ghost-update/src/version.rs` has the order; semver's own would compare them as text.

## How a machine finds the next one

```text
https://raw.githubusercontent.com/quiet-ghost/ghost-tv/dev-channel/latest                the pointer: the newest build's number
https://github.com/quiet-ghost/ghost-tv/releases/download/dev-35/dev.json                its signed feed
https://github.com/quiet-ghost/ghost-tv/releases/download/dev-35/dev.json.minisig
```

The app reads the pointer (at most 32 bytes, digits only). If it names a newer build than the one
running, it fetches that build's feed, checks the signature, and requires the feed to say channel
`dev` and exactly the version the pointer named. From there it's the stable updater
(`docs/releasing.md`, "How updates work"): the download's size and SHA-256 must match the feed, the
AppImage or the install folder is replaced in place, and the previous version comes back if the new one
doesn't start.

A build knows its channel from its version alone, which is compiled in: `0.0.0-dev-…` is a dev build,
anything else is stable. No setting, file or variable changes it.

## Trust

The dev channel has **its own key pair**, never the stable one's or the tools list's. A build carries
only one channel's keys in its updater, so:

- a dev feed signed by the dev key means nothing to a stable install, and the other way round;
- the channel's name is inside the signed feed, and each channel refuses versions of the other's kind,
  so even one key used for both by mistake wouldn't cross them;
- an older signed feed can't take a machine back: versions only go forward.

The pointer isn't signed. Whoever can write to that branch without the key can only name another signed
build: an older one is ignored, a newer one must exist and verify, a wrong one is refused. At worst
machines stay on the build they have.

The secret key is in the repository's `dev` environment, which only runs for `master`. A plain
repository secret could be read by a workflow on any branch. Pull requests never reach the job that
uses it. **What a leaked dev key allows:** together with write access to the repository's releases and
the pointer, a build of someone else's on machines that follow the dev channel, never on stable ones.

### The reused runtime

Building libmpv and FFmpeg takes about ten minutes, and they rarely change. So a dev build takes them
from an earlier `master` build when it can prove where they came from
(`scripts/dev-channel/runtime-reuse.ts`). Stable releases always build from source.

**Not trusted: where the files are kept.** Any run can upload an artifact of any name, so the name
`runtime-<platform>-x64-<key>` only finds candidates. Neither the Actions cache nor the files' own
`SHA256SUMS` vouches for them.

**Trusted: GitHub's signed statement** (a provenance attestation) of which workflow, at which commit
and ref, made exactly these bytes. A runtime is signed only after its run's Build passed, so one that
builds but doesn't play is never reused. All of this is checked:

| Checked | What it has to be |
| --- | --- |
| The files | exactly the package, its manifest, its sources and `SHA256SUMS`, with matching digests, and each file attested |
| Who signed them | this repository, `dev.yml` on `master`, on a push or a manual run, on a GitHub-hosted runner |
| One build | the same commit C and the same run for all four files |
| The commit | C is an ancestor of the commit being built |
| What decides the runtime | `scripts/runtime`, the runtime's docs and workflows, `dev.yml` (it signs, and says what gets signed) and the reuse scripts are byte for byte the same at C and now, compared in git. So a change to `dev.yml` or `dev-runtime.yml` rebuilds the runtime too |
| Age | signed at most 14 days ago |

**A branch or pull request** can upload artifacts, and a branch can make attestations of its own, but
the certificate then names its own ref, which GitHub writes and the workflow can't choose. Master's
builds refuse it. A branch's test build runs the branch's own copy of these checks, and publishes
nothing.

**14 days**, counted from the signed time: the runtime is rebuilt from source at least that often, so
the build's unpinned packages (dnf, apt) don't go stale, and a source mirror that vanished shows
before a stable release needs it.

**No runtime to reuse, or one refused,** means building from source in the same run. A refusal is a
warning on the run that says why. The sources (the LGPL source offer) and the licences ship from the
same verified set as the libraries.

**To force a rebuild,** delete the stored artifacts, every one with the platform's name:

```sh
gh api --paginate repos/quiet-ghost/ghost-tv/actions/artifacts --jq \
  '.artifacts[] | select(.name | test("^runtime-(linux|windows)-x64-[0-9a-f]{16}$")) | "\(.id) \(.name) \(.created_at)"'
gh api -X DELETE repos/quiet-ghost/ghost-tv/actions/artifacts/<id>
```

Attestations are public records, at GitHub and in Sigstore's transparency log, and stay after the
artifacts are gone. **Still trusted:** GitHub (and Sigstore, which signs), the reviewed history of
`master`, and the build at commit C: its runner, actions and the packages it installed.

## Trying a pull request

Actions › Dev build › Run workflow, on the pull request's branch (a pull request that changes
anything that can affect updating [runs it by itself](#when-the-update-tests-run)). Nothing is
published: the files are the run's `appimage` and `windows` artifacts, kept for 7 days, and the
publishing steps run against a stand-in for GitHub with a throwaway key.

Such a build is `0.0.0-dev-35-test`, where 35 is the number the next merge would get. It counts as
older than `0.0.0-dev-35`, so it can't pass for a channel build or hold a machine back: installed, it
moves to the next channel build by itself. (Until the channel's keys are set, a test build has its
updater off, and says so in Settings.)

## Turning it on

Nothing is published until these are done, in this order. The script needs `gh` signed in as an
administrator of the repository, `minisign` and `openssl`.

1. See what it would do, changing nothing: `scripts/dev-channel/setup.sh --dry-run`
2. `scripts/dev-channel/setup.sh --keep <a new folder> --turn-on`

   It makes two key pairs, the current one and a spare; the environment `dev`, limited to `master`,
   with the current secret key and its passphrase; the variables `GHOST_TV_DEV_PUBKEY` and
   `GHOST_TV_DEV_PUBKEY_SPARE`; and last the switch `GHOST_TV_DEV_PUBLISH`. The spare's secret key
   stays in the folder.
3. Move everything in that folder to the password manager, then delete the folder.
4. Build and publish the current `master`: `gh workflow run dev.yml --ref master`
5. Check the run's summary, the releases page (a pre-release, not "latest") and
   <https://raw.githubusercontent.com/quiet-ghost/ghost-tv/dev-channel/latest>. Then
   [install it](#installing-one).

Optional: a ruleset on the branch `dev-channel` with "Restrict deletions" and "Block force pushes".
Not "Restrict updates" or "Require a pull request": they'd stop the workflow's own push.

## Turning it off, and keys

- **Off:** `gh variable set GHOST_TV_DEV_PUBLISH --body false`. Machines stay on the build they have.
- **A bad build:** revert the change on `master`. The next number has the fix; machines move to it.
- **The current key leaked or was lost:** put the spare's secret key and passphrase in the `dev`
  environment (`DEV_MINISIGN_SECRET_KEY`, `DEV_MINISIGN_PASSWORD`), make a new spare, and set
  `GHOST_TV_DEV_PUBKEY` to the old spare's public key and `GHOST_TV_DEV_PUBKEY_SPARE` to the new one's.
  Machines already trust the spare, so they take the next build, which carries the new pair. Without a
  spare every machine would need a new build installed by hand, which is why there are two.

## When something fails

GitHub can take some seconds to show what was just written to it. The scripts allow for that: a read
that checks a write is tried again for up to 30 seconds before it counts as a failure.

Nothing a machine reads changes until the pointer moves, which is the last step but one.

| Where it stopped | What's left | What to do |
| --- | --- | --- |
| Building, or CI on the merge | nothing | fix it on `master`; the next merge has the next number |
| Signing | nothing | check the secret and the variables, then Re-run failed jobs |
| Filling the draft, or a digest that doesn't read back | a draft `dev-N` | Re-run failed jobs: it fixes the draft |
| After publishing, before the pointer | `dev-N` published, no machine sees it | Re-run failed jobs, or let the next merge pass it |
| Overtaken, by a newer build or a merge that changed the workflows | nothing; the run is green and says so | nothing: the later merge's build has the change |
| Deleting old builds | a warning, a few extra releases | nothing; the next build deletes them |

The runtime alone never stops a build for want of a stored copy:

| What happened | What the build does | What to do |
| --- | --- | --- |
| No runtime to reuse (none yet, its inputs changed, or it's over 14 days old) | builds it from source | nothing |
| A stored runtime was refused, or couldn't be fetched or checked | warns, and builds it from source | read why; if it keeps happening, [delete the artifacts](#the-reused-runtime) |
| A build failed (or was cancelled) after building its own runtime | signs nothing; the next build warns about the unsigned copy and builds from source again | nothing for the runtime; fix what failed |
| The attestation of a runtime built here wasn't made | warns; the build is good and publishing goes on | nothing: the next build refuses the unsigned copy and builds from source again |

## Checking it

- **Rules** (order, channels, keys, replay, broken downloads, offline):
  `cargo test -p ghost-update`, mostly `crates/ghost-update/tests/dev_channel.rs`.
- **Numbers and publishing** (races, re-runs, what's deleted): `scripts/dev-channel/dev-channel.test.ts`,
  part of `npm test`, like the next three.
- **When the update tests run**: `scripts/dev-channel/update-tests.test.ts`.
- **Which runtime is reused** (forged, altered, stale and branch-made ones refused):
  `scripts/dev-channel/runtime-reuse.test.ts`.
- **What the workflows pass each other**, and that stable releases use none of the above:
  `scripts/dev-channel/workflows.test.ts`.
- **The update itself**, in the Build jobs [when it runs](#when-the-update-tests-run), from one dev
  build to a later one over a loopback feed with a throwaway key: `scripts/windows/update-smoke.ts` on Windows and `scripts/appimage/update-smoke.ts`
  on Linux. Each checks the app ends up on the new build with its settings, queue and history intact,
  and that a build that can't start is undone. They use test builds: a shipped build reads no test feed.
  The release workflow runs the Windows one for stable versions too. The Linux update test runs only
  for dev builds, so on Linux a stable pair is tried by hand.
- **Publishing**, in every test build: `scripts/dev-channel/rehearse.ts` runs the real
  `publish.sh` on the run's real files against a stand-in for GitHub.

The Linux check also runs on a desktop, in a session of its own (it needs `sway`), with a run whose
update tests ran:

```sh
gh run download <a Dev build run> -n appimage -n linux-ci -D /tmp/dev-check
chmod +x /tmp/dev-check/appimage/*.AppImage   # artifacts lose it
scripts/appimage/fetch.sh /tmp/dev-check/tools appimagetool appimage-runtime
node scripts/appimage/update-smoke.ts --image /tmp/dev-check/appimage/ghost-tv-*.AppImage \
  --builds /tmp/dev-check/linux-ci --tools /tmp/dev-check/tools --out /tmp/dev-check/out
```