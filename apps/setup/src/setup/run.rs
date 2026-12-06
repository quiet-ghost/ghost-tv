//! The setup's and the uninstaller's steps, with what they say on screen or in the log.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use ghost_tv_setup::cli::{self, Args, Mode};
use ghost_tv_setup::payload::{Payload, Window};
use ghost_tv_setup::place::{self, PlaceError, Target};
use ghost_tv_setup::product::{self, EXE, ICON, NAME, SHORTCUT, UNINSTALLER};
use ghost_tv_setup::question::Question;
use ghost_tv_setup::win::{self, dialog, registry, shell};
use ghost_tv_setup::{paths, remove};

use crate::Exit;

const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Says what happened, and asks: in the log and on stderr always, in a message box unless silent.
/// With `--test-dialogs`, a box waits that long and takes its default instead.
struct Say<'a> {
    args: &'a Args,
}

impl Say<'_> {
    fn log(&self, line: &str) {
        eprintln!("ghost-tv-setup: {line}");
        if let Some(path) = &self.args.log
            && let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path)
        {
            writeln!(f, "[pid {}] {line}", std::process::id()).ok();
        }
    }

    /// A message box, or `default` after `--test-dialogs`' wait.
    fn show(&self, text: &str, default: bool, ask: impl FnOnce(&str) -> bool) -> bool {
        match self.args.test_dialogs {
            Some(secs) => {
                self.log(&format!("dialog (answered {} after {secs} s): {}", if default { "yes" } else { "no" }, text.replace('\n', " ")));
                std::thread::sleep(Duration::from_secs(secs));
                default
            }
            None => ask(text),
        }
    }

    /// A question; with `--test-dialogs`, the answer Enter gives in the real box.
    fn ask(&self, kind: Question, text: &str) -> bool {
        self.show(text, kind.default_answer(), |t| dialog::ask(kind, t))
    }

    fn done(&self, text: &str) {
        self.log(text);
        if !self.args.silent {
            self.show(text, true, |t| {
                dialog::inform(t);
                true
            });
        }
    }

    fn fail(&self, text: &str, exit: Exit) -> Exit {
        self.log(text);
        if !self.args.silent {
            self.show(text, true, |t| {
                dialog::fail(t);
                true
            });
        }
        exit
    }
}

pub fn main() -> Exit {
    let args = match Args::parse(std::env::args_os().skip(1)) {
        Ok(a) => a,
        Err(e) => return Say { args: &Args { silent: true, ..Args::default() } }.fail(&format!("{e}. {}", cli::USAGE), Exit::Usage),
    };
    let say = Say { args: &args };
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(e) => return say.fail(&format!("The setup couldn't find its own file ({e}), so nothing was installed or removed."), Exit::Failed),
    };
    let mut file = match std::fs::File::open(&exe) {
        Ok(file) => file,
        Err(e) => return say.fail(&format!("The setup couldn't read itself ({e}). Nothing was installed or removed."), Exit::Failed),
    };
    match cli::mode(&exe, args.uninstall, &mut file) {
        Mode::Install(p) => install(&say, file, &p),
        Mode::Uninstall => {
            drop(file);
            uninstall(&say, &exe)
        }
        Mode::Damaged(why) => say.fail(&format!("This setup file is damaged: {why}. Nothing was installed or removed. Download the setup again."), Exit::Damaged),
    }
}

fn default_root() -> Option<PathBuf> {
    win::local_app_data().map(|l| product::default_root(&l))
}

