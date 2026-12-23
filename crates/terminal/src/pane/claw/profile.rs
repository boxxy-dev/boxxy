//! How the user appears in their own conversations.

use std::sync::LazyLock;

use boxxy_claw_ui::character_style::{DEFAULT_USER_COLOR, Speaker};
use boxxy_settings::UserProfile;
use nix::unistd::{Uid, User};
use rune::hex;

/// The account's full name, or else its login name.
static ACCOUNT_NAME: LazyLock<String> = LazyLock::new(|| {
    let Ok(Some(user)) = User::from_uid(Uid::current()) else {
        return "You".to_string();
    };
    let gecos = user.gecos.to_string_lossy();
    let full = gecos.split(',').next().unwrap_or_default().trim();
    if full.is_empty() {
        user.name
    } else {
        full.to_string()
    }
});

/// The picture is left out; the timeline looks it up when it draws.
pub(in crate::pane) fn user_speaker(profile: &UserProfile) -> Speaker {
    let name = profile.display_name.trim();
    Speaker {
        name: if name.is_empty() {
            ACCOUNT_NAME.clone()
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
