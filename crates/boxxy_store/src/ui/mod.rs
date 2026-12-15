//! GTK4 / Libadwaita Boxxy Store browser dialog (`Characters`, `Themes`, `Skills`, and `Asset Updates`).

mod banner;
mod common;
mod detail;
mod dialog;
mod skill_detail;
mod skills;
mod theme_detail;
mod theme_preview;
mod themes;
mod updates;

pub use common::{
    ApplyNamedThemeFn, QueryActiveThemeFn, QuerySkillEnabledFn, SetSkillEnabledFn,
    SkillsChangedFn, StoreSkillHost, StoreThemeHost, ThemesChangedFn,
};
pub use dialog::BoxxyStoreDialog;
pub use theme_preview::ThemeMiniPreview;
