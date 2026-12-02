//! The JavaScript runtime yt-dlp gets for YouTube's challenges (docs/research/bundled-runtime.md
//! §2). yt-dlp enables only Deno by default, and ghost-tv runs it with `--ignore-config`, so
//! without a runtime passed here the default-clients fallback can't solve the challenges. The
//! fast `visionos` path needs none.
//!
//! The choice, first found wins:
//! 1. `deno` on PATH: the fastest on the fallback (about 2–3.5 s against 5.5–6.7 s).
//! 2. QuickJS-NG (`qjs`): `GHOST_TV_QJS` (development), then the copy the package ships (the
//!    Windows install's `tools\qjs.exe` next to the exe; the AppImage's
//!    `usr/lib/ghost-tv/tools/qjs`), then `qjs` on PATH.
//! 3. None: the fast path still works; videos that need the fallback fail to resolve.

use std::env::consts::EXE_SUFFIX;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Overrides where QuickJS-NG's `qjs` is (development; `scripts/dev` sets it).
pub const QJS_ENV: &str = "GHOST_TV_QJS";

/// The runtime passed to yt-dlp, or why there's none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JsRuntime {
    Deno(PathBuf),
    QuickJs(PathBuf),
    /// Nothing found. `ignored_override`: a `GHOST_TV_QJS` that names no file.
    Missing { ignored_override: Option<PathBuf> },
}

/// What [`JsRuntime::choose`] looks at, so tests can supply it.
struct Probe {
    /// `PATH`'s directories.
    path: Option<OsString>,
    /// `GHOST_TV_QJS`.
    qjs_override: Option<PathBuf>,
    /// The directory the running executable is in.
    exe_dir: Option<PathBuf>,
}

