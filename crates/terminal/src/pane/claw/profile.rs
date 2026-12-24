//! How the user appears in their own conversations.

use boxxy_claw_ui::character_style::{DEFAULT_USER_COLOR, Speaker};
use boxxy_settings::UserProfile;
use rune::hex;

/// The picture is left out; the timeline looks it up when it draws.
pub(in crate::pane) fn user_speaker(profile: &UserProfile) -> Speaker {
    let name = profile.display_name.trim();
    Speaker {
        name: if name.is_empty() {
            boxxy_sys_utils::account_name().to_string()
        } else {
            name.to_string()
        },
        color_hex: profile
            .color
            .clone()
            .filter(|c| hex(c).is_some())
            .unwrap_or_else(|| DEFAULT_USER_COLOR.to_string()),
        avatar: None,
    }
}
