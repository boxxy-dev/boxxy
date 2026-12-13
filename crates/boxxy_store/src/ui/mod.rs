//! GTK4 / Libadwaita Boxxy Store browser dialog (`Characters`, `Themes`, and `Asset Updates`).

mod banner;
mod common;
mod detail;
mod dialog;
mod theme_detail;
mod theme_preview;
mod themes;
mod updates;

pub use common::{ApplyNamedThemeFn, QueryActiveThemeFn, StoreThemeHost, ThemesChangedFn};
pub use dialog::BoxxyStoreDialog;
pub use theme_preview::ThemeMiniPreview;
