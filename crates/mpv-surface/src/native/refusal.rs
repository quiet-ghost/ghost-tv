//! Why native video isn't used, in a form an app can tell a person.
#![forbid(unsafe_code)]

/// What stands in native video's way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unusable {
    /// Linux: this isn't a Wayland session.
    NotWayland,
    /// The desktop lacks what it takes to show the video under the window.
    Desktop,
    /// There's no graphics card here that can do it: none, a virtual machine's, or drawing in software.
    GraphicsCard,
    /// Windows: this is a Remote Desktop session.
    RemoteDesktop,
    /// Windows: this window can't show a layer, which only another window changes.
    Window,
    /// It didn't answer while the player started, which then went on without it.
    Hung,
    /// Windows: it didn't answer when it was turned on while playing, and the picture stopped with it.
    Stuck,
    /// It didn't start, or failed while playing.
    Failed,
}

impl Unusable {
    /// Only another run changes it: turning native on again doesn't.
    pub fn lasts(self) -> bool {
        matches!(self, Self::Window | Self::Hung | Self::Stuck)
    }
}

/// [`Unusable`], with the words for the log. From plain words it's a failure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub reason: Unusable,
    pub why: String,
}

impl Refusal {
    pub(crate) fn new(reason: Unusable, why: impl Into<String>) -> Self {
        Self { reason, why: why.into() }
    }
}

impl From<String> for Refusal {
    fn from(why: String) -> Self {
        Self::new(Unusable::Failed, why)
    }
}

impl From<&str> for Refusal {
    fn from(why: &str) -> Self {
        Self::new(Unusable::Failed, why)
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.why)
    }
}
