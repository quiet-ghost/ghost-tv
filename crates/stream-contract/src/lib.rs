//! Wire types for the ghost-stream service, generated from the Zod schemas (the source of truth) by way of
//! `crates/stream-contract/schema/contract.json`. Regenerate with `bun run contract:generate`; never edit by hand.

#![forbid(unsafe_code)]
// typify emits shared default helpers (such as `default_i64`) even where a type's own default function is used instead,
// and unwraps the patterns it compiles (each is a literal the build checked).
#![allow(
    clippy::all,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::pedantic,
    dead_code,
    missing_docs,
    unreachable_pub
)]

include!(concat!(env!("OUT_DIR"), "/contract.rs"));