fn install(say: &Say, file: std::fs::File, p: &Payload) -> Exit {
    let Some(root) = say.args.dir.clone().or_else(default_root) else {
        return say.fail("Windows didn't say where this account's local app data is, so ghost-tv wasn't installed.", Exit::Failed);
    };
    let target = match place::target(&root, &win::protected_folders()) {
        Ok(target) => target,
        Err(why) => return say.fail(&format!("ghost-tv can't be installed there: {why}. Nothing was changed."), Exit::Failed),
    };
    if target == Target::Install
        && let Some(exit) = foreign_allowed(say, &root, "Installing")
    {
        return exit;
    }
    let previous = registry::installed().filter(|(r, _)| paths::same(r, &root)).map(|(_, v)| v);
    if !say.args.silent {
        let what = match (&previous, target) {
            (Some(v), _) if !v.is_empty() => format!("This replaces ghost-tv {v}; your settings and sign-ins stay."),
            (_, Target::Install) => "This replaces the ghost-tv installed there; your settings and sign-ins stay.".to_owned(),
            _ => "No administrator rights are needed.".to_owned(),
        };
        let text = format!("Install ghost-tv {VERSION} for this Windows account?\n\nIt goes in {}. {what}", root.display());
        if !say.ask(Question::Confirm, &text) {
            say.log("cancelled before anything was written");
            return Exit::Cancelled;
        }
    }
    say.log(&format!("installing ghost-tv {VERSION} into {}", root.display()));
    if let Some(exit) = wait_until_closed(say, &root, "install") {
        return exit;
    }
    let zip = match Window::new(file, p) {
        Ok(zip) => zip,
        Err(e) => return say.fail(&format!("The setup couldn't read itself ({e}). Nothing was installed."), Exit::Failed),
    };
    let placed = match place::install(zip, &root) {
        Ok(placed) => placed,
        Err(PlaceError::Unchanged(why)) => {
            let state = if target == Target::Install { "The installed version is unchanged and still works." } else { "Nothing was installed." };
            return say.fail(&format!("ghost-tv couldn't be installed: {why}. {state} Close any program using files in {} and run the setup again.", root.display()), Exit::Failed);
        }
        Err(PlaceError::Broken(why)) => return say.fail(&format!("ghost-tv couldn't be installed: {why}. Run the setup again to repair it."), Exit::Broken),
    };
    for left in &placed.leftovers {
        say.log(&format!("left {} behind (in use); the next setup or uninstall removes it", left.display()));
    }
    if let Err(e) = register(&root) {
        return say.fail(
            &format!("ghost-tv {VERSION} is in {}, but {e}. The app works; run the setup again to add its Start menu entry and its uninstall entry.", root.display()),
            Exit::Broken,
        );
    }
    say.log(&format!("installed ghost-tv {VERSION} ({})", if placed.replaced { "replaced the previous version" } else { "new install" }));
    let open = say.args.launch || (!say.args.silent && say.ask(Question::Ask, &format!("ghost-tv {VERSION} is installed. It's in the Start menu.\n\nOpen it now?")));
    if open {
        launch(say, &root);
    }
    Exit::Done
}

/// The Start menu shortcut and the uninstall entry.
fn register(root: &Path) -> Result<(), String> {
    let start = shell::start_menu().ok_or("Windows didn't say where the Start menu is")?;
    let home = shell::profile().filter(|p| p.is_dir()).unwrap_or_else(|| root.to_path_buf());
    // Started in the profile, so no process holds the install folder against an update's swap.
    shell::create_shortcut(&start.join(SHORTCUT), &root.join(EXE), &root.join(ICON), &home, "Watch YouTube and Twitch")
        .map_err(|e| format!("couldn't write {e}"))?;
    let date = product::install_date(std::time::SystemTime::now());
    registry::write_entry(root, VERSION, product::size_kb(root), &date).map_err(|e| format!("couldn't write the uninstall entry {e}"))
}

fn launch(say: &Say, root: &Path) {
    let home = shell::profile().filter(|p| p.is_dir()).unwrap_or_else(|| root.to_path_buf());
    match Command::new(root.join(EXE)).current_dir(home).spawn() {
        Ok(child) => say.log(&format!("started ghost-tv (pid {})", child.id())),
        Err(e) => say.log(&format!("couldn't start {} ({e}); start it from the Start menu", root.join(EXE).display())),
    }
}

/// `None` when the install at `root` holds only ghost-tv's files at its top ([`product::foreign`]),
/// or the user chose to remove the others too; else the exit to return. A silent run refuses; a
/// question defaults to No. `doing` is "Installing" or "Uninstalling".
fn foreign_allowed(say: &Say, root: &Path, doing: &str) -> Option<Exit> {
    let foreign = match product::foreign(root) {
        Ok(foreign) if foreign.is_empty() => return None,
        Ok(foreign) => foreign,
        Err(why) => return Some(say.fail(&format!("{doing} stopped: {why}, so it can't tell whether everything in it is ghost-tv's. Nothing was changed."), Exit::Failed)),
    };
    let named = product::some_of(&foreign);
    if say.args.silent {
        say.log(&format!(
            "{doing} stopped: {} holds files that aren't ghost-tv's ({named}), and it would remove everything in the folder. Nothing was changed. Move them out of the folder and run it again.",
            root.display()
        ));
        return Some(Exit::Foreign);
    }
    let text = format!(
        "{} holds files that aren't ghost-tv's: {named}.\n\n{doing} ghost-tv removes everything in this folder, these too. Remove everything in it?\n\nChoose No to change nothing; you can move them out first.",
        root.display()
    );
    if say.ask(Question::Destructive, &text) {
        say.log(&format!("removing files that aren't ghost-tv's from {}, as asked: {named}", root.display()));
        None
    } else {
        say.log("cancelled: files that aren't ghost-tv's are in the folder; nothing was changed");
        Some(Exit::Cancelled)
    }
}

/// `None` once nothing runs from `root`; else the exit to return. Interactive runs may retry.
fn wait_until_closed(say: &Say, root: &Path, doing: &str) -> Option<Exit> {
    loop {
        let running = win::running_under(root);
        if running.is_empty() {
            return None;
        }
        let names: Vec<String> = running.iter().map(|(pid, path)| format!("{} (pid {pid})", Path::new(path).file_name().map_or_else(|| path.clone(), |n| n.to_string_lossy().into_owned()))).collect();
        let text = format!("ghost-tv is running ({}). Close it, then try again; nothing was changed.", names.join(", "));
        if say.args.silent {
            say.log(&format!("{doing} stopped: {text}"));
            return Some(Exit::Running);
        }
        // Unattended, Cancel: Retry, the box's default, would wait for ghost-tv forever.
        if !say.show(&text, false, dialog::retry) {
            say.log(&format!("{doing} cancelled while ghost-tv was running"));
            return Some(Exit::Cancelled);
        }
    }
}

