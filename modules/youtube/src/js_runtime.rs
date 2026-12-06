//! The JavaScript runtime yt-dlp gets for YouTube's challenges (docs/research/bundled-runtime.md
//! §2). yt-dlp enables only Deno by default, and ghost-tv runs it with `--ignore-config`, so
//! without a runtime passed here the default-clients fallback can't solve the challenges. The
//! fast `visionos` path needs none.
//!
//! The choice, first found wins:
//! 1. `deno` on PATH: the fastest on the fallback (about 2–3.5 s against 5.5–6.7 s).
//! 2. QuickJS-NG (`qjs`): `GHOST_TV_QJS` (development), then the one the package ships (the Windows install's `tools\qjs.exe` next to the exe; the AppImage's
//!    `usr/lib/ghost-tv/tools/qjs`), then `qjs` on PATH (`ghost_sys::tools`).
//! 3. None: the fast path still works; videos that need the fallback fail to resolve.

use ghost_sys::tools::{Probe, Tool};
use std::path::{Path, PathBuf};

/// Overrides where QuickJS-NG's `qjs` is (development; `scripts/dev` sets it).
pub const QJS_ENV: &str = Tool::Qjs.env();

/// The runtime passed to yt-dlp, or why there's none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JsRuntime {
    Deno(PathBuf),
    QuickJs(PathBuf),
    /// Nothing found. `ignored_override`: a `GHOST_TV_QJS` that names no file.
    Missing { ignored_override: Option<PathBuf> },
}

impl JsRuntime {
    /// Looks at this process's PATH, `GHOST_TV_QJS` and install location.
    pub fn find() -> JsRuntime {
        Self::choose(&Probe::of_process(Tool::Qjs), Path::is_file)
    }

    /// `probe` is QuickJS-NG's. Unlike the other tools, an override that names no file is
    /// passed over (and reported), so a stale variable doesn't cost the runtime.
    fn choose(probe: &Probe, is_file: impl Fn(&Path) -> bool) -> JsRuntime {
        if let Some(deno) = probe.on_path("deno", &is_file) {
            return JsRuntime::Deno(deno);
        }
        let found = probe
            .overridden
            .clone()
            .filter(|p| is_file(p))
            .or_else(|| probe.shipped.clone().filter(|p| is_file(p)))
            .or_else(|| probe.installed(Tool::Qjs, &is_file))
            .or_else(|| probe.on_path(Tool::Qjs.name(), &is_file));
        match found {
            Some(qjs) => JsRuntime::QuickJs(qjs),
            None => JsRuntime::Missing { ignored_override: probe.overridden.clone() },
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
    use std::env::consts::EXE_SUFFIX;

    /// `p` with the platform's executable suffix (`.exe` on Windows).
    fn exe(p: &str) -> PathBuf {
        PathBuf::from(format!("{p}{EXE_SUFFIX}"))
    }

    /// `p` as an absolute path on this system (Windows wants a drive): PATH lookups skip others.
    fn abs(p: &str) -> String {
        if cfg!(windows) { format!("C:{p}") } else { p.to_owned() }
    }

    fn probe(qjs_override: Option<&str>) -> Probe {
        Probe {
            overridden: qjs_override.map(PathBuf::from),
            shipped: None,
            managed: Some(PathBuf::from("/data/tools")),
            exe_dir: Some(PathBuf::from("/app/bin")),
            path: Some(std::env::join_paths([abs("/usr/bin"), abs("/opt/deno")]).unwrap()),
            suffix: EXE_SUFFIX,
        }
    }

    /// The choice when exactly `files` exist.
    fn choose(probe: &Probe, files: &[PathBuf]) -> JsRuntime {
        let files: HashSet<PathBuf> = files.iter().cloned().collect();
        JsRuntime::choose(probe, |p| files.contains(p))
    }

    #[test]
    fn deno_on_path_wins_over_every_qjs() {
        let r = choose(&probe(Some("/dev/qjs")), &[exe(&abs("/opt/deno/deno")), exe(&abs("/usr/bin/qjs")), PathBuf::from("/dev/qjs"), exe("/app/bin/tools/qjs")]);
        assert_eq!(r, JsRuntime::Deno(exe(&abs("/opt/deno/deno"))));
        // As the lookup joins it: the directory from PATH, then the file.
        let joined = Path::new(&abs("/opt/deno")).join(exe("deno"));
        assert_eq!(r.ytdlp_args(), ["--js-runtimes".to_owned(), format!("deno:{}", joined.display())]);
        assert!(r.describe().contains("Deno"));
    }

    #[test]
    fn without_deno_the_override_comes_first() {
        let r = choose(&probe(Some("/dev/qjs")), &[PathBuf::from("/dev/qjs"), exe("/app/bin/tools/qjs"), exe(&abs("/usr/bin/qjs"))]);
        assert_eq!(r, JsRuntime::QuickJs(PathBuf::from("/dev/qjs")));
        assert_eq!(r.ytdlp_args(), ["--js-runtimes", "quickjs:/dev/qjs"]);
        assert!(r.describe().contains("QuickJS-NG (/dev/qjs)"));
    }

    #[test]
    fn without_deno_or_override_the_bundled_qjs_then_path() {
        let managed = choose(&probe(None), &[exe("/data/tools/qjs"), exe("/app/bin/tools/qjs")]);
        assert_eq!(managed, JsRuntime::QuickJs(exe("/app/bin/tools/qjs")), "QuickJS-NG changes only with app releases: a file in the managed folder isn't used");
        let windows_install = choose(&probe(None), &[exe("/app/bin/tools/qjs"), exe(&abs("/usr/bin/qjs"))]);
        assert_eq!(windows_install, JsRuntime::QuickJs(exe("/app/bin/tools/qjs")));
        let appimage = choose(&probe(None), &[exe("/app/bin/../lib/ghost-tv/tools/qjs"), exe(&abs("/usr/bin/qjs"))]);
        assert_eq!(appimage, JsRuntime::QuickJs(exe("/app/bin/../lib/ghost-tv/tools/qjs")));
        let on_path = choose(&probe(None), &[exe(&abs("/usr/bin/qjs"))]);
        assert_eq!(on_path, JsRuntime::QuickJs(exe(&abs("/usr/bin/qjs"))));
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
        let none = choose(&probe(None), &[exe(&abs("/usr/bin/node"))]);
        assert_eq!(none, JsRuntime::Missing { ignored_override: None });
        assert!(none.ytdlp_args().is_empty());
        let text = none.describe();
        assert!(text.contains("fast client") && text.contains("Install deno") && !text.contains("names no file"), "{text}");
    }
}
