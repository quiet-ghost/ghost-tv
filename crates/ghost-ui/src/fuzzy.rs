//! Fuzzy matching, as fzf and VS Code's quick open do: a query's letters in order anywhere in
//! the text ("ctppcn" finds Catppuccin), scored so that a run of consecutive letters, letters at
//! word starts, a prefix and the whole text rank higher and gaps cost. A scattered match must
//! start at a word, which keeps one-letter coincidences out; otherwise the query may still be a
//! plain substring (mid-word). Case and accents fold as rune-kit's find does (`Fold`), letter by
//! letter: `cafe` finds `Café`, `ＮＩＧＨＴ` is `night`.
//!
//! Each word of a query must match (fzf's AND), in any order; their scores add. The best
//! alignment is found by dynamic programming over (query letter, text letter), as fzf's v2.

use rune_kit::search::Fold;
use std::ops::Range;

/// How well a query matches a text, and where: merged byte ranges of the text, for highlighting.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Match {
    pub score: i32,
    pub ranges: Vec<Range<usize>>,
}

const MATCH: i32 = 16;
/// A letter right after the previous one.
const CONSECUTIVE: i32 = 8;
const GAP_START: i32 = -3;
const GAP_EXTEND: i32 = -1;
/// A letter at the text's start, after a space or separator, or a camelCase / digit hump. The
/// query's first letter counts its bonus twice.
const START: i32 = 14;
const BOUNDARY: i32 = 10;
const HUMP: i32 = 7;
/// The word, unbroken, from the text's start; the whole text; a whole word of it.
const PREFIX: i32 = 24;
const EXACT: i32 = 64;
const WHOLE_WORD: i32 = 8;
/// Letters looked at per text: titles are at most 500.
const MAX_CHARS: usize = 512;

impl Match {
    /// Every word of `query` in `text`; `None` when any is missing. An empty query matches
    /// everything with score 0.
    pub fn of(query: &str, text: &str) -> Option<Match> {
        let mut out = Match::default();
        for word in query.split_whitespace() {
            let m = Match::word(word, text)?;
            out.score += m.score;
            out.ranges.extend(m.ranges);
        }
        out.ranges = merge(out.ranges);
        Some(out)
    }

    /// One word (no whitespace) in `text`: its best fuzzy alignment, else its first occurrence
    /// as a substring, scored as a run without bonuses.
    pub fn word(word: &str, text: &str) -> Option<Match> {
        let q: Vec<char> = word.chars().collect();
        if q.is_empty() {
            return Some(Match::default());
        }
        let t: Vec<(usize, char)> = text.char_indices().take(MAX_CHARS).collect();
        align(&q, &t).or_else(|| {
            let r = Fold::default().find(text, word).into_iter().next()?;
            let n = q.len() as i32;
            Some(Match { score: MATCH * n + CONSECUTIVE * (n - 1), ranges: vec![r] })
        })
    }
}

/// The best alignment of `q` in `t`, its first letter at a word start.
fn align(q: &[char], t: &[(usize, char)]) -> Option<Match> {
    let (m, n) = (q.len(), t.len());
    // Cheap reject: not even a subsequence.
    let mut rest = q.iter().peekable();
    for &(_, c) in t {
        if rest.peek().is_some_and(|&&qc| same(c, qc)) {
            rest.next();
        }
    }
    if rest.peek().is_some() {
        return None;
    }
    let bonus: Vec<i32> = (0..n).map(|j| hump(j.checked_sub(1).map(|p| t[p].1), t[j].1)).collect();
    // rows[i][j]: the best score with q[i] on t[j], and where q[i - 1] went.
    let mut rows: Vec<Vec<Option<(i32, usize)>>> = Vec::with_capacity(m);
    for i in 0..m {
        let mut row = vec![None; n];
        // The best q[i - 1] at least two letters back, less the gap to `j`.
        let mut carry: Option<(i32, usize)> = None;
        for j in 0..n {
            if i > 0 {
                carry = carry.map(|(s, k)| (s + GAP_EXTEND, k));
                if let Some((s, _)) = j.checked_sub(2).and_then(|k| rows[i - 1][k])
                    && carry.is_none_or(|(c, _)| s + GAP_START >= c)
                {
                    carry = Some((s + GAP_START, j - 2));
                }
            }
            if !same(t[j].1, q[i]) {
                continue;
            }
            row[j] = if i == 0 {
                (bonus[j] > 0).then_some((MATCH + 2 * bonus[j], usize::MAX))
            } else {
                let run = j.checked_sub(1).and_then(|k| rows[i - 1][k]).map(|(s, _)| (s + MATCH + CONSECUTIVE + bonus[j], j - 1));
                let gap = carry.map(|(s, k)| (s + MATCH + bonus[j], k));
                match (run, gap) {
                    (Some(r), Some(g)) => Some(if g.0 > r.0 { g } else { r }),
                    (r, g) => r.or(g),
                }
            };
        }
        rows.push(row);
    }
    let (mut j, (mut score, _)) = rows[m - 1].iter().enumerate().filter_map(|(j, c)| c.map(|c| (j, c))).max_by_key(|(j, (s, _))| (*s, std::cmp::Reverse(*j)))?;
    let mut at = vec![0; m];
    for i in (0..m).rev() {
        at[i] = j;
        j = rows[i][j].map_or(0, |(_, from)| from);
    }
    let unbroken = at.windows(2).all(|w| w[1] == w[0] + 1);
    let ends_word = t.get(at[m - 1] + 1).is_none_or(|&(_, c)| !c.is_alphanumeric());
    if unbroken && at[0] == 0 {
        score += PREFIX;
    }
    if unbroken && at[0] == 0 && m == n {
        score += EXACT;
    } else if unbroken && bonus[at[0]] > 0 && ends_word {
        score += WHOLE_WORD;
    }
    // Among equals, the shorter text.
    score -= ((n - m).min(64) / 16) as i32;
    let ranges = merge(at.iter().map(|&j| t[j].0..t[j].0 + t[j].1.len_utf8()).collect());
    Some(Match { score, ranges })
}

