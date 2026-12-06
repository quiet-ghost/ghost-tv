//! The setup's few questions and answers, as message boxes: no window of its own.
//!
//! Adapted from opencode-rune's `apps/installer` (its task dialogs, reduced to message boxes; MIT,
//! see `LICENSE.opencode-rune`).

use windows::Win32::UI::WindowsAndMessaging::{
    IDOK, IDRETRY, IDYES, MB_ICONERROR, MB_ICONINFORMATION, MB_ICONWARNING, MB_OK, MB_RETRYCANCEL, MB_SETFOREGROUND, MESSAGEBOX_RESULT, MESSAGEBOX_STYLE,
    MessageBoxW,
};
use windows::core::HSTRING;

use crate::question::Question;

fn show(text: &str, style: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    let (text, title) = (HSTRING::from(text), HSTRING::from("ghost-tv Setup"));
    // SAFETY: both strings outlive the call, which only reads them; no owner window.
    unsafe { MessageBoxW(None, &text, &title, style | MB_SETFOREGROUND) }
}

/// A question with the buttons, icon and default button `kind` has; true for OK or Yes.
pub fn ask(kind: Question, text: &str) -> bool {
    matches!(show(text, MESSAGEBOX_STYLE(kind.style())), IDOK | IDYES)
}

/// Retry or Cancel; true for Retry.
pub fn retry(text: &str) -> bool {
    show(text, MB_RETRYCANCEL | MB_ICONWARNING) == IDRETRY
}

pub fn inform(text: &str) {
    show(text, MB_OK | MB_ICONINFORMATION);
}

pub fn fail(text: &str) {
    show(text, MB_OK | MB_ICONERROR);
}
