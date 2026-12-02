//! Generates Rust types from `schema/contract.json`, which `bun run contract:generate` exports from the Zod schemas.

use std::{env, fs, path::Path};

/// Timestamps stay exact strings: the client displays them and never does date arithmetic on them.
fn keep_timestamps_as_text(node: &mut serde_json::Value) {
    match node {
        serde_json::Value::Object(map) => {
            if map.get("format").and_then(|f| f.as_str()) == Some("date-time") {
                map.remove("format");
            }
            map.values_mut().for_each(keep_timestamps_as_text);
        }
        serde_json::Value::Array(items) => items.iter_mut().for_each(keep_timestamps_as_text),
        _ => {}
    }
}

/// Zod checks patterns with JavaScript's `u` flag where they use Unicode classes (`\p{L}`); typify compiles every
/// pattern with `regress::Regex::new`, where `\p` is a literal `p` without that flag. Those patterns get the flag;
/// the rest stay as written, since Unicode mode is stricter about escapes.
fn unicode_patterns(code: &str) -> String {
    const CALL: &str = "::regress::Regex::new(";
    let mut out = String::with_capacity(code.len());
    let mut rest = code;
    while let Some(at) = rest.find(CALL) {
        out.push_str(&rest[..at]);
        let after = &rest[at + CALL.len()..];
        let literal = after
            .find('"')
            .filter(|open| after[..*open].trim().is_empty())
            .and_then(|open| {
                let body = &after[open + 1..];
                let mut escaped = false;
                body.char_indices()
                    .find(|(_, c)| {
                        let end = !escaped && *c == '"';
                        escaped = !escaped && *c == '\\';
                        end
                    })
                    .map(|(close, _)| (open, open + 1 + close + 1))
            });
        match literal {
            Some((open, end)) if after[open..end].contains("\\\\p{") => {
                out.push_str("::regress::Regex::with_flags(");
                out.push_str(&after[..end]);
                out.push_str(", \"u\"");
                rest = &after[end..];
            }
            _ => {
                out.push_str(CALL);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let source = Path::new("schema/contract.json");
    println!("cargo::rerun-if-changed={}", source.display());
    let mut document: serde_json::Value = serde_json::from_str(&fs::read_to_string(source)?)?;
    keep_timestamps_as_text(&mut document);
    let root: schemars::schema::RootSchema = serde_json::from_value(document)?;
    let mut space =
        typify::TypeSpace::new(typify::TypeSpaceSettings::default().with_struct_builder(false));
    space.add_ref_types(root.definitions)?;
    let file = syn::parse2::<syn::File>(space.to_stream())?;
    let out = Path::new(&env::var("OUT_DIR")?).join("contract.rs");
    fs::write(out, unicode_patterns(&prettyplease::unparse(&file)))?;
    Ok(())
}
