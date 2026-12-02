//! Start-up checks over the registries: ids are unique and every reference names something
//! registered. The scheduler and the overlay dispatcher check their own graphs (cycles, edges
//! into later stages, layers or bands) as they resolve.

use std::collections::HashMap;
use std::fmt;

use crate::{Registry, repeated};

/// A registration mistake, found at build.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KernelError {
    /// Two registrations of `kind` share `id`.
    Duplicate { kind: &'static str, id: String },
    /// `kind` `id` names a `target` kind that has no entry `missing`.
    Unknown { kind: &'static str, id: &'static str, target: &'static str, missing: &'static str },
    /// A mode's sidebar group has entries with different headings.
    Heading { mode: &'static str, group: u16, headings: (Option<&'static str>, Option<&'static str>) },
}

impl fmt::Display for KernelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            KernelError::Duplicate { kind, id } => write!(f, "two {kind}s have the id '{id}'; ids must be unique (rename one)"),
            KernelError::Unknown { kind, id, target, missing } => {
                write!(f, "{kind} '{id}' names {target} '{missing}', which no module registers")
            }
            KernelError::Heading { mode, group, headings } => write!(
                f,
                "sidebar group {group} of mode '{mode}' has entries headed {:?} and {:?}; give a group one heading",
                headings.0, headings.1
            ),
        }
    }
}

impl std::error::Error for KernelError {}

pub(crate) fn registry(reg: &Registry) -> Result<(), Vec<KernelError>> {
    let mut errors = Vec::new();
    let mut unique = |kind: &'static str, ids: Vec<&str>| {
        errors.extend(repeated(ids.into_iter()).into_iter().map(|id| KernelError::Duplicate { kind, id: id.to_owned() }));
    };
    unique("module", reg.modules.clone());
    unique("mode", reg.modes.iter().map(|m| m.id).collect());
    unique("sidebar entry", reg.sidebar.iter().map(|e| e.id).collect());
    unique("page", reg.pages.iter().map(|p| p.id).collect());
    unique("command", reg.commands.iter().map(|c| c.id).collect());
    unique("palette source", reg.sources.iter().map(|p| p.id).collect());
    unique("settings page", reg.settings_pages.iter().map(|p| p.id).collect());
    unique("settings section", reg.sections.iter().map(|x| x.id).collect());
    unique("setting", reg.rows.iter().map(|r| r.id).collect());
    unique("account provider", reg.accounts.iter().map(|a| a.id).collect());
    let mut unknown = |ok: bool, kind, id, target, missing| {
        if !ok {
            errors.push(KernelError::Unknown { kind, id, target, missing });
        }
    };
    for m in &reg.modes {
        unknown(has(reg.pages.iter().map(|p| p.id), m.page), "mode", m.id, "page", m.page);
    }
    for e in &reg.sidebar {
        unknown(has(reg.modes.iter().map(|m| m.id), e.mode), "sidebar entry", e.id, "mode", e.mode);
    }
    for a in &reg.accounts {
        unknown(has(reg.modes.iter().map(|m| m.id), a.mode), "account provider", a.id, "mode", a.mode);
    }
    for x in &reg.sections {
        unknown(has(reg.settings_pages.iter().map(|p| p.id), x.page), "settings section", x.id, "settings page", x.page);
    }
    for r in &reg.rows {
        unknown(has(reg.sections.iter().map(|x| x.id), r.section), "setting", r.id, "settings section", r.section);
    }
    for name in &reg.intents.duplicate_fallbacks {
        errors.push(KernelError::Duplicate { kind: "intent fallback", id: (*name).to_owned() });
    }
    let mut headings: HashMap<(&str, u16), Option<&'static str>> = HashMap::new();
    for e in &reg.sidebar {
        match headings.get(&(e.mode, e.group)) {
            Some(h) if *h != e.heading => errors.push(KernelError::Heading { mode: e.mode, group: e.group, headings: (*h, e.heading) }),
            Some(_) => {}
            None => {
                headings.insert((e.mode, e.group), e.heading);
            }
        }
    }
    if errors.is_empty() { Ok(()) } else { Err(errors) }
}

fn has<'a>(mut ids: impl Iterator<Item = &'a str>, id: &str) -> bool {
    ids.any(|x| x == id)
}
