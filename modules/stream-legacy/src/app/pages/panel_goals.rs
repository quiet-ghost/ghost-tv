//! Home's Goals panel: the channel's active creator goals with their progress, as the service words them. Goals are
//! made and changed on Twitch's creator dashboard, which the panel links to.

use crate::StreamState;
use ghost_kernel::Shell;
use rune::{Color, El, col, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit};
use stream_contract::{
    TwitchStreamGoal, TwitchStreamGoalType, TwitchStreamSnapshot,
    TwitchStreamSnapshotGoals as Goals,
};

use crate::app::{icons, theme, ui};

/// Twitch's creator dashboard page where the channel's goals are made.
pub fn dashboard_url(login: &str) -> String {
    format!("https://dashboard.twitch.tv/u/{login}/viewer-rewards/goals")
}

fn tone(k: &Kit, kind: TwitchStreamGoalType) -> Color {
    let r = theme::rose();
    match kind {
        TwitchStreamGoalType::Follower => r.love,
        TwitchStreamGoalType::Subscription
        | TwitchStreamGoalType::SubscriptionCount
        | TwitchStreamGoalType::NewSubscription
        | TwitchStreamGoalType::NewSubscriptionCount => r.iris,
        TwitchStreamGoalType::NewBit | TwitchStreamGoalType::NewCheerer => r.foam,
        TwitchStreamGoalType::Other => k.c.text_muted,
    }
}

/// One goal: its words, how far along it is, and the bar.
fn goal(k: &Kit, goal: &TwitchStreamGoal) -> El {
    let tone = tone(k, goal.type_);
    col()
        .key(format!("goal-{}", goal.id.as_str()))
        .w_full()
        .gap(4.0)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    text(goal.description.as_str())
                        .font(k.ty.ui_medium)
                        .color(k.c.text_base)
                        .truncate()
                        .grow(1.0)
                        .min_w(0.0),
                )
                .child(text(goal.percent.as_str()).font(k.ty.ui_medium).color(tone)),
        )
        .child(ui::note(
            k,
            format!("{} · {}", goal.label.as_str(), goal.progress.as_str()),
        ))
        .child(
            row().w_full().h(6.0).radius(3.0).fill(k.c.layer_02).child(
                row()
                    .w_frac(goal.fraction.clamp(0.0, 1.0) as f32)
                    .h_full()
                    .radius(3.0)
                    .fill(tone),
            ),
        )
}

/// The goals, or why there are none, then where to make them.
pub fn body(k: &Kit, snapshot: Option<&TwitchStreamSnapshot>) -> El {
    let Some(snapshot) = snapshot else {
        return ui::note(k, "Reading your channel from Twitch…");
    };
    let mut body = col().w_full().gap(14.0).key("goals");
    body = match &snapshot.goals {
        Goals::Unavailable { message } => {
            body.child(ui::error_text(k, "goals-unavailable", message))
        }
        Goals::Ready { value } if value.is_empty() => body.child(ui::note(
            k,
            "No goals are running. Followers, subs and bits goals show here with their progress.",
        )),
        Goals::Ready { value } => value
            .iter()
            .fold(body, |body, item| body.child(goal(k, item))),
    };
    let url = dashboard_url(snapshot.login.as_str());
    body.child(
        row()
            .w_full()
            .gap(8.0)
            .center_y()
            .child(
                ui::caption(k, "Goals are created on Twitch.")
                    .wrap()
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0),
            )
            .child(
                Button::new("Creator dashboard")
                    .icon(&icons::EXTERNAL)
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Regular)
                    .on_press_tx(move |s: &mut Shell, tx| {
                        let s = s.stream_mut();
                        if tx.open_url(&url).is_err() {
                            s.notice = Some(format!("Could not open the browser. Visit {url}."));
                        }
                    })
                    .build(k)
                    .key("goals-dashboard"),
            ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const SNAPSHOT: &str =
        include_str!("../../../../../crates/stream-contract/tests/fixtures/stream-snapshot.json");

    #[test]
    fn the_fixture_lists_goals_oldest_first_and_links_to_the_creator_dashboard() {
        let snapshot: TwitchStreamSnapshot = serde_json::from_str(SNAPSHOT).expect("snapshot");
        let Goals::Ready { value } = &snapshot.goals else {
            panic!("goals are ready in the fixture");
        };
        let kinds: Vec<TwitchStreamGoalType> = value.iter().map(|goal| goal.type_).collect();
        assert_eq!(
            kinds,
            [
                TwitchStreamGoalType::Follower,
                TwitchStreamGoalType::SubscriptionCount
            ]
        );
        assert!(
            value
                .iter()
                .all(|goal| (0.0..=1.0).contains(&goal.fraction))
        );
        assert_eq!(
            dashboard_url("sampleviewer"),
            "https://dashboard.twitch.tv/u/sampleviewer/viewer-rewards/goals"
        );
    }
}
