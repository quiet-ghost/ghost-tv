# ghost-tv

Guidance for anyone, human or agent, changing this repository. Product and build details live in
`README.md` and `docs/development.md`; the streamer tools have their own notes in
`docs/stream/AGENTS.md`.

## Comments

- Keep comments short. Explain **why** something is done, a constraint, or a non-obvious
  consequence; don't restate what the code already says.
- No issue or ticket IDs in code (`DEV-123`, Linear links, PR numbers). They belong in commit
  messages and pull requests, and mean nothing to readers outside the tracker.
- No history in comments ("ported from …", "used to …", "changed because …"). Git keeps history.
  The one exception is a required licence or attribution note for copied code.
- Module and item docs: a few lines on what it is and how to use it. Design notes longer than
  that go in `docs/`.
- Don't leave commented-out code.

## Changes

- Small, focused pull requests to `master`; conventional titles (`feat:`, `fix:`, `docs:`,
  `ci:`, `chore:`, with a scope where useful, e.g. `feat(settings):`). Streamer-tools work uses
  the `stream` scope, which the viewer release notes leave out.
- Before opening a pull request: `cargo clippy --workspace --all-targets --locked -- -D warnings`,
  `cargo test --workspace --locked`, `npm run guardrails` and `npm run lint`. UI changes also run
  `scripts/snap-diff` against `master`.
- Errors are values with useful messages: what failed, what still works, what to do next.
- Never commit secrets, personal data, or media that isn't needed by the README or the site.