impl JsRuntime {
    /// Looks at this process's PATH, `GHOST_TV_QJS` and install location.
    pub fn find() -> JsRuntime {
        let exe_dir = std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf));
        let probe = Probe { path: std::env::var_os("PATH"), qjs_override: std::env::var_os(QJS_ENV).map(PathBuf::from), exe_dir };
        Self::choose(&probe, Path::is_file)
    }

    fn choose(probe: &Probe, is_file: impl Fn(&Path) -> bool) -> JsRuntime {
        let on_path = |name: &str| -> Option<PathBuf> {
            let file = format!("{name}{EXE_SUFFIX}");
            std::env::split_paths(probe.path.as_ref()?).map(|dir| dir.join(&file)).find(|p| is_file(p))
        };
        if let Some(deno) = on_path("deno") {
            return JsRuntime::Deno(deno);
        }
        let qjs = format!("qjs{EXE_SUFFIX}");
        let bundled = probe.exe_dir.iter().flat_map(|dir| [dir.join("tools").join(&qjs), dir.join("../lib/ghost-tv/tools").join(&qjs)]);
        let found = probe.qjs_override.iter().cloned().chain(bundled).find(|p| is_file(p)).or_else(|| on_path("qjs"));
        match found {
            Some(qjs) => JsRuntime::QuickJs(qjs),
            None => JsRuntime::Missing { ignored_override: probe.qjs_override.clone() },
        }
    }

    /// yt-dlp's `--js-runtimes` arguments for this runtime; none when it's missing.
    pub fn ytdlp_args(&self) -> Vec<String> {
        let runtime = match self {
            JsRuntime::Deno(path) => format!("deno:{}", path.display()),
            JsRuntime::QuickJs(path) => format!("quickjs:{}", path.display()),
            JsRuntime::Missing { .. } => return Vec::new(),
        };
        vec!["--js-runtimes".to_owned(), runtime]
    }

    /// One line for the reports: which runtime, or what's lost without one and how to fix it.
    pub fn describe(&self) -> String {
        match self {
            JsRuntime::Deno(path) => format!("yt-dlp's JavaScript runtime: Deno ({}).", path.display()),
            JsRuntime::QuickJs(path) => format!("yt-dlp's JavaScript runtime: QuickJS-NG ({}).", path.display()),
            JsRuntime::Missing { ignored_override } => {
                let ignored = ignored_override.as_ref().map_or_else(String::new, |p| format!(" {QJS_ENV} ({}) names no file.", p.display()));
                format!(
                    "No JavaScript runtime for yt-dlp: neither deno nor QuickJS-NG's qjs was found.{ignored} Videos still resolve \
                     through the fast client, but ones that need yt-dlp's default clients (bot checks, age-gated, some live \
                     streams) will fail. Install deno, or set {QJS_ENV} to a qjs binary."
                )
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    /// `p` with the platform's executable suffix (`.exe` on Windows).
    fn exe(p: &str) -> PathBuf {
        PathBuf::from(format!("{p}{EXE_SUFFIX}"))
    }

    fn probe(qjs_override: Option<&str>) -> Probe {
        Probe {
            path: Some(std::env::join_paths(["/usr/bin", "/opt/deno"]).unwrap()),
            qjs_override: qjs_override.map(PathBuf::from),
            exe_dir: Some(PathBuf::from("/app/bin")),
        }
    }

    /// The choice when exactly `files` exist.
    fn choose(probe: &Probe, files: &[PathBuf]) -> JsRuntime {
        let files: HashSet<PathBuf> = files.iter().cloned().collect();
        JsRuntime::choose(probe, |p| files.contains(p))
    }

    #[test]
    fn deno_on_path_wins_over_every_qjs() {
        let r = choose(&probe(Some("/dev/qjs")), &[exe("/opt/deno/deno"), exe("/usr/bin/qjs"), PathBuf::from("/dev/qjs"), exe("/app/bin/tools/qjs")]);
        assert_eq!(r, JsRuntime::Deno(exe("/opt/deno/deno")));
        assert_eq!(r.ytdlp_args(), ["--js-runtimes".to_owned(), format!("deno:{}", exe("/opt/deno/deno").display())]);
        assert!(r.describe().contains("Deno"));
    }

    #[test]
    fn without_deno_the_override_comes_first() {
        let r = choose(&probe(Some("/dev/qjs")), &[PathBuf::from("/dev/qjs"), exe("/app/bin/tools/qjs"), exe("/usr/bin/qjs")]);
        assert_eq!(r, JsRuntime::QuickJs(PathBuf::from("/dev/qjs")));
        assert_eq!(r.ytdlp_args(), ["--js-runtimes", "quickjs:/dev/qjs"]);
        assert!(r.describe().contains("QuickJS-NG (/dev/qjs)"));
    }

    #[test]
    fn without_deno_or_override_the_bundled_qjs_then_path() {
        let windows_install = choose(&probe(None), &[exe("/app/bin/tools/qjs"), exe("/usr/bin/qjs")]);
        assert_eq!(windows_install, JsRuntime::QuickJs(exe("/app/bin/tools/qjs")));
        let appimage = choose(&probe(None), &[exe("/app/bin/../lib/ghost-tv/tools/qjs"), exe("/usr/bin/qjs")]);
        assert_eq!(appimage, JsRuntime::QuickJs(exe("/app/bin/../lib/ghost-tv/tools/qjs")));
        let on_path = choose(&probe(None), &[exe("/usr/bin/qjs")]);
        assert_eq!(on_path, JsRuntime::QuickJs(exe("/usr/bin/qjs")));
    }

    #[test]
    fn a_missing_override_falls_through_and_is_named_when_nothing_is_found() {
        let p = probe(Some("/nowhere/qjs"));
        assert_eq!(choose(&p, &[exe("/app/bin/tools/qjs")]), JsRuntime::QuickJs(exe("/app/bin/tools/qjs")));
        let none = choose(&p, &[]);
        assert_eq!(none, JsRuntime::Missing { ignored_override: Some(PathBuf::from("/nowhere/qjs")) });
        assert!(none.ytdlp_args().is_empty(), "no runtime: yt-dlp runs with its defaults");
        assert!(none.describe().contains("GHOST_TV_QJS (/nowhere/qjs) names no file"));
    }

    #[test]
    fn nothing_found_passes_nothing_and_says_what_fails() {
        let none = choose(&probe(None), &[exe("/usr/bin/node")]);
        assert_eq!(none, JsRuntime::Missing { ignored_override: None });
        assert!(none.ytdlp_args().is_empty());
        let text = none.describe();
        assert!(text.contains("fast client") && text.contains("Install deno") && !text.contains("names no file"), "{text}");
    }
}
