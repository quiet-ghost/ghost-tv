//! `THIRD_PARTY_NOTICES.md` (as `scripts/notices` writes it) read into the blocks About's dialog
//! draws. Licence texts become disclosures, folded until opened.
//!
//! Adapted from opencode-rune's `features/settings` (MIT, see `LICENSE.opencode-rune`).

use std::ops::Range;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Inline {
    pub text: String,
    pub links: Vec<(Range<usize>, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    Heading(Inline),
    Paragraph(Inline),
    Bullet(Inline),
    /// Without the header and separator rows.
    Table(Vec<Vec<Inline>>),
    Pre(String),
    /// `id` is unique across the file.
    Disclosure { id: usize, title: String, text: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Section {
    pub title: String,
    pub blocks: Vec<Block>,
}

/// Longer fenced blocks fold into a disclosure.
const INLINE_LINES: usize = 12;

/// What comes before the first `##` section is left out: the dialog has its own header.
pub fn parse(raw: &str) -> Vec<Section> {
    let lines: Vec<&str> = raw.lines().collect();
    let mut sections: Vec<Section> = Vec::new();
    let mut heading: Option<String> = None;
    let mut disclosures = 0usize;
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("## ") {
            sections.push(Section { title: strip_number(rest).to_owned(), blocks: Vec::new() });
            heading = None;
            i += 1;
            continue;
        }
        let Some(section) = sections.last_mut() else {
            i += 1;
            continue;
        };
        if trimmed.is_empty() || trimmed == "---" || trimmed.starts_with("<!--") || trimmed.starts_with("# ") {
            i += 1;
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("### ") {
            let h = inline(rest);
            heading = Some(h.text.clone());
            section.blocks.push(Block::Heading(h));
            i += 1;
            continue;
        }
        if let Some(fence) = fence_of(trimmed) {
            let (body, next) = fenced(&lines, i + 1, fence);
            i = next;
            if body.lines().count() <= INLINE_LINES {
                section.blocks.push(Block::Pre(body));
            } else {
                let title = heading.clone().map_or_else(|| "Licence text".to_owned(), |h| format!("Licence text: {h}"));
                section.blocks.push(Block::Disclosure { id: disclosures, title, text: body });
                disclosures += 1;
            }
            continue;
        }
        if trimmed.starts_with('|') {
            let mut rows = Vec::new();
            let mut first = true;
            while i < lines.len() && lines[i].trim().starts_with('|') {
                let cells: Vec<&str> = lines[i].trim().trim_matches('|').split('|').map(str::trim).collect();
                let separator = cells.iter().all(|c| !c.is_empty() && c.chars().all(|ch| matches!(ch, '-' | ':' | ' ')));
                if !first && !separator {
                    rows.push(cells.into_iter().map(inline).collect());
                }
                first = false;
                i += 1;
            }
            section.blocks.push(Block::Table(rows));
            continue;
        }
        if let Some(rest) = bullet(line) {
            let mut words = vec![rest.trim().to_owned()];
            i += 1;
            while i < lines.len() && (lines[i].starts_with("  ") || lines[i].starts_with('\t')) && !lines[i].trim().is_empty() && bullet(lines[i]).is_none() {
                words.push(lines[i].trim().trim_start_matches('>').trim().to_owned());
                i += 1;
            }
            section.blocks.push(Block::Bullet(inline(&words.join(" "))));
            continue;
        }
        let mut words = vec![trimmed.trim_start_matches('>').trim().to_owned()];
        i += 1;
        while i < lines.len() {
            let next = lines[i].trim();
            if next.is_empty() || next.starts_with('#') || next.starts_with('|') || fence_of(next).is_some() || bullet(lines[i]).is_some() || next == "---" {
                break;
            }
            words.push(next.trim_start_matches('>').trim().to_owned());
            i += 1;
        }
        section.blocks.push(Block::Paragraph(inline(&words.join(" "))));
    }
    sections
}

fn fence_of(line: &str) -> Option<usize> {
    let n = line.chars().take_while(|c| *c == '`').count();
    (n >= 3).then_some(n)
}

/// Only the same number of backticks closes a fence, so licence texts may contain shorter ones.
fn fenced(lines: &[&str], from: usize, fence: usize) -> (String, usize) {
    let mut end = from;
    while end < lines.len() {
        let t = lines[end].trim();
        if t.chars().all(|c| c == '`') && t.len() >= fence {
            break;
        }
        end += 1;
    }
    let body = dedent(lines.get(from..end).unwrap_or_default());
    (body, (end + 1).min(lines.len().max(end + 1)))
}

fn strip_number(s: &str) -> &str {
    let digits = s.bytes().take_while(u8::is_ascii_digit).count();
    match s.get(digits..) {
        Some(rest) if digits > 0 && rest.starts_with(". ") => &rest[2..],
        _ => s,
    }
}

fn bullet(line: &str) -> Option<&str> {
    if line.starts_with(' ') || line.starts_with('\t') {
        return None;
    }
    if let Some(rest) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
        return Some(rest);
    }
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    line.get(digits..).filter(|rest| digits > 0 && rest.starts_with(". ")).map(|rest| &rest[2..])
}

/// Anchor links (`#…`) keep only their label: the dialog has no anchors.
pub fn inline(s: &str) -> Inline {
    let mut out = Inline::default();
    let mut i = 0;
    while i < s.len() {
        let rest = &s[i..];
        if rest.starts_with('[')
            && let Some(mid) = rest.find("](")
            && let Some(close) = rest[mid + 2..].find(')')
        {
            let label = inline(&rest[1..mid]).text;
            let url = &rest[mid + 2..mid + 2 + close];
            let start = out.text.len();
            out.text.push_str(&label);
            if url.starts_with("http") {
                out.links.push((start..out.text.len(), url.to_owned()));
            }
            i += mid + 2 + close + 1;
            continue;
        }
        if rest.starts_with("<http")
            && let Some(close) = rest.find('>')
        {
            let url = &rest[1..close];
            let start = out.text.len();
            out.text.push_str(url);
            out.links.push((start..out.text.len(), url.to_owned()));
            i += close + 1;
            continue;
        }
        if rest.starts_with("https://") || rest.starts_with("http://") {
            let end = rest.find(|c: char| c.is_whitespace() || matches!(c, ')' | ',' | '`' | '"' | '<' | '>')).unwrap_or(rest.len());
            let url = rest[..end].trim_end_matches(['.', ';', ':']);
            let start = out.text.len();
            out.text.push_str(url);
            out.links.push((start..out.text.len(), url.to_owned()));
            i += url.len();
            continue;
        }
        if rest.starts_with("**") {
            i += 2;
            continue;
        }
        let Some(ch) = rest.chars().next() else { break };
        // Emphasis marks around words, not underscores inside names (`snake_case`).
        let around = |at: usize| s[..at].chars().next_back().is_none_or(|c| !c.is_alphanumeric()) || s[at + 1..].chars().next().is_none_or(|c| !c.is_alphanumeric());
        if ch == '`' || (ch == '_' && around(i)) {
            i += 1;
            continue;
        }
        out.text.push(ch);
        i += ch.len_utf8();
    }
    let trimmed = out.text.trim_end().len();
    out.text.truncate(trimmed);
    out
}

fn dedent(lines: &[&str]) -> String {
    let indent = lines.iter().filter(|l| !l.trim().is_empty()).map(|l| l.len() - l.trim_start_matches(' ').len()).min().unwrap_or(0);
    lines.iter().map(|l| l.get(indent..).unwrap_or_else(|| l.trim_start())).collect::<Vec<_>>().join("\n").trim_matches('\n').to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "# Third-party notices

<!-- Generated by scripts/notices. -->

ghost-tv is MIT licensed.

1. [Code](#1-code)

---

## 1. Code and assets copied into ghost-tv

### opencode-rune (MIT)

<https://github.com/anomalyco/opencode-rune>. Copied or adapted, each file saying so:

- `crates/ghost-kernel/src/slots.rs`: opencode-rune's
  `opencode-kernel`.

````text
MIT License

Copyright (c) 2026 Anomaly
````

## 4. Rust crates

| Licence | SPDX | Crates |
| --- | --- | --- |
| MIT License | `MIT` | 2 |

### MIT License (`MIT`)

Used by: [`serde 1.0.0`](https://github.com/serde-rs/serde), [`zip 9.9.0`](https://crates.io/crates/zip)

````text
line 1
line 2
line 3
line 4
line 5
line 6
line 7
line 8
line 9
line 10
line 11
line 12
line 13 with ``` inside
````
";

    #[test]
    fn reads_sections_blocks_and_links() {
        let sections = parse(FILE);
        assert_eq!(sections.iter().map(|s| s.title.as_str()).collect::<Vec<_>>(), ["Code and assets copied into ghost-tv", "Rust crates"]);
        let code = &sections[0].blocks;
        assert!(matches!(&code[0], Block::Heading(h) if h.text == "opencode-rune (MIT)"));
        let Block::Paragraph(p) = &code[1] else { panic!("{:?}", code[1]) };
        assert_eq!(p.text, "https://github.com/anomalyco/opencode-rune. Copied or adapted, each file saying so:");
        assert_eq!(p.links, vec![(0..42, "https://github.com/anomalyco/opencode-rune".to_owned())]);
        assert!(matches!(&code[2], Block::Bullet(b) if b.text == "crates/ghost-kernel/src/slots.rs: opencode-rune's opencode-kernel."));
        assert!(matches!(&code[3], Block::Pre(t) if t.starts_with("MIT License") && t.ends_with("Anomaly")), "short texts stay inline");

        let rust = &sections[1].blocks;
        let Block::Table(rows) = &rust[0] else { panic!("{:?}", rust[0]) };
        assert_eq!(rows.len(), 1, "no header or separator row");
        assert_eq!(rows[0].iter().map(|c| c.text.as_str()).collect::<Vec<_>>(), ["MIT License", "MIT", "2"]);
        let Block::Paragraph(used) = &rust[2] else { panic!("{:?}", rust[2]) };
        assert_eq!(used.text, "Used by: serde 1.0.0, zip 9.9.0");
        assert_eq!(used.links.len(), 2);
        assert_eq!(&used.text[used.links[0].0.clone()], "serde 1.0.0");
        let Block::Disclosure { id, title, text } = &rust[3] else { panic!("{:?}", rust[3]) };
        assert_eq!((*id, title.as_str()), (0, "Licence text: MIT License (MIT)"));
        assert!(text.ends_with("line 13 with ``` inside"), "a shorter fence inside doesn't close it: {text}");
    }

    #[test]
    fn inline_markup_goes_and_names_keep_their_underscores() {
        assert_eq!(inline("**Bold** and _emphasis_ in `snake_case`").text, "Bold and emphasis in snake_case");
        assert_eq!(inline("see [the docs](#anchor).").links, vec![]);
        let bare = inline("at https://example.com/x, then");
        assert_eq!(bare.text, "at https://example.com/x, then");
        assert_eq!(bare.links, vec![(3..24, "https://example.com/x".to_owned())]);
    }

    #[test]
    fn nothing_before_the_first_section_and_empty_input_are_fine() {
        assert!(parse("").is_empty());
        assert!(parse("# Title\n\nIntro only.\n").is_empty());
        let unclosed = parse("## A\n\n```\nno end");
        assert_eq!(unclosed[0].blocks, vec![Block::Pre("no end".into())]);
    }
}
