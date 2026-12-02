//! CSV imports: bets (`/api/imports`) and wallet deposits, withdrawals and rewards (`/api/wallet/imports`). A chosen
//! file is previewed first; importing then sends the exact bytes that were previewed. Imports merge by source ID,
//! keep records missing from later files, and never change history on a preview.

use crate::StreamState;
use ghost_kernel::Shell;
use rune::{El, FileDialogOptions, col, row};
use rune_kit::{Button, ButtonVariant, Kit, SegmentedControl};
use serde_json::Value;
use stream_contract::{AssignedImport, LedgerWorkspace, WalletImportHistory, WalletImportReceipt};

use crate::app::state::{Command, Purpose as AppPurpose, State, Upload, UploadSource};
use crate::app::ui;
use crate::service::client::{ServiceError, UploadFile, parse};

/// What a CSV contains: its form value, its label, and the dashboard's explanation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Bets,
    Deposit,
    Withdrawal,
    Reward,
}

impl Kind {
    pub const ALL: [Kind; 4] = [Kind::Bets, Kind::Deposit, Kind::Withdrawal, Kind::Reward];

    fn label(self) -> &'static str {
        match self {
            Kind::Bets => "Bets",
            Kind::Deposit => "Deposits",
            Kind::Withdrawal => "Withdrawals",
            Kind::Reward => "Rewards",
        }
    }

    fn form(self) -> &'static str {
        match self {
            Kind::Bets => "bets",
            Kind::Deposit => "deposit",
            Kind::Withdrawal => "withdrawal",
            Kind::Reward => "reward",
        }
    }

    fn path(self, commit: bool) -> &'static str {
        match (self, commit) {
            (Kind::Bets, false) => "/api/imports/preview",
            (Kind::Bets, true) => "/api/imports",
            (_, false) => "/api/wallet/preview",
            (_, true) => "/api/wallet/imports",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Purpose {
    /// A preview or commit for the stage generation that asked.
    Preview(u64),
    Save(u64),
    BetHistory,
    WalletHistory,
}

/// What an import reported, in the counts the dashboard shows.
#[derive(Clone, Debug)]
pub struct Counts {
    pub rows: i64,
    pub added: i64,
    pub updated: i64,
    pub retained: i64,
    /// Bets only: the date range and per-status counts the file covers.
    pub detail: Option<String>,
}

impl Counts {
    fn bets(receipt: &AssignedImport) -> Self {
        let summary = &receipt.summary;
        Self {
            rows: summary.rows,
            added: summary.inserted,
            updated: summary.updated,
            retained: summary.unchanged + summary.stale,
            detail: Some(format!(
                "{} to {} · {} complete, {} pending, {} rolled back{}",
                summary.from,
                summary.to,
                summary.complete,
                summary.pending,
                summary.rollback,
                if summary.duplicate_rows > 0 {
                    format!(" · {} repeated rows ignored", summary.duplicate_rows)
                } else {
                    String::new()
                }
            )),
        }
    }

    fn wallet(receipt: &WalletImportReceipt) -> Self {
        let summary = &receipt.summary;
        Self {
            rows: summary.rows,
            added: summary.added,
            updated: summary.updated,
            retained: summary.unchanged + summary.stale,
            detail: None,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub enum Stage {
    #[default]
    Idle,
    /// The file is being read and checked.
    Checking {
        name: String,
    },
    Preview {
        file: UploadFile,
        counts: Counts,
    },
    Saving {
        file: UploadFile,
        counts: Counts,
    },
    Done {
        counts: Counts,
    },
}

#[derive(Default)]
pub struct ImportsPage {
    pub kind: usize,
    pub stage: Stage,
    /// Bumped whenever the stage restarts; answers for an older stage are dropped.
    pub generation: u64,
    pub bets: Option<LedgerWorkspace>,
    pub wallet: Option<WalletImportHistory>,
    pub error: Option<String>,
}

impl ImportsPage {
    fn kind(&self) -> Kind {
        Kind::ALL[self.kind.min(Kind::ALL.len() - 1)]
    }
}

pub fn load(s: &mut State) {
    let call = |purpose, path: &str| {
        Command::Call(crate::app::state::Call {
            purpose: AppPurpose::Imports(purpose),
            method: crate::service::client::Method::Get,
            path: path.into(),
            body: None,
        })
    };
    s.commands
        .send(call(Purpose::BetHistory, "/api/workspace?profile=owner"));
    s.commands.send(call(
        Purpose::WalletHistory,
        "/api/wallet/imports?profile=owner",
    ));
}

fn restart(s: &mut State, stage: Stage) {
    s.imports.generation += 1;
    s.imports.stage = stage;
    s.imports.error = None;
}

fn upload(s: &mut State, commit: bool, file: UploadSource) {
    let kind = s.imports.kind();
    let generation = s.imports.generation;
    let mut fields = vec![("profile".to_string(), "owner".to_string())];
    if kind != Kind::Bets {
        fields.push(("kind".into(), kind.form().into()));
    }
    let purpose = if commit {
        Purpose::Save(generation)
    } else {
        Purpose::Preview(generation)
    };
    s.commands.send(Command::Upload(Upload {
        purpose: AppPurpose::Imports(purpose),
        path: kind.path(commit).into(),
        fields,
        file,
    }));
}

/// A file was chosen: check it without changing history.
pub fn preview(s: &mut State, path: std::path::PathBuf) {
    let name = path
        .file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    restart(s, Stage::Checking { name });
    upload(s, false, UploadSource::Path(path));
}

fn save(s: &mut State) {
    let Stage::Preview { file, counts } = std::mem::take(&mut s.imports.stage) else {
        return;
    };
    s.imports.error = None;
    s.imports.stage = Stage::Saving {
        file: file.clone(),
        counts,
    };
    upload(s, true, UploadSource::Read(file));
}

fn choose(s: &mut State, kind: usize) {
    // A different type discards the preview: the same file must be checked again as that type.
    s.imports.kind = kind;
    restart(s, Stage::Idle);
}

fn counts(kind: Kind, value: Value) -> Result<Counts, ServiceError> {
    match kind {
        Kind::Bets => parse::<AssignedImport>(Ok(value)).map(|receipt| Counts::bets(&receipt)),
        _ => parse::<WalletImportReceipt>(Ok(value)).map(|receipt| Counts::wallet(&receipt)),
    }
}

pub fn receive(s: &mut State, purpose: Purpose, result: Result<Value, ServiceError>) {
    match purpose {
        Purpose::BetHistory => match parse(result) {
            Ok(workspace) => s.imports.bets = Some(workspace),
            Err(error) => s.imports.error = Some(error.message()),
        },
        Purpose::WalletHistory => match parse(result) {
            Ok(history) => s.imports.wallet = Some(history),
            Err(error) => s.imports.error = Some(error.message()),
        },
        // Uploads answer through `uploaded`.
        Purpose::Preview(_) | Purpose::Save(_) => {}
    }
}

/// An upload came back with the bytes that were sent.
pub fn uploaded(
    s: &mut State,
    purpose: Purpose,
    result: Result<(UploadFile, Value), ServiceError>,
) {
    let kind = s.imports.kind();
    let current = s.imports.generation;
    match purpose {
        Purpose::Preview(generation) if generation == current => {
            match result.and_then(|(file, value)| counts(kind, value).map(|counts| (file, counts)))
            {
                Ok((file, counts)) => s.imports.stage = Stage::Preview { file, counts },
                Err(error) => {
                    s.imports.stage = Stage::Idle;
                    s.imports.error = Some(error.message());
                }
            }
        }
        Purpose::Save(generation) if generation == current => {
            match result.and_then(|(_, value)| counts(kind, value)) {
                Ok(counts) => {
                    s.imports.stage = Stage::Done { counts };
                    load(s);
                }
                Err(error) => {
                    // Back to the preview, so the same file can be imported again once the cause is fixed.
                    if let Stage::Saving { file, counts } = std::mem::take(&mut s.imports.stage) {
                        s.imports.stage = Stage::Preview { file, counts };
                    }
                    s.imports.error = Some(error.message());
                }
            }
        }
        _ => {}
    }
}

fn pick_file(s: &mut State, tx: &mut rune::Tx) {
    let label = s.imports.kind().label();
    let options = FileDialogOptions {
        title: format!("Choose a Rainbet {} export", label.to_lowercase()),
        ..Default::default()
    }
    .filter("Rainbet export", &["csv", "txt"]);
    tx.open_file(options, |s: &mut Shell, result, _| {
        let s = s.stream_mut();
        match result {
            Ok(Some(path)) => preview(s, path),
            Ok(None) => {}
            Err(error) => {
                s.imports.error = Some(format!("Could not open the file chooser ({error})."))
            }
        }
    });
}

fn counts_view(k: &Kit, counts: &Counts) -> El {
    let number = |label: &str, value: i64| {
        col()
            .w(120.0)
            .gap(2.0)
            .child(
                rune::text(value.to_string())
                    .font(k.ty.body_medium)
                    .color(k.c.text_base),
            )
            .child(ui::caption(k, label))
    };
    let mut column = col().gap(8.0).child(
        row()
            .gap(12.0)
            .child(number("Records", counts.rows))
            .child(number("New", counts.added))
            .child(number("Updated", counts.updated))
            .child(number("Retained", counts.retained)),
    );
    if let Some(detail) = &counts.detail {
        column = column.child(ui::caption(k, detail.clone()));
    }
    column
}

fn upload_panel(s: &State, k: &Kit) -> El {
    let page = &s.imports;
    let kind = page.kind();
    let labels: Vec<&str> = Kind::ALL.iter().map(|kind| kind.label()).collect();
    let busy = matches!(page.stage, Stage::Checking { .. } | Stage::Saving { .. });
    let mut panel = ui::panel(k)
        .key("import-upload")
        .child(ui::section(k, "Upload CSV"))
        .child(ui::paragraph(
            k,
            "Choose the original file Rainbet exported. Imports merge by record ID: newer revisions replace older ones, and records missing from a later file are kept. Nothing changes until you confirm the preview.",
        ))
        .child(
            SegmentedControl::new(&labels, Some(page.kind))
                .on_pick(|s: &mut Shell, index, _| { let s = s.stream_mut(); choose(s, index) })
                .fit()
.build(k),
        );
    panel = match &page.stage {
        Stage::Idle => panel.child(
            Button::new(format!("Choose {} CSV…", kind.label().to_lowercase()))
                .variant(ButtonVariant::Contrast)
                .on_press_tx(|s: &mut Shell, a0| pick_file(s.stream_mut(), a0))
                .build(k)
                .key("choose-file"),
        ),
        Stage::Checking { name } => panel.child(ui::line(
            k,
            "import-checking",
            format!("Checking every record in {name}…"),
        )),
        Stage::Preview { file, counts } | Stage::Saving { file, counts } => panel
            .child(ui::section(
                k,
                &format!("Review import · {} · {}", kind.label(), file.name),
            ))
            .child(counts_view(k, counts))
            .child(
                row()
                    .gap(8.0)
                    .child(
                        Button::new(if busy {
                            "Importing…".to_string()
                        } else {
                            format!("Import {}", kind.label().to_lowercase())
                        })
                        .variant(ButtonVariant::Contrast)
                        .disabled(busy)
                        .on_press(|s: &mut Shell| save(s.stream_mut()))
                        .build(k)
                        .key("confirm-import"),
                    )
                    .child(
                        Button::new("Cancel")
                            .variant(ButtonVariant::Ghost)
                            .disabled(busy)
                            .on_press(|s: &mut Shell| {
                                let s = s.stream_mut();
                                restart(s, Stage::Idle)
                            })
                            .build(k),
                    ),
            ),
        Stage::Done { counts } => panel
            .child(ui::section(
                k,
                if counts.added + counts.updated > 0 {
                    "Import complete"
                } else {
                    "Already up to date"
                },
            ))
            .child(counts_view(k, counts))
            .child(
                Button::new("Import another file")
                    .variant(ButtonVariant::Outline)
                    .on_press(|s: &mut Shell| {
                        let s = s.stream_mut();
                        restart(s, Stage::Idle)
                    })
                    .build(k)
                    .key("import-another"),
            ),
    };
    if let Some(error) = &page.error {
        panel = panel.child(ui::error_text(k, "import-error", error));
    }
    panel
}

fn history(s: &State, k: &Kit) -> El {
    let mut entries: Vec<(String, String, String)> = Vec::new();
    if let Some(workspace) = &s.imports.bets {
        for log in &workspace.imports {
            let summary = &log.summary;
            entries.push((
                log.imported_at.clone(),
                format!("Bets · {}", log.filename),
                format!(
                    "{} records · {} new · {} updated",
                    summary.rows, summary.inserted, summary.updated
                ),
            ));
        }
    }
    if let Some(wallet) = &s.imports.wallet {
        for log in &wallet.imports {
            let summary = &log.summary;
            let kind = match log.kind.to_string().as_str() {
                "deposit" => "Deposits",
                "withdrawal" => "Withdrawals",
                _ => "Rewards",
            };
            entries.push((
                log.imported_at.clone(),
                format!("{kind} · {}", log.filename),
                format!(
                    "{} records · {} new · {} updated",
                    summary.rows, summary.added, summary.updated
                ),
            ));
        }
    }
    entries.sort_by(|a, b| b.0.cmp(&a.0));
    let mut panel = ui::panel(k).key("import-history").child(ui::section(
        k,
        &format!("Import history ({})", entries.len()),
    ));
    if let Some(workspace) = &s.imports.bets {
        panel = panel.child(ui::caption(
            k,
            format!(
                "{} bets ({} complete, {} pending, {} rolled back) across {} games{}",
                workspace.rows,
                workspace.complete,
                workspace.pending,
                workspace.rollback,
                workspace.games,
                match (&workspace.from, &workspace.to) {
                    (Some(from), Some(to)) => format!(
                        ", {} to {}",
                        &from[..from.len().min(10)],
                        &to[..to.len().min(10)]
                    ),
                    _ => String::new(),
                }
            ),
        ));
    }
    if entries.is_empty() {
        return panel.child(ui::paragraph(k, "Nothing imported yet."));
    }
    for (at, title, detail) in entries {
        panel = panel.child(
            col()
                .w_full()
                .gap(2.0)
                .child(ui::line(k, "import-log", title))
                .child(ui::caption(k, format!("{} · {detail}", ui::moment(&at)))),
        );
    }
    panel
}

pub fn view(s: &State, k: &Kit) -> El {
    col()
        .w_full()
        .gap(16.0)
        .child(upload_panel(s, k))
        .child(history(s, k))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn last_upload(s: &State) -> Upload {
        match s.commands.sent.last() {
            Some(Command::Upload(upload)) => upload.clone(),
            other => panic!("expected an upload, got {other:?}"),
        }
    }

    fn bets_receipt() -> Value {
        json!({ "profileId": "owner", "summary": {
            "rows": 3, "inserted": 2, "updated": 1, "unchanged": 0, "stale": 0, "duplicateRows": 0,
            "from": "2026-11-07", "to": "2026-11-09", "complete": 3, "pending": 0, "rollback": 0, "currencies": []
        }})
    }

    #[test]
    fn previews_then_imports_the_same_bytes() {
        let mut s = State::default();
        preview(&mut s, "/exports/bets.csv".into());
        let sent = last_upload(&s);
        assert_eq!(sent.path, "/api/imports/preview");
        assert_eq!(sent.file, UploadSource::Path("/exports/bets.csv".into()));
        let file = UploadFile {
            name: "bets.csv".into(),
            bytes: b"ID,Game\n".to_vec(),
        };
        let AppPurpose::Imports(purpose) = sent.purpose else {
            panic!("purpose")
        };
        uploaded(&mut s, purpose, Ok((file.clone(), bets_receipt())));
        assert!(matches!(&s.imports.stage, Stage::Preview { counts, .. } if counts.added == 2));
        save(&mut s);
        let commit = last_upload(&s);
        assert_eq!(commit.path, "/api/imports");
        assert_eq!(commit.file, UploadSource::Read(file));
    }

    #[test]
    fn wallet_imports_name_their_kind_and_a_type_change_discards_the_preview() {
        let mut s = State::default();
        choose(&mut s, 1);
        preview(&mut s, "/exports/deposits.csv".into());
        let sent = last_upload(&s);
        assert_eq!(sent.path, "/api/wallet/preview");
        assert!(sent.fields.contains(&("kind".into(), "deposit".into())));
        choose(&mut s, 2);
        let AppPurpose::Imports(purpose) = sent.purpose else {
            panic!("purpose")
        };
        let late = json!({ "profileId": "owner", "kind": "deposit", "summary": { "added": 1, "updated": 0, "unchanged": 0, "stale": 0, "rows": 1 } });
        uploaded(
            &mut s,
            purpose,
            Ok((
                UploadFile {
                    name: "d.csv".into(),
                    bytes: Vec::new(),
                },
                late,
            )),
        );
        assert!(matches!(s.imports.stage, Stage::Idle));
    }
}
