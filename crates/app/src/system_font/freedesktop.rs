//! Where each Linux and BSD desktop keeps its interface font. To support another desktop, add its
//! `XDG_CURRENT_DESKTOP` name and its sources, best first, to [`sources_for`].

use std::path::{Path, PathBuf};

use super::{InterfaceFont, Source};

/// Folders desktops keep their settings in, most important first.
pub(super) struct ConfigDirs {
    pub(super) user: PathBuf,
    pub(super) system: Vec<PathBuf>,
}

impl ConfigDirs {
    fn from_env() -> Self {
        let absolute = |name: &str| {
            std::env::var_os(name)
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
        };
        // Flatpak points `XDG_CONFIG_HOME` at the app's own folder and gives the desktop's here.
        let user = absolute("HOST_XDG_CONFIG_HOME")
            .or_else(|| absolute("XDG_CONFIG_HOME"))
            .or_else(|| absolute("HOME").map(|home| home.join(".config")))
            .unwrap_or_default();
        let system = std::env::var_os("XDG_CONFIG_DIRS")
            .filter(|dirs| !dirs.is_empty())
            .map_or_else(
                || vec![PathBuf::from("/etc/xdg")],
                |dirs| {
                    std::env::split_paths(&dirs)
                        .filter(|path| path.is_absolute())
                        .collect()
                },
            );
        Self { user, system }
    }

    /// `relative` in the user's folder, then in each system folder.
    fn files(
        &self,
        relative: &'static str,
        parse: fn(&str) -> Option<InterfaceFont>,
    ) -> impl Iterator<Item = Source> {
        std::iter::once(&self.user)
            .chain(&self.system)
            .map(move |dir| file(dir, relative, parse))
    }
}

fn file(dir: &Path, relative: &str, parse: fn(&str) -> Option<InterfaceFont>) -> Source {
    Source::File {
        path: dir.join(relative),
        parse,
    }
}

pub(super) fn sources() -> Vec<Source> {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    sources_for(&desktop, &ConfigDirs::from_env())
}

/// The sources for an `XDG_CURRENT_DESKTOP` value such as `ubuntu:GNOME`.
pub(super) fn sources_for(current_desktop: &str, dirs: &ConfigDirs) -> Vec<Source> {
    for name in current_desktop.split(':') {
        let mut sources = Vec::new();
        match name.to_ascii_lowercase().as_str() {
            "kde" => {
                sources.push(Source::Portal {
                    namespace: "org.kde.kdeglobals.General",
                    key: "font",
                    parse: from_qt,
                });
                sources.push(file(&dirs.user, "kdeglobals", from_kdeglobals));
                // The current global theme's defaults.
                sources.push(file(&dirs.user, "kdedefaults/kdeglobals", from_kdeglobals));
                sources.extend(
                    dirs.system
                        .iter()
                        .map(|d| file(d, "kdeglobals", from_kdeglobals)),
                );
                sources.push(Source::Assumed {
                    family: "Noto Sans",
                    size_pt: Some(10.0),
                });
                // GNOME's key would only hold a copy, possibly a stale one.
                return sources;
            }
            "cosmic" => {
                sources.push(file(
                    &dirs.user,
                    "cosmic/com.system76.CosmicTk/v1/interface_font",
                    from_cosmic,
                ));
                sources.push(Source::Assumed {
                    family: "Open Sans",
                    size_pt: None,
                });
                return sources;
            }
            "lxqt" => sources.extend(dirs.files("lxqt/lxqt.conf", from_lxqt)),
            "xfce" => sources
                .extend(dirs.files("xfce4/xfconf/xfce-perchannel-xml/xsettings.xml", from_xfce)),
            "x-cinnamon" | "cinnamon" => {
                sources.push(Source::GSettings {
                    schema: "org.cinnamon.desktop.interface",
                });
            }
            "mate" => sources.push(Source::GSettings {
                schema: "org.mate.interface",
            }),
            _ => continue,
        }
        sources.extend(gtk_sources(dirs));
        return sources;
    }
    gtk_sources(dirs)
}

/// What GTK apps use: GNOME, Budgie, Pantheon, and window managers such as Sway and Hyprland.
fn gtk_sources(dirs: &ConfigDirs) -> Vec<Source> {
    let mut sources = vec![Source::Portal {
        namespace: "org.gnome.desktop.interface",
        key: "font-name",
        parse: InterfaceFont::from_pango,
    }];
    sources.push(file(&dirs.user, "gtk-4.0/settings.ini", from_gtk_ini));
    sources.push(file(&dirs.user, "gtk-3.0/settings.ini", from_gtk_ini));
    sources
}

/// Parses `QFont::toString()`, such as `Noto Sans,10,-1,5,400,0,0,0,0,0`: family, points, pixels.
pub(super) fn from_qt(value: &str) -> Option<InterfaceFont> {
    let mut fields = value.trim().trim_matches('"').split(',').map(str::trim);
    let family = fields.next()?;
    let mut size = || {
        fields
            .next()
            .and_then(|f| f.parse::<f32>().ok())
            .filter(|s| *s > 0.0)
    };
    let (points, pixels) = (size(), size());
    InterfaceFont::new(family, points.or_else(|| pixels.map(|px| px * 72.0 / 96.0)))
}

pub(super) fn from_kdeglobals(text: &str) -> Option<InterfaceFont> {
    ini_value(text, "General", "font").and_then(from_qt)
}

pub(super) fn from_lxqt(text: &str) -> Option<InterfaceFont> {
    ini_value(text, "Qt", "font").and_then(from_qt)
}

pub(super) fn from_gtk_ini(text: &str) -> Option<InterfaceFont> {
    ini_value(text, "Settings", "gtk-font-name").and_then(InterfaceFont::from_pango)
}

/// Finds `family: "Open Sans"` in COSMIC's RON. COSMIC has no interface font size.
pub(super) fn from_cosmic(text: &str) -> Option<InterfaceFont> {
    let (_, rest) = text.split_once("family:")?;
    let family = rest.trim_start().strip_prefix('"')?.split('"').next()?;
    InterfaceFont::new(family, None)
}

/// Finds `<property name="FontName" type="string" value="Sans 10"/>`.
pub(super) fn from_xfce(text: &str) -> Option<InterfaceFont> {
    let (_, rest) = text.split_once("name=\"FontName\"")?;
    let (tag, _) = rest.split_once('>')?;
    let (_, value) = tag.split_once("value=\"")?;
    InterfaceFont::from_pango(value.split('"').next()?)
}

/// The value of `key` in `[section]`. KDE may mark a locked key as `key[$i]`.
fn ini_value<'a>(text: &'a str, section: &str, key: &str) -> Option<&'a str> {
    let mut in_section = false;
    for line in text.lines().map(str::trim) {
        if let Some(name) = line.strip_prefix('[') {
            in_section = name.strip_suffix(']') == Some(section);
        } else if in_section
            && let Some((name, value)) = line.split_once('=')
            && name.split('[').next().unwrap_or_default().trim() == key
        {
            return Some(value.trim());
        }
    }
    None
}
