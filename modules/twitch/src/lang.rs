//! The languages Streams and a category filter by: the person's own (from the locale) first.

/// The languages the filter chips offer after "All" and the person's own: Twitch's biggest.
pub const LANGUAGES: [(&str, &str); 8] =
    [("en", "English"), ("es", "Español"), ("pt", "Português"), ("de", "Deutsch"), ("fr", "Français"), ("ru", "Русский"), ("ja", "日本語"), ("ko", "한국어")];

/// The person's language (ISO 639-1) from the locale (`LC_ALL`, `LC_MESSAGES`, `LANG`), as
/// Twitch tags streams: `en_US.UTF-8` → `en`. `None` for the C locale.
pub fn locale_language() -> Option<String> {
    ["LC_ALL", "LC_MESSAGES", "LANG"].iter().filter_map(|v| std::env::var(v).ok()).find(|v| !v.is_empty()).and_then(|v| language_of(&v))
}

pub fn language_of(locale: &str) -> Option<String> {
    let code: String = locale.chars().take_while(|c| c.is_ascii_alphabetic()).collect::<String>().to_ascii_lowercase();
    (code.len() == 2 && code != "c").then_some(code)
}

/// The chips' languages: the person's first (when known), then the rest of `LANGUAGES`, each
/// once, with a name to show (a code Twitch tags but the list doesn't name shows as itself).
pub fn chip_languages(own: Option<&str>) -> Vec<(String, String)> {
    let name = |code: &str| LANGUAGES.iter().find(|(c, _)| *c == code).map_or_else(|| code.to_ascii_uppercase(), |(_, n)| (*n).to_owned());
    let mut out: Vec<(String, String)> = own.map(|c| (c.to_owned(), name(c))).into_iter().collect();
    for (code, n) in LANGUAGES {
        if own != Some(code) {
            out.push((code.to_owned(), n.to_owned()));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_locale_names_the_language_and_the_chips_put_it_first() {
        assert_eq!(language_of("de_DE.UTF-8").as_deref(), Some("de"));
        assert_eq!(language_of("en").as_deref(), Some("en"));
        assert_eq!(language_of("C.UTF-8"), None);
        assert_eq!(language_of("POSIX"), None);
        let chips = chip_languages(Some("de"));
        assert_eq!(chips[0], ("de".to_owned(), "Deutsch".to_owned()));
        assert_eq!(chips.iter().filter(|(c, _)| c == "de").count(), 1, "once");
        assert_eq!(chip_languages(Some("nl"))[0], ("nl".to_owned(), "NL".to_owned()), "a language the list doesn't name shows its code");
        assert_eq!(chip_languages(None).len(), LANGUAGES.len());
    }
}
