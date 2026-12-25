//! Keeps a graphics driver that crashes or hangs in native code from breaking start after start:
//! a small marker counts the starts native video didn't survive, and enough of them turn it off.
//! The marker is `<build> <starts> <shows>`: runs that ended in a row before both native had started
//! and the window's GPU had drawn, and while the first video was going to the window's surface.

use ghost_player::Moment;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

const MARKER: &str = "native-video-start";
/// Not one: a single kill or power cut at that moment must change nothing.
const BAD: u32 = 2;
/// `shows` of a window that Vulkan drew in software: more than bad runs can count to.
const SOFTWARE: u32 = 3;

/// This run's, once native video is in use.
static GUARD: Mutex<Option<Guard>> = Mutex::new(None);

/// Counts this start. False: don't use native video.
pub fn arm(explicit: bool) -> bool {
    let dir = ghost_sys::dirs::state();
    // Creating the folder first would stop the one under the old name from moving over.
    if !dir.exists() && dir.with_file_name("streamlink-yt").is_dir() {
        return true;
    }
    let build = build(env!("CARGO_PKG_VERSION"), crate::channel());
    let Some(guard) = Guard::begin(dir, build, explicit, crate::shell::update::on_trial()) else { return false };
    *lock() = Some(guard);
    true
}

/// What [`arm`] refused for was Vulkan running in software, not a start that ended badly.
pub fn stopped_by_software() -> bool {
    std::fs::read_to_string(ghost_sys::dirs::state().join(MARKER)).is_ok_and(|text| is_software(&text))
}

/// Forgets the starts that ended badly, so the next one may use native video again. Not while this run's own start
/// is counted.
pub fn forget() {
    if lock().is_none() {
        std::fs::remove_file(ghost_sys::dirs::state().join(MARKER)).ok();
    }
}

/// What the native backend says happened.
pub fn tell(moment: Moment) {
    with(|guard| guard.tell(moment));
}

/// The renderer started, or didn't. The start counts until the window has drawn too. Cheap to call again.
pub fn started() {
    with(Guard::started);
}

/// The app is closing normally, so nothing still under way ended it. Cheap to call again.
pub fn closing() {
    with(Guard::closing);
}

fn lock() -> MutexGuard<'static, Option<Guard>> {
    GUARD.lock().unwrap_or_else(PoisonError::into_inner)
}

fn with(f: impl FnOnce(&mut Guard)) {
    if let Some(guard) = lock().as_mut() {
        f(guard);
    }
}

/// A development build and an installed one don't count for each other.
fn build(version: &str, channel: Option<&str>) -> String {
    match channel {
        Some(channel) => format!("{version}-{}", channel.replace(char::is_whitespace, "-")),
        None => version.to_owned(),
    }
}

/// This run's start, in the marker's count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Starting {
    Counted,
    /// The renderer has started; the window's GPU hasn't drawn yet.
    Rendering,
    /// The window's GPU has drawn; the renderer hasn't started yet.
    Drawn,
    Done,
    /// Stays counted however the run ends.
    Hung,
}

/// The marker in `dir`, and where this run is. Nothing here fails: a file that can't be read counts
/// as zeros, and one that can't be written leaves native video unguarded.
struct Guard {
    dir: PathBuf,
    build: String,
    starts: u32,
    /// `starts` with this run in it, for a hang told after the start counted as done.
    counted: u32,
    shows: u32,
    starting: Starting,
    showing: bool,
    /// `shows` stays at the limit, so later starts open an opaque window, which costs far less
    /// CPU with a software driver.
    software: bool,
}

impl Guard {
    /// Counts this start. `None`: too many ended badly, so don't use native video (never for an
    /// explicit ask, which starts the counts over). The marker is then left as it is.
    fn begin(dir: PathBuf, build: String, explicit: bool, trial: bool) -> Option<Self> {
        let text = std::fs::read_to_string(dir.join(MARKER)).unwrap_or_default();
        let (of, starts, shows) = parse(&text).unwrap_or_default();
        // The updater takes back and refuses a version that didn't start cleanly on trial, so a
        // driver that crashes here would get every update refused: one bad run of any build is enough.
        let limit = if trial { 1 } else { BAD };
        if !explicit && (trial || of == build) && starts.max(shows) >= limit {
            return None;
        }
        let (starts, shows) = if !explicit && of == build { (starts, shows) } else { (0, 0) };
        let counted = starts + 1;
        let guard = Self { dir, build, starts: counted, counted, shows, starting: Starting::Counted, showing: false, software: false };
        guard.write();
        Some(guard)
    }

    fn tell(&mut self, moment: Moment) {
        match moment {
            Moment::FirstShow => {
                if !self.showing && !self.software {
                    self.showing = true;
                    self.shows = self.shows.saturating_add(1);
                    self.write();
                }
            }
            Moment::Shown => {
                self.showing = false;
                if self.shows > 0 && !self.software {
                    self.shows = 0;
                    self.write();
                }
            }
            Moment::Hung => {
                self.starting = Starting::Hung;
                if self.starts != self.counted {
                    self.starts = self.counted;
                    self.write();
                }
            }
            Moment::Software => {
                if !self.software {
                    self.software = true;
                    self.showing = false;
                    self.shows = SOFTWARE;
                    self.write();
                }
            }
            Moment::Drew => match self.starting {
                Starting::Counted => self.starting = Starting::Drawn,
                Starting::Rendering => self.done(),
                Starting::Drawn | Starting::Done | Starting::Hung => {}
            },
            Moment::Started => self.started(),
        }
    }

