//! The setup's few questions and answers, as message boxes: no window of its own.
//!
//! Adapted from opencode-rune's `apps/installer` (its task dialogs, reduced to message boxes; MIT,
//! see `LICENSE.opencode-rune`).

use windows::Win32::UI::WindowsAndMessaging::{
    IDOK, IDRETRY, IDYES, MB_ICONERROR, MB_ICONINFORMATION, MB_ICONQUESTION, MB_ICONWARNING, MB_OK, MB_OKCANCEL, MB_RETRYCANCEL, MB_SETFOREGROUND, MB_YESNO,
    MESSAGEBOX_RESULT, MESSAGEBOX_STYLE, MessageBoxW,
};
use windows::core::HSTRING;

fn show(text: &str, style: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    let (text, title) = (HSTRING::from(text), HSTRING::from("ghost-tv Setup"));
    // SAFETY: both strings outlive the call, which only reads them; no owner window.
    unsafe { MessageBoxW(None, &text, &title, style | MB_SETFOREGROUND) }
}

/// OK or Cancel; true for OK.
pub fn confirm(text: &str) -> bool {
    show(text, MB_OKCANCEL | MB_ICONINFORMATION) == IDOK
}

/// Yes or No; true for Yes.
pub fn ask(text: &str) -> bool {
    show(text, MB_YESNO | MB_ICONQUESTION) == IDYES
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
