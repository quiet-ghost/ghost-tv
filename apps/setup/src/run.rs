//! The setup's and the uninstaller's steps, with what they say on screen or in the log.

use std::ffi::OsString;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use ghost_tv_setup::payload::{self, PayloadError, Window};
use ghost_tv_setup::place::{self, PlaceError};
use ghost_tv_setup::product::{self, EXE, ICON, NAME, SHORTCUT, UNINSTALLER};
use ghost_tv_setup::remove;
use ghost_tv_setup::win::{self, dialog, registry, shell};

use crate::Exit;

const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Default)]
struct Args {
    uninstall: bool,
    silent: bool,
    launch: bool,
    remove_data: bool,
    dir: Option<PathBuf>,
    log: Option<PathBuf>,
}

impl Args {
    fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Args, String> {
        let mut a = Args::default();
        let mut it = args.into_iter();
        while let Some(arg) = it.next() {
            match arg.to_string_lossy().as_ref() {
                "--uninstall" => a.uninstall = true,
                "--silent" | "/S" => a.silent = true,
                "--launch" => a.launch = true,
                "--remove-data" => a.remove_data = true,
                "--dir" => a.dir = Some(it.next().map(PathBuf::from).ok_or("--dir needs a folder")?),
                "--log" => a.log = Some(it.next().map(PathBuf::from).ok_or("--log needs a file")?),
                other => return Err(format!("unknown argument {other:?}")),
            }
        }
        Ok(a)
    }
}

/// Says what happened: in the log and on stderr always, in a message box unless silent.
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

    fn done(&self, text: &str) {
        self.log(text);
        if !self.args.silent {
            dialog::inform(text);
        }
    }

    fn fail(&self, text: &str, exit: Exit) -> Exit {
        self.log(text);
        if !self.args.silent {
            dialog::fail(text);
        }
        exit
    }
}

pub fn main() -> Exit {
    let args = match Args::parse(std::env::args_os().skip(1)) {
        Ok(a) => a,
        Err(e) => {
            let usage = format!("{e}. Usage: ghost-tv-setup.exe [--silent] [--launch] [--dir <folder>] [--log <file>], or with --uninstall [--remove-data].");
            return Say { args: &Args { silent: true, ..Args::default() } }.fail(&usage, Exit::Usage);
        }
    };
    let say = Say { args: &args };
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(e) => return say.fail(&format!("The setup couldn't find its own file ({e}), so nothing was installed or removed."), Exit::Failed),
    };
    let found = std::fs::File::open(&exe).map_err(PayloadError::Io).and_then(|mut f| payload::locate(&mut f).map(|p| p.map(|p| (f, p))));
    match found {
        Err(e) => say.fail(&format!("{e}. Nothing was installed. Download the setup again."), Exit::Damaged),
        Ok(None) => uninstall(&say, &exe),
        Ok(Some(_)) if args.uninstall => uninstall(&say, &exe),
        Ok(Some((file, p))) => install(&say, file, &p),
    }
}

fn local_app_data() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from).filter(|p| p.is_absolute())
}

fn install(say: &Say, mut file: std::fs::File, p: &payload::Payload) -> Exit {
    let Some(root) = say.args.dir.clone().or_else(|| local_app_data().map(|l| product::default_root(&l))) else {
        return say.fail("Windows didn't say where this account's local app data is (%LOCALAPPDATA%), so ghost-tv wasn't installed.", Exit::Failed);
    };
    let previous = registry::installed().filter(|(r, _)| same(r, &root)).map(|(_, v)| v);
    if !say.args.silent {
        let what = match &previous {
            Some(v) if !v.is_empty() => format!("This replaces ghost-tv {v}; your settings and sign-ins stay."),
            _ => "No administrator rights are needed.".to_owned(),
        };
        if !dialog::confirm(&format!("Install ghost-tv {VERSION} for this Windows account?\n\nIt goes in {}. {what}", root.display())) {
            say.log("cancelled before anything was written");
            return Exit::Cancelled;
        }
    }
    say.log(&format!("installing ghost-tv {VERSION} into {}", root.display()));
    if let Err(e) = payload::verify(&mut file, p) {
        return say.fail(&format!("{e}. Nothing was installed; download the setup again."), Exit::Damaged);
    }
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
            let state = if previous.is_some() { "The installed version is unchanged and still works." } else { "Nothing was installed." };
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
    if say.args.launch || (!say.args.silent && dialog::ask(&format!("ghost-tv {VERSION} is installed. It's in the Start menu.\n\nOpen it now?"))) {
        launch(say, &root);
    }
    Exit::Done
}

/// The Start menu shortcut and the uninstall entry.
fn register(root: &Path) -> Result<(), String> {
    let start = shell::start_menu().ok_or("Windows didn't say where the Start menu is")?;
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from).filter(|p| p.is_dir()).unwrap_or_else(|| root.to_path_buf());
    // Started in the profile, so no process holds the install folder against an update's swap.
    shell::create_shortcut(&start.join(SHORTCUT), &root.join(EXE), &root.join(ICON), &home, "Watch YouTube and Twitch")
        .map_err(|e| format!("couldn't write {e}"))?;
    registry::write_entry(root, VERSION, product::size_kb(root)).map_err(|e| format!("couldn't write the uninstall entry {e}"))
}

