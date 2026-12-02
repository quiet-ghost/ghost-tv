//! Test helpers: Rune's runtime takes the window's root state, which its handlers are given, so tests run the
//! legacy views in a shell holding the legacy state.

use ghost_kernel::{Env, Shell};

use crate::{STATE, State};

/// A headless shell holding `state`.
pub fn shell(state: State) -> Shell {
    let mut b = Shell::builder();
    b.slot_with(&STATE, state);
    b.build(Env {
        headless: true,
        waker: None,
    })
}

/// A legacy view (`fn(&State, &mut Cx<State>) -> El`) as one over the shell, for `Runtime::new`.
macro_rules! shelled {
    ($view:expr) => {
        |s: &ghost_kernel::Shell, cx: &mut rune::Cx<ghost_kernel::Shell>| {
            let mut own = cx.retype::<crate::State>();
            let root = ($view)(crate::StreamState::stream(s), &mut own);
            cx.absorb(own);
            root
        }
    };
}
pub(crate) use shelled;
