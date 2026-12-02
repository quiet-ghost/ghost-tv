//! Channels' avatars: which image a card's channel has (`media_ui::avatar` draws it round).

use crate::app::App;
use media_core::Platform;
use media_core::Video;
use rune::El;
use rune_kit::Kit;

/// The image for `v`'s channel, drawn `pt` points across: a Twitch channel's from Helix at the
/// size Twitch serves closest above it, a YouTube video's from its feed (or `details`'s, when
/// the watch page has them).
pub fn url_for(s: &App, v: &Video, pt: f32, details: Option<&str>) -> Option<String> {
    match &v.platform {
        Platform::TwitchLive { login } => {
            let scale = s.thumbs.as_ref().map_or(2.0, ghost_images::Images::scale);
            s.twitch.avatar(login).map(|url| ghost_module_twitch::helix::avatar_sized(url, pt * scale))
        }
        Platform::YouTube => details.or(v.channel_avatar.as_deref()).map(str::to_owned),
    }
}

/// A round avatar `size` points across.
pub fn round(s: &App, url: Option<&str>, name: &str, size: f32, k: &Kit) -> El {
    media_ui::avatar::round(s.thumbs.as_ref(), url, name, size, k)
}

#[cfg(test)]
mod tests {
    use super::url_for;
    use crate::app::App;

    #[test]
    fn twitch_avatars_come_from_helix_sized_and_youtubes_from_the_feed() {
        let mut s = App::new();
        let stream = ghost_module_twitch::channel_video("ahmpy");
        assert_eq!(url_for(&s, &stream, 36.0, None), None, "not fetched yet: the initial");
        s.twitch.set_avatar("ahmpy", "https://static-cdn.jtvnw.net/jtv_user_pictures/a-profile_image-300x300.png");
        // No thumbnail cache in tests: a 2x display is assumed.
        assert_eq!(url_for(&s, &stream, 36.0, None).as_deref(), Some("https://static-cdn.jtvnw.net/jtv_user_pictures/a-profile_image-150x150.png"));
        let mut video = crate::app::sample_videos().remove(0);
        assert_eq!(url_for(&s, &video, 36.0, None), None);
        video.channel_avatar = Some("https://yt3.ggpht.com/feed".into());
        assert_eq!(url_for(&s, &video, 36.0, None).as_deref(), Some("https://yt3.ggpht.com/feed"));
        assert_eq!(url_for(&s, &video, 40.0, Some("https://yt3.ggpht.com/details")).as_deref(), Some("https://yt3.ggpht.com/details"));
    }
}
