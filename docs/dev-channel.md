# The development channel

Every merge to `master` makes a build of ghost-tv that anyone can install and that keeps itself up to
date: `0.0.0-dev-34`, then `0.0.0-dev-35`, and so on. It's how changes are tried on real machines
between stable releases. Stable releases (`docs/releasing.md`) are separate: their own version
numbers, address and keys.

- [Installing one](#installing-one)
- [Going back](#going-back)
- [Moving to stable](#moving-to-stable)
- [How a build is made](#how-a-build-is-made)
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
| Plan | The build's number and the line on what changed (`scripts/dev-channel/version.ts`), and whether there's anything to do (`state.ts`). While publishing is off it stops here. |
| Build | `.github/workflows/build.yml`, the same jobs as a stable release: the AppImage and the Windows setup, built with the runtime made from source (no Actions cache), tested on clean systems, and the in-app update tested end to end on both ([Checking it](#checking-it)). `stamp.ts` first writes the version into `Cargo.toml` and `Cargo.lock`, in the job's checkout only. |
| Tested | Waits for CI on the same commit (`ci-passed.ts`). A merge whose tests fail isn't published. |
| Publish | Signs and publishes (`publish.sh`, below). The only job with write access or a secret, and only on `master`. |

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

**Cost.** The repository is public, so runners are free. A test build took 37 minutes from start to
end (2026-12-25), most of it the Windows build and its tests; a published one also makes the media
runtime from source, about 10 minutes more.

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

## Trying a pull request

Actions › Dev build › Run workflow, on the pull request's branch (a pull request that changes the
channel's own files also runs it). Nothing is published: the files are the run's `appimage` and
`windows` artifacts, kept for 7 days, and the publishing steps run against a stand-in for GitHub with a
throwaway key.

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

## Checking it

- **Rules** (order, channels, keys, replay, broken downloads, offline):
  `cargo test -p ghost-update`, mostly `crates/ghost-update/tests/dev_channel.rs`.
- **Numbers and publishing** (races, re-runs, what's deleted): `scripts/dev-channel/dev-channel.test.ts`,
  part of `npm test`.
- **The update itself**, in the Build jobs, from one dev build to a later one over a loopback feed with
  a throwaway key: `scripts/windows/update-smoke.ts` on Windows and `scripts/appimage/update-smoke.ts`
  on Linux. Each checks the app ends up on the new build with its settings, queue and history intact,
  and that a build that can't start is undone. They use test builds: a shipped build reads no test feed.
  CI runs the Windows one for stable versions too, the Linux one only for dev builds; it takes a stable
  pair by hand.
- **Publishing**, on every pull request that touches it: `scripts/dev-channel/rehearse.ts` runs the real
  `publish.sh` on the run's real files against a stand-in for GitHub.

The Linux check also runs on a desktop, in a session of its own (it needs `sway`):

```sh
gh run download <a Dev build run> -n appimage -n linux-ci -D /tmp/dev-check
chmod +x /tmp/dev-check/appimage/*.AppImage   # artifacts lose it
scripts/appimage/fetch.sh /tmp/dev-check/tools appimagetool appimage-runtime
node scripts/appimage/update-smoke.ts --image /tmp/dev-check/appimage/ghost-tv-*.AppImage \
  --builds /tmp/dev-check/linux-ci --tools /tmp/dev-check/tools --out /tmp/dev-check/out
```