fn uninstall(say: &Say, exe: &Path) -> Exit {
    let named = cli::windows_name(exe).to_string_lossy().eq_ignore_ascii_case(UNINSTALLER);
    let root = say.args.dir.clone().or_else(|| if named { exe.parent().map(Path::to_path_buf) } else { default_root() });
    let Some(root) = root else {
        return say.fail("The uninstaller couldn't tell which folder to remove. Nothing was removed.", Exit::Failed);
    };
    if let Some(why) = remove::refuse(&root, &win::protected_folders()) {
        return say.fail(&format!("{why}. Nothing was removed."), Exit::Failed);
    }
    if let Some(exit) = foreign_allowed(say, &root, "Uninstalling") {
        return exit;
    }
    let data: Vec<PathBuf> = [win::roaming_app_data(), win::local_app_data()].into_iter().flatten().map(|base| base.join(NAME)).collect();
    let mut remove_data = say.args.remove_data;
    if !say.args.silent {
        let text = format!("Remove ghost-tv from this Windows account?\n\nThis removes the folder {} and everything in it, and the Start menu entry.", root.display());
        if !say.ask(Question::Confirm, &text) {
            say.log("cancelled before anything was removed");
            return Exit::Cancelled;
        }
        let question = "Also remove your ghost-tv settings, queue, history, cache and sign-ins?\n\nChoose No to keep them for a later install.";
        remove_data = remove_data || say.ask(Question::Destructive, question);
    }
    if let Some(exit) = wait_until_closed(say, &root, "uninstall") {
        return exit;
    }
    // The uninstaller usually runs from the folder it removes: Windows lets a running program be
    // renamed, not deleted, so it moves itself beside the folder first, and out of it as the
    // working folder.
    if let Some(parent) = root.parent() {
        std::env::set_current_dir(parent).ok();
    }
    let moved = if paths::within(exe, &root) {
        let (name, suffix) = place::UNINSTALLER_COPY;
        let away = place::beside(&root, &format!("{name}{}-0{suffix}", std::process::id()));
        match std::fs::rename(exe, &away) {
            Ok(()) => Some(away),
            Err(e) => return say.fail(&format!("The uninstaller couldn't move itself out of {} ({e}). Nothing was removed.", root.display()), Exit::Failed),
        }
    } else {
        None
    };
    // Only the shortcut that starts this install's ghost-tv, read while its target still exists.
    let link = shell::start_menu().map(|dir| dir.join(SHORTCUT)).filter(|l| shell::shortcut_target(l).is_some_and(|t| paths::same(&t, &root.join(EXE))));
    let removed = match remove::install(&root, moved.as_deref()) {
        Ok(removed) => removed,
        Err(why) => {
            if let Some(away) = &moved {
                std::fs::rename(away, root.join(UNINSTALLER)).ok();
            }
            return say.fail(&format!("{why}. Close ghost-tv and try again."), Exit::Failed);
        }
    };
    let mut left: Vec<String> = removed.left.iter().map(|(p, e)| format!("{} ({e})", p.display())).collect();
    if let Some(link) = link
        && let Err(e) = std::fs::remove_file(&link)
    {
        left.push(format!("{} ({e})", link.display()));
    }
    let entry_ours = registry::installed().is_none_or(|(r, _)| paths::same(&r, &root));
    if entry_ours && let Err(e) = registry::remove_entry() {
        left.push(format!("the uninstall entry {e}"));
    }
    if remove_data {
        let gone = remove::data(&data);
        left.extend(gone.left.iter().map(|(p, e)| format!("{} ({e})", p.display())));
        for target in product::credential_targets() {
            match win::delete_credential(&target) {
                Ok(true) => say.log(&format!("removed the Credential Manager entry {target}")),
                Ok(false) => {}
                Err(e) => left.push(format!("the Credential Manager entry {e}")),
            }
        }
    }
    let kept = if remove_data { "Your settings and sign-ins were removed too." } else { "Your settings and sign-ins are kept for a later install." };
    let exit = if left.is_empty() {
        say.done(&format!("ghost-tv was removed. {kept}"));
        Exit::Done
    } else {
        say.fail(&format!("ghost-tv was removed, but these couldn't be: {}. Delete them by hand. {kept}", left.join("; ")), Exit::Partial)
    };
    // Last, after every message box: the moved copy can only be deleted once this process ends.
    if let Some(away) = &moved
        && let Err(e) = win::delete_after_exit(away)
    {
        say.log(&format!("{} stays behind ({e}); the next setup removes it", away.display()));
    }
    exit
}