/// Whether text letter `t` is query letter `q`, case and accents folded.
fn same(t: char, q: char) -> bool {
    if t == q || (t.is_ascii() && q.is_ascii()) {
        return t.eq_ignore_ascii_case(&q);
    }
    let (mut a, mut b) = ([0; 4], [0; 4]);
    let (t, q) = (t.encode_utf8(&mut a), q.encode_utf8(&mut b));
    Fold::default().find(t, q).iter().any(|r| r.start == 0 && r.end == t.len())
}

/// The bonus for a letter `c` after `prev`: the start, a word start, a camel or digit hump.
fn hump(prev: Option<char>, c: char) -> i32 {
    match prev {
        None => START,
        Some(p) if !p.is_alphanumeric() && (c.is_alphanumeric() || p.is_whitespace()) => BOUNDARY,
        Some(p) if (p.is_lowercase() && c.is_uppercase()) || (!p.is_numeric() && c.is_numeric()) => HUMP,
        _ => 0,
    }
}

/// Sorted, with touching and overlapping ranges joined.
fn merge(mut ranges: Vec<Range<usize>>) -> Vec<Range<usize>> {
    ranges.sort_by_key(|r| (r.start, r.end));
    let mut out: Vec<Range<usize>> = Vec::with_capacity(ranges.len());
    for r in ranges {
        match out.last_mut() {
            Some(last) if r.start <= last.end => last.end = last.end.max(r.end),
            _ => out.push(r),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn score(query: &str, text: &str) -> i32 {
        Match::of(query, text).unwrap_or_else(|| panic!("{query:?} should match {text:?}")).score
    }

    /// The text's letters the match lights.
    fn lit(query: &str, text: &str) -> String {
        Match::of(query, text).map(|m| m.ranges.iter().map(|r| &text[r.clone()]).collect()).unwrap_or_default()
    }

    #[test]
    fn exact_beats_prefix_beats_word_start_beats_scattered() {
        let ranked = ["Nord", "Nordic theme", "Tokyo Nord", "Night Owl Red Dawn", "Neon hoard"];
        let scores: Vec<i32> = ranked.iter().map(|t| score("nord", t)).collect();
        assert!(scores.windows(2).all(|w| w[0] > w[1]), "{:?}", ranked.iter().zip(&scores).collect::<Vec<_>>());
    }

    #[test]
    fn a_run_beats_the_same_letters_spread_out() {
        assert!(score("lofi", "lofi hip hop") > score("lofi", "lots of fine ideas"));
        assert!(score("mix", "Lofi mix") > score("mix", "my index"));
    }

    #[test]
    fn letters_in_order_tolerate_missing_ones() {
        assert_eq!(lit("ctppcn", "Catppuccin").to_lowercase(), "ctppcn");
        assert_eq!(lit("tkyngt", "Tokyo Night").to_lowercase(), "tkyngt");
        assert_eq!(lit("lfhphp", "lofi hip hop"), "lfhphp");
        assert!(Match::of("nctppc", "Catppuccin").is_none(), "order matters");
    }

    #[test]
    fn a_scattered_match_starts_at_a_word_but_a_substring_may_not() {
        assert!(Match::of("apn", "Catppuccin").is_none());
        assert_eq!(lit("puccin", "Catppuccin"), "puccin");
        assert_eq!(lit("ドライブ", "夜のドライブ"), "ドライブ");
    }

    #[test]
    fn case_accents_and_widths_fold() {
        assert_eq!(lit("cafe", "Café del Mar"), "Café");
        assert_eq!(lit("CAFÉ", "café"), "café");
        assert_eq!(lit("night drive", "ＮＩＧＨＴ ＤＲＩＶＥ ~ lofi"), "ＮＩＧＨＴＤＲＩＶＥ");
        assert_eq!(Match::of("lodz", "Łódź").map(|m| m.ranges), Some(vec![std::ops::Range { start: 0, end: "Łódź".len() }]));
    }

    #[test]
    fn every_word_must_match_in_any_order() {
        assert!(Match::of("lofi beats", "Beats to study to · lofi mix").is_some());
        assert!(Match::of("lofi beats", "lofi mix").is_none());
        assert_eq!(score("lofi beats", "lofi beats"), score("lofi", "lofi beats") + score("beats", "lofi beats"));
        assert_eq!(lit("mix lofi", "lofi mix"), "lofimix");
    }

    #[test]
    fn an_empty_query_matches_everything_and_lights_nothing() {
        assert_eq!(Match::of("", "anything"), Some(Match::default()));
        assert_eq!(Match::of("   ", ""), Some(Match::default()));
    }

    #[test]
    fn nothing_matches_when_a_letter_is_missing() {
        assert!(Match::of("xyz", "Catppuccin").is_none());
        assert!(Match::of("a", "").is_none());
        assert!(Match::of("nord", "Nor").is_none());
    }

    #[test]
    fn ranges_are_merged_byte_ranges() {
        let m = Match::of("ab cd", "ab cd é").unwrap_or_default();
        assert_eq!(m.ranges, [0..2, 3..5]);
        let m = Match::of("é", "x é").unwrap_or_default();
        assert_eq!(m.ranges, [std::ops::Range { start: 2, end: 4 }]);
    }
}
