//! The setup's yes-or-no questions as message boxes: which buttons, which icon, and which button
//! Enter presses. One definition for the real box (`win::dialog::ask`) and for `--test-dialogs`,
//! which takes the same default unattended. Portable, so its tests run everywhere.

/// `MessageBoxW` style bits (winuser.h).
pub const MB_OKCANCEL: u32 = 0x0001;
pub const MB_YESNO: u32 = 0x0004;
pub const MB_ICONQUESTION: u32 = 0x0020;
pub const MB_ICONWARNING: u32 = 0x0030;
pub const MB_ICONINFORMATION: u32 = 0x0040;
/// The second button (No, Cancel) is the default: Enter answers it.
pub const MB_DEFBUTTON2: u32 = 0x0100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Question {
    /// OK or Cancel to go ahead ("Install ghost-tv?", "Remove ghost-tv?"); Enter goes ahead.
    Confirm,
    /// Yes or No about something harmless ("Open it now?"); Enter answers Yes.
    Ask,
    /// Yes or No to deleting what can't be had back (the user's data and sign-ins, files that
    /// aren't ghost-tv's); a warning, and Enter answers No.
    Destructive,
}

impl Question {
    pub const fn style(self) -> u32 {
        match self {
            Question::Confirm => MB_OKCANCEL | MB_ICONINFORMATION,
            Question::Ask => MB_YESNO | MB_ICONQUESTION,
            Question::Destructive => MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
        }
    }

    /// What Enter answers, from [`Question::style`]: true for OK or Yes.
    pub const fn default_answer(self) -> bool {
        self.style() & MB_DEFBUTTON2 == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_destructive_question_defaults_to_no() {
        let style = Question::Destructive.style();
        assert_eq!(style & 0x000F, MB_YESNO);
        assert_eq!(style & 0x00F0, MB_ICONWARNING);
        assert_eq!(style & 0x0F00, MB_DEFBUTTON2, "Enter answers No");
        assert!(!Question::Destructive.default_answer());
    }

    #[test]
    fn the_others_default_to_going_ahead() {
        assert_eq!(Question::Ask.style(), MB_YESNO | MB_ICONQUESTION);
        assert_eq!(Question::Confirm.style(), MB_OKCANCEL | MB_ICONINFORMATION);
        assert!(Question::Ask.default_answer() && Question::Confirm.default_answer());
    }
}