fn launch(say: &Say, root: &Path) {
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from).filter(|p| p.is_dir()).unwrap_or_else(|| root.to_path_buf());
    // Windows marks a setup's environment for its compatibility assistant; the app shouldn't run under it.
    match Command::new(root.join(EXE)).current_dir(home).env_remove("__COMPAT_LAYER").spawn() {
        Ok(child) => say.log(&format!("started ghost-tv (pid {})", child.id())),
        Err(e) => say.log(&format!("couldn't start {} ({e}); start it from the Start menu", root.join(EXE).display())),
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
        if !dialog::retry(&text) {
            say.log(&format!("{doing} cancelled while ghost-tv was running"));
            return Some(Exit::Cancelled);
        }
    }
}

fn same(a: &Path, b: &Path) -> bool {
    let n = |p: &Path| p.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase();
    n(a) == n(b)
}

fn uninstall(say: &Say, exe: &Path) -> Exit {
    let root = say.args.dir.clone().or_else(|| exe.parent().map(Path::to_path_buf));
    let Some(root) = root else {
        return say.fail("The uninstaller couldn't tell which folder to remove. Nothing was removed.", Exit::Failed);
    };
    let roaming = std::env::var_os("APPDATA").map(PathBuf::from).filter(|p| p.is_absolute());
    let local = local_app_data();
    let data: Vec<PathBuf> = [roaming.as_ref(), local.as_ref()].into_iter().flatten().map(|base| base.join(NAME)).collect();
    let profile = std::env::var_os("USERPROFILE").map(PathBuf::from);
    let protected: Vec<PathBuf> = data.iter().cloned().chain(roaming.clone()).chain(local.clone()).chain(local.as_ref().map(|l| l.join("Programs"))).chain(profile).collect();
    if let Some(why) = remove::refuse(&root, &protected) {
        return say.fail(&format!("{why}. Nothing was removed."), Exit::Failed);
    }
    let mut remove_data = say.args.remove_data;
    if !say.args.silent {
        if !dialog::confirm(&format!("Remove ghost-tv from this Windows account?\n\nThis removes {} and its Start menu entry.", root.display())) {
            say.log("cancelled before anything was removed");
            return Exit::Cancelled;
        }
        remove_data = remove_data
            || dialog::ask("Also remove your ghost-tv settings, queue, history, cache and sign-ins?\n\nChoose No to keep them for a later install.");
    }
    if let Some(exit) = wait_until_closed(say, &root, "uninstall") {
        return exit;
    }
    // The uninstaller usually runs from the folder it removes: Windows lets a running program be
    // renamed, not deleted, so it moves itself beside the folder first, and out of it as the
    // working folder.
    let parent = root.parent().map(Path::to_path_buf);
    if let Some(parent) = &parent {
        std::env::set_current_dir(parent).ok();
    }
    let moved = if exe.starts_with(&root) {
        let away = place::beside(&root, &format!("uninstaller-{}.exe", std::process::id()));
        match std::fs::rename(exe, &away) {
            Ok(()) => Some(away),
            Err(e) => return say.fail(&format!("The uninstaller couldn't move itself out of {} ({e}). Nothing was removed.", root.display()), Exit::Failed),
        }
    } else {
        None
    };
    // Only the shortcut that starts this install's ghost-tv, read while its target still exists.
    let link = shell::start_menu().map(|dir| dir.join(SHORTCUT)).filter(|l| shell::shortcut_target(l).is_some_and(|t| same(&t, &root.join(EXE))));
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
    let entry_ours = registry::installed().is_none_or(|(r, _)| same(&r, &root));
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
    if let Some(away) = &moved {
        delete_after_exit(away);
    }
    let kept = if remove_data { "Your settings and sign-ins were removed too." } else { "Your settings and sign-ins are kept for a later install." };
    if left.is_empty() {
        say.done(&format!("ghost-tv was removed. {kept}"));
        Exit::Done
    } else {
        say.fail(&format!("ghost-tv was removed, but these couldn't be: {}. Delete them by hand. {kept}", left.join("; ")), Exit::Partial)
    }
}

/// The moved uninstaller can't delete itself while it runs: a hidden `cmd` does once it has exited.
fn delete_after_exit(file: &Path) {
    use std::os::windows::process::CommandExt as _;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let system = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from).join("System32");
    let line = format!("/d /c ping -n 3 127.0.0.1 >nul & del /f /q \"{}\"", file.display());
    Command::new(system.join("cmd.exe")).raw_arg(line).current_dir(&system).creation_flags(CREATE_NO_WINDOW).spawn().ok();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Args, String> {
        Args::parse(args.iter().map(OsString::from))
    }

    #[test]
    fn arguments() {
        let a = parse(&["/S", "--dir", r"C:\x", "--log", "l.txt"]).unwrap();
        assert!(a.silent && !a.uninstall && a.dir == Some(PathBuf::from(r"C:\x")) && a.log == Some(PathBuf::from("l.txt")));
        let u = parse(&["--uninstall", "--silent", "--remove-data"]).unwrap();
        assert!(u.uninstall && u.silent && u.remove_data);
        assert!(parse(&["--dir"]).is_err());
        assert!(parse(&["--surprise"]).is_err());
    }

    #[test]
    fn paths_compare_as_windows_does() {
        assert!(same(Path::new(r"C:\Users\A\AppData\Local\Programs\ghost-tv\"), Path::new("c:/users/a/appdata/local/programs/ghost-tv")));
        assert!(!same(Path::new(r"C:\a\ghost-tv"), Path::new(r"C:\a\ghost-tv2")));
    }
}
