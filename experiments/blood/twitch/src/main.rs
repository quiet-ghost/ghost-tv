//! One-shot Twitch adapter for the Blood provider mode: one JSON command line on stdin, JSON
//! lines on stdout. It is the only process there that holds session tokens, so it never logs.

#![forbid(unsafe_code)]

mod catalog;
mod flow;
#[cfg(test)]
mod tests;
mod transport;
mod vault;
mod wire;

use flow::{Clock, Flow, SystemClock};
use std::io::Write;
use transport::{Https, Transport};
use vault::{SecretTool, Vault};
use wire::{Code, Command, Op, Reply};

fn main() {
    // A panic message could quote a response; the caller only needs the missing reply.
    std::panic::set_hook(Box::new(|_| {}));
    let mut out = std::io::stdout().lock();
    let reply = match Command::read(std::io::stdin().lock()) {
        Ok(command) => {
            let client_id = twitch_core::helix::client_id().map_err(|_| Code::Config);
            let mut vault = SecretTool::from_env();
            execute(
                &command,
                client_id,
                &mut Https::new(),
                &mut vault,
                &mut SystemClock::new(),
                &mut out,
            )
        }
        Err(code) => Reply::Error { code },
    };
    if reply.write(&mut out).is_err() {
        std::process::exit(1);
    }
}

fn execute(
    command: &Command,
    client_id: Result<String, Code>,
    transport: &mut dyn Transport,
    vault: &mut dyn Vault,
    clock: &mut dyn Clock,
    out: &mut dyn Write,
) -> Reply {
    answer(command, client_id, transport, vault, clock, out).unwrap_or_else(|code| Reply::Error { code })
}

fn answer(
    command: &Command,
    client_id: Result<String, Code>,
    transport: &mut dyn Transport,
    vault: &mut dyn Vault,
    clock: &mut dyn Clock,
    out: &mut dyn Write,
) -> Result<Reply, Code> {
    // Signing out must work even with a broken client id override.
    if command.op == Op::Logout {
        vault.delete()?;
        return Ok(Reply::Signedout);
    }
    let client_id = client_id?;
    let mut flow = Flow::new(&client_id, transport, vault, clock);
    if command.op == Op::Login {
        flow.login(out)?;
    } else if !flow.restore()? {
        return Ok(Reply::Signedout);
    }
    let videos = flow.videos(command.op, &command.query)?;
    Ok(Reply::Ready {
        login: flow.handle()?,
        videos,
    })
}
