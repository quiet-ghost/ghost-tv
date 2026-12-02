//! What the YouTube module (`ghost_module_youtube`) asks of this window: where its state and the
//! feed on screen are (the app holds them), and the window's navigation, player, Connect dialog,
//! search field and settings. It shrinks as those move into the shell's slots.

use crate::connect::Service;
use crate::feed::{Feed, Source};
use crate::shell::AppState;
use ghost_module_youtube::Window;
use rune::{TextEdit, Tx};

pub const WINDOW: Window = Window {
    state: |s| &s.app().youtube,
    feed: |s| s.app().feed.as_ref().and_then(Feed::youtube),
    images: |s| s.app().thumbs.as_ref(),
    kit: crate::ui::kit,
    open: |s, page| s.app_mut().open(Source::YouTube(page)),
    selected: |s, page| crate::ui::on_page(s.app(), &Source::YouTube(page.clone())),
    search: |s, query, tx| search_for(s.app_mut(), query, tx),
    cards: crate::ui::grid::CARDS,
    more: crate::ui::grid::MORE,
    connect: |s| s.app_mut().open_connect(Some(Service::YouTube)),
    sign_out: |s| s.app_mut().sign_out(),
    cancel_sign_in: |s| s.app_mut().cancel_sign_in(),
    catalog: |s, _, tx| {
        let changed = crate::app::poll_catalog(s.app_mut(), tx);
        crate::app::deliver_reads(s, tx) || changed
    },
    sign_in: |s, _, tx| crate::app::poll_sign_in(s.app_mut(), tx),
    bot_check: |s| s.app().settings.account_on_bot_check,
    toggle_bot_check: |s| s.app_mut().toggle_account_on_bot_check(),
    bot_check_control: crate::ui::settings::controls::account_on_bot_check,
    identity: crate::ui::settings::identity,
    account_button: crate::ui::settings::account_button,
};

/// "… None saved." or "… 3 saved."
pub fn saved(description: &str, n: usize) -> String {
    match n {
        0 => format!("{description} None saved."),
        n => format!("{description} {n} saved."),
    }
}

/// Searches for `query` (YouTube's search, or in Twitch mode `App::submit_search`'s Twitch one):
/// both modules' palette search rows run it.
pub fn search_for(s: &mut crate::app::App, query: &str, tx: &mut Tx) {
    s.search = TextEdit::new(query);
    s.submit_search();
    tx.blur();
}