    fn started(&mut self) {
        match self.starting {
            Starting::Counted => self.starting = Starting::Rendering,
            Starting::Drawn => self.done(),
            Starting::Rendering | Starting::Done | Starting::Hung => {}
        }
    }

    /// This start did no harm.
    fn done(&mut self) {
        self.starting = Starting::Done;
        self.starts = 0;
        self.write();
    }

    fn closing(&mut self) {
        if !matches!(self.starting, Starting::Done | Starting::Hung) {
            self.done();
        }
        if self.showing && self.starting != Starting::Hung {
            self.tell(Moment::Shown);
        }
    }

    fn write(&self) {
        let path = self.dir.join(MARKER);
        if self.starts == 0 && self.shows == 0 {
            std::fs::remove_file(path).ok();
            return;
        }
        let text = format!("{} {} {}\n", self.build, self.starts, self.shows);
        std::fs::create_dir_all(&self.dir).and_then(|()| ghost_sys::managed::write_atomic(&path, &text)).ok();
    }
}

fn is_software(marker: &str) -> bool {
    parse(marker).is_some_and(|(_, _, shows)| shows == SOFTWARE)
}

/// The marker's build and counts.
fn parse(text: &str) -> Option<(&str, u32, u32)> {
    let mut words = text.split_whitespace();
    let read = (words.next()?, words.next()?.parse().ok()?, words.next()?.parse().ok()?);
    words.next().is_none().then_some(read)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder for one test, not yet created, and removed afterwards.
    struct Temp(PathBuf);

    impl Temp {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("ghost-tv-{MARKER}-{name}-{}", std::process::id()));
            std::fs::remove_dir_all(&dir).ok();
            Self(dir)
        }

        fn start(&self) -> Option<Guard> {
            self.begin("1.0.0", false, false)
        }

        fn begin(&self, build: &str, explicit: bool, trial: bool) -> Option<Guard> {
            Guard::begin(self.0.clone(), build.to_owned(), explicit, trial)
        }

        fn marker(&self) -> Option<String> {
            std::fs::read_to_string(self.0.join(MARKER)).ok()
        }

        fn write(&self, text: &str) {
            std::fs::create_dir_all(&self.0).expect("create the folder");
            std::fs::write(self.0.join(MARKER), text).expect("write the marker");
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).ok();
        }
    }

    #[test]
    fn a_build_is_its_version_and_channel() {
        assert_eq!(build("1.0.0", None), "1.0.0");
        assert_eq!(build("1.0.0", Some("dev")), "1.0.0-dev");
        assert_eq!(build("1.0.0", Some("my build")), "1.0.0-my-build");
    }

    #[test]
    fn two_starts_that_never_finish_turn_native_off() {
        let dir = Temp::new("starts");
        assert!(dir.start().is_some());
        assert!(dir.start().is_some());
        assert!(dir.start().is_none());
        assert!(dir.start().is_none(), "and it stays off");
        assert_eq!(dir.marker().as_deref(), Some("1.0.0 2 0\n"));
    }

    #[test]
    fn two_first_shows_that_never_finish_turn_native_off() {
        let dir = Temp::new("shows");
        for _ in 0..2 {
            let mut guard = dir.start().expect("native");
            guard.started();
            guard.tell(Moment::Drew);
            guard.tell(Moment::FirstShow);
        }
        assert_eq!(dir.marker().as_deref(), Some("1.0.0 0 2\n"));
        assert!(dir.start().is_none());
    }

    #[test]
    fn a_run_that_goes_well_clears_the_counts() {
        let dir = Temp::new("good");
        let mut guard = dir.start().expect("native");
        guard.tell(Moment::FirstShow);
        let mut guard = dir.start().expect("native");
        guard.started();
        guard.tell(Moment::Drew);
        guard.tell(Moment::FirstShow);
        guard.tell(Moment::Shown);
        assert_eq!(dir.marker(), None);
    }

    /// The two things a start waits for, in each order.
    const BOTH: [[fn(&mut Guard); 2]; 2] = {
        let drew: fn(&mut Guard) = |guard| guard.tell(Moment::Drew);
        [[Guard::started, drew], [drew, Guard::started]]
    };

    #[test]
    fn a_start_is_done_once_the_renderer_started_and_the_window_drew() {
        for (order, [first, second]) in BOTH.into_iter().enumerate() {
            let dir = Temp::new(&format!("both-{order}"));
            let mut guard = dir.start().expect("native");
            first(&mut guard);
            first(&mut guard);
            assert_eq!(dir.marker().as_deref(), Some("1.0.0 1 0\n"), "{order}");
            second(&mut guard);
            assert_eq!(dir.marker(), None, "{order}");
        }
    }

    #[test]
    fn turned_on_while_running_it_counts_like_a_start() {
        let dir = Temp::new("turned-on");
        dir.write("1.0.0 2 0\n");
        // As turning the switch on does on Windows: the window has long drawn.
        let turn_on = || {
            let mut guard = dir.begin("1.0.0", true, false).expect("asked for");
            guard.tell(Moment::Drew);
            guard
        };
        drop(turn_on());
        assert_eq!(dir.marker().as_deref(), Some("1.0.0 1 0\n"), "a driver that ends the app there is counted");
        turn_on().tell(Moment::Started);
        assert_eq!(dir.marker(), None);
    }

    #[test]
    fn two_runs_that_end_between_the_two_turn_native_off() {
        for (order, [first, _]) in BOTH.into_iter().enumerate() {
            let dir = Temp::new(&format!("between-{order}"));
            for _ in 0..2 {
                first(&mut dir.start().expect("native"));
            }
            assert_eq!(dir.marker().as_deref(), Some("1.0.0 2 0\n"), "{order}");
            assert!(dir.start().is_none(), "{order}");
        }
    }

    #[test]
    fn closing_between_the_two_clears_the_start() {
        for (order, [first, _]) in BOTH.into_iter().enumerate() {
            let dir = Temp::new(&format!("closed-between-{order}"));
            let mut guard = dir.start().expect("native");
            first(&mut guard);
            guard.closing();
            assert_eq!(dir.marker(), None, "{order}");
        }
    }

    #[test]
    fn closing_in_the_middle_of_a_stage_clears_it() {
        let dir = Temp::new("closed");
        let mut guard = dir.start().expect("native");
        guard.tell(Moment::FirstShow);
        guard.closing();
        guard.closing();
        assert_eq!(dir.marker(), None);
    }

    #[test]
    fn a_hang_stays_counted() {
        for started_first in [false, true] {
            let dir = Temp::new(if started_first { "hung-late" } else { "hung" });
            for _ in 0..2 {
                let mut guard = dir.start().expect("native");
                if started_first {
                    guard.started();
                    guard.tell(Moment::Drew);
                }
                guard.tell(Moment::Hung);
                guard.started();
                guard.tell(Moment::Drew);
                guard.closing();
            }
            assert_eq!(dir.marker().as_deref(), Some("1.0.0 2 0\n"), "{started_first}");
            assert!(dir.start().is_none(), "{started_first}");
        }
    }

    #[test]
    fn a_software_driver_turns_native_off_at_once() {
        let dir = Temp::new("software");
        let mut guard = dir.start().expect("native");
        guard.tell(Moment::Software);
        guard.tell(Moment::FirstShow);
        guard.tell(Moment::Shown);
        guard.started();
        guard.closing();
        assert_eq!(dir.marker().as_deref(), Some("1.0.0 0 3\n"));
        assert!(dir.start().is_none());
        assert!(dir.marker().is_some_and(|text| is_software(&text)), "told apart from bad runs");
        assert!(!is_software("1.0.0 2 2\n") && !is_software("garbage"));
    }

    #[test]
    fn another_build_or_an_explicit_ask_starts_the_counts_over() {
        for (build, explicit) in [("1.0.0-dev", false), ("1.0.0", true)] {
            let dir = Temp::new(if explicit { "asked" } else { "build" });
            dir.write("1.0.0 2 2\n");
            assert!(dir.begin(build, explicit, false).is_some(), "{build} {explicit}");
            assert_eq!(dir.marker(), Some(format!("{build} 1 0\n")));
        }
    }

    #[test]
    fn an_update_on_trial_takes_no_chances() {
        for text in ["0.9.0 1 0\n", "0.9.0 0 1\n", "1.0.0 1 0\n"] {
            let dir = Temp::new("trial");
            dir.write(text);
            assert!(dir.begin("1.0.0", false, true).is_none(), "{text:?}");
            assert_eq!(dir.marker().as_deref(), Some(text), "left as it is");
            assert!(dir.begin("1.0.0", true, true).is_some(), "unless asked for");
        }
        let dir = Temp::new("trial-clean");
        assert!(dir.begin("1.0.0", false, true).is_some());
    }

    #[test]
    fn a_marker_that_can_t_be_read_or_written_stops_nothing() {
        let dir = Temp::new("garbage");
        for text in ["", "garbage", "1.0.0 many 0", "1.0.0 2", "1.0.0 2 2 2"] {
            dir.write(text);
            assert!(dir.start().is_some(), "{text:?}");
            assert_eq!(dir.marker().as_deref(), Some("1.0.0 1 0\n"), "{text:?}");
        }
        // A file where the folder should be.
        let file = dir.0.join("file");
        std::fs::write(&file, "").expect("write a file");
        for _ in 0..3 {
            let mut guard = Guard::begin(file.clone(), "1.0.0".to_owned(), false, false).expect("native");
            guard.tell(Moment::FirstShow);
            guard.closing();
        }
    }
}
