//! Preferences Page 13: About (app identity and links, Boxxy News, Asset Updates, Telemetry).

use std::sync::LazyLock;

use boxxy_assets::image::{ThumbnailSpec, generate_thumbnail};
use boxxy_core_widgets::TactileTone;
use boxxy_themes::{boxxy_tokens, type_scale};
use rune::{Pixels, col, el, text};
use rune_kit::Kit;

use crate::ui::controls::{
    pref_action_row, pref_card, pref_group_with_desc, pref_plain_row, pref_press_row,
    pref_switch_row,
};
use crate::ui::page::{PrefPage, PrefRow};
use crate::ui::{PreferencesAction, PreferencesHostSignal, PreferencesUiState};

const LOGO_SIZE: f32 = 128.0;
const FULL_VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), "+", env!("GIT_HASH"));

static VERSION_LABEL: LazyLock<String> =
    LazyLock::new(|| version_label(FULL_VERSION, boxxy_sys_utils::detect_package_type()));

static LOGO: LazyLock<Option<Pixels>> = LazyLock::new(|| {
    let png = boxxy_gpa::png_asset("dev.boxxy.BoxxyTerminal")?;
    let thumb = generate_thumbnail(png, ThumbnailSpec::new(256, 256)).ok()?;
    Some(Pixels::from_shared(
        thumb.thumb_width,
        thumb.thumb_height,
        thumb.rgba_bytes.into(),
    ))
});

fn version_label(full_version: &str, channel: &str) -> String {
    format!("{full_version} ({channel})")
}

#[must_use]
pub fn about_page<S: 'static>(
    state: &PreferencesUiState,
    kit: &Kit,
    on_action: impl Fn(&mut S, PreferencesAction) + Clone + 'static,
) -> PrefPage {
    let s = &state.settings;
    let link = |key: &str, title: &str, url: &'static str| {
        link_row(key, title, url, kit, on_action.clone())
    };
    let on_copy = on_action.clone();
    let on_news = on_action.clone();
    let on_auto_check = on_action.clone();
    let on_check_now = on_action.clone();
    let on_telemetry = on_action.clone();

    PrefPage::new(22.0)
        .top(logo(kit))
        .child(pref_card(
            "pref-about-app",
            vec![
                pref_press_row(
                    "pref-about-version",
                    "Version",
                    Some(&VERSION_LABEL),
                    icon("boxxy-edit-copy-symbolic", kit),
                    kit,
                    move |st: &mut S, tx| {
                        tx.copy(FULL_VERSION);
                        on_copy(
                            st,
                            PreferencesAction::ShowToast("Version copied to clipboard".to_string()),
                        );
                    },
                )
                .keywords("commit git hash"),
                pref_plain_row("Developer", "Mii", kit).keywords("author"),
                pref_plain_row("License", env!("CARGO_PKG_LICENSE"), kit),
                link("pref-about-website", "Website", "https://boxxy.dev"),
                link(
                    "pref-about-changelogs",
                    "Changelogs",
                    "https://boxxy.dev/releases/",
                )
                .keywords("changelog whats new"),
                link(
                    "pref-about-issues",
                    "Report an Issue",
                    "https://github.com/boxxy-dev/boxxy/issues",
                )
                .keywords("bug github"),
            ],
        ))
        .child(pref_group_with_desc(
            "Boxxy News",
            Some("Occasional release highlights, feature announcements, and community updates from the Boxxy project."),
            vec![
                pref_switch_row(
                    "pref-enable-broadcasts",
                    "News Notifications",
                    Some("Show an in-app notification when new announcements are published."),
                    s.enable_broadcasts,
                    kit,
                    move |st: &mut S| on_news(st, PreferencesAction::ToggleBroadcasts),
                )
                .keywords("broadcasts updates"),
                link(
                    "pref-about-news-web",
                    "Read News on Web",
                    "https://boxxy.dev/news/",
                )
                .keywords("broadcasts announcements updates"),
            ],
        ))
        .child(pref_group_with_desc(
            "Asset Updates",
            Some("Keep installed Boxxy Store packages and user-space desktop integrations up to date."),
            vec![
                pref_switch_row(
                    "pref-asset-update-checks",
                    "Automatic Asset Update Checks",
                    Some("Show an in-app notification when installed Store characters or desktop integrations have updates."),
                    s.enable_asset_update_checks,
                    kit,
                    move |st: &mut S| on_auto_check(st, PreferencesAction::ToggleAssetUpdateChecks),
                )
                .keywords("gnome mcp companion plugins themes skills"),
                pref_action_row(
                    "pref-check-asset-updates-now",
                    "Check for Asset Updates",
                    Some("Review and apply available updates across Store characters and desktop integrations."),
                    "Check Now…",
                    TactileTone::Default,
                    kit,
                    move |st: &mut S| {
                        on_check_now(
                            st,
                            PreferencesAction::HostSignal(PreferencesHostSignal::CheckAssetUpdates),
                        );
                    },
                )
                .keywords("gnome mcp companion plugins themes skills"),
            ],
        ))
        .child(pref_group_with_desc(
            "Telemetry",
            Some("During the Preview Phase, telemetry helps us identify performance issues and improve AI accuracy. Help us improve Boxxy by sharing anonymous usage statistics."),
            vec![
                pref_switch_row(
                    "pref-enable-telemetry",
                    "Anonymous Usage Data",
                    Some("No PII, paths, or prompt text are ever collected."),
                    s.enable_telemetry,
                    kit,
                    move |st: &mut S| on_telemetry(st, PreferencesAction::ToggleTelemetry),
                )
                .keywords("privacy metrics analytics"),
                link(
                    "pref-about-live-stats",
                    "View Live Statistics",
                    "https://boxxy.dev/live",
                )
                .keywords("metrics"),
            ],
        ))
}

fn logo(kit: &Kit) -> PrefRow {
    let mut picture = el().size(LOGO_SIZE, LOGO_SIZE).a11y_hidden();
    if let Some(pixels) = LOGO.as_ref() {
        picture = picture.pixels(pixels);
    }
    PrefRow::new(
        col()
            .key("pref-about-logo")
            .w_full()
            .items_center()
            .gap(12.0)
            .py(12.0)
            .child(picture)
            .child(
                text("Boxxy Terminal")
                    .font(type_scale::TITLE_1)
                    .color(boxxy_tokens(kit).window_fg),
            ),
        "",
    )
}

fn icon(name: &str, kit: &Kit) -> rune::El {
    boxxy_gpa::icon_el(name, 15.0, boxxy_tokens(kit).card_fg.alpha(0.85))
}

fn link_row<S: 'static>(
    key: &str,
    title: &str,
    url: &'static str,
    kit: &Kit,
    on_action: impl Fn(&mut S, PreferencesAction) + 'static,
) -> PrefRow {
    pref_press_row(
        key,
        title,
        Some(url),
        icon("boxxy-external-link-symbolic", kit),
        kit,
        move |st: &mut S, _| {
            on_action(
                st,
                PreferencesAction::HostSignal(PreferencesHostSignal::OpenUrl(url)),
            );
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_version_names_its_channel() {
        assert_eq!(
            version_label("2.0.0+abc1234", "flatpak"),
            "2.0.0+abc1234 (flatpak)"
        );
    }
}
