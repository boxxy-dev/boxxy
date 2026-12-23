use super::*;

fn font(family: &str, size_pt: f32) -> InterfaceFont {
    InterfaceFont::new(family, Some(size_pt)).unwrap()
}

#[test]
fn interface_font_is_parsed_from_pango_descriptions() {
    for (description, family, scale) in [
        ("Lexend 11", "Lexend", 1.0),
        ("Adwaita Sans 16.5", "Adwaita Sans", 1.5),
        ("Ubuntu Sans Semi-Bold Italic 11", "Ubuntu Sans", 1.0),
        ("Source Sans 3 11", "Source Sans 3", 1.0),
        ("Noto Sans, Bold 22", "Noto Sans", 2.0),
        ("Cantarell", "Cantarell", 1.0),
        ("Cantarell Bold 11 @wght=700", "Cantarell", 1.0),
        (
            "Material Symbols Outlined Thin 11 @opsz=20,wght=100",
            "Material Symbols Outlined",
            1.0,
        ),
    ] {
        let font = InterfaceFont::from_pango(description).unwrap();
        assert_eq!(font.family.as_deref(), Some(family), "{description}");
        assert!((font.scale() - scale).abs() < 1e-4, "{description}");
    }
    assert_eq!(InterfaceFont::from_pango("  "), None);
    assert_eq!(font("Lexend", 11.0).sans_families(), "\"Lexend\", Inter");
    assert_eq!(InterfaceFont::default().sans_families(), "Inter");
}

#[test]
fn cached_description_round_trips() {
    for original in [
        font("Lexend", 10.5),
        font("Source Sans 3", 11.0),
        font("Arial Black", 9.0),
        InterfaceFont::new("Source Sans 3", None).unwrap(),
        InterfaceFont::new("Arial Black", None).unwrap(),
    ] {
        assert_eq!(
            InterfaceFont::from_pango(&original.to_string()),
            Some(original)
        );
    }
}

#[test]
fn a_lesser_source_waits_for_a_better_one() {
    let (kde, file) = (font("Lexend", 10.0), font("Noto Sans", 10.0));
    let found = Answer::Found;
    assert_eq!(best(&[Answer::Pending, found(file.clone())], false), None);
    assert_eq!(
        best(&[Answer::Pending, found(file.clone())], true),
        Some((1, &file))
    );
    assert_eq!(
        best(&[Answer::Missing, found(file.clone())], false),
        Some((1, &file))
    );
    assert_eq!(
        best(&[found(kde.clone()), found(file)], false),
        Some((0, &kde))
    );
    assert_eq!(best(&[Answer::Pending, Answer::Missing], true), None);
}

#[cfg(all(unix, not(target_os = "macos")))]
mod freedesktop_sources {
    use super::super::freedesktop::*;
    use super::*;

    fn dirs(user: &std::path::Path) -> ConfigDirs {
        ConfigDirs {
            user: user.to_path_buf(),
            system: vec![user.join("system")],
        }
    }

    fn first_portal(desktop: &str) -> Option<&'static str> {
        sources_for(desktop, &dirs("/config".as_ref()))
            .iter()
            .find_map(|s| match s {
                Source::Portal { namespace, .. } => Some(*namespace),
                _ => None,
            })
    }

    #[test]
    fn desktop_formats_are_parsed() {
        for (parsed, expected) in [
            (
                from_qt("Lexend,10,-1,5,400,0,0,0,0,0,0,0,0,0,0,1,,0,0"),
                font("Lexend", 10.0),
            ),
            (
                from_qt("Noto Sans,-1,16,5,50,0,0,0,0,0"),
                font("Noto Sans", 12.0),
            ),
            (
                from_kdeglobals(
                    "[KDE]\nfont=Wrong,9\n\n[General]\nfixed=Hack,9\nfont[$i]=Inter,12,-1\n",
                ),
                font("Inter", 12.0),
            ),
            (
                from_lxqt("[Qt]\nfont=\"Ubuntu,11,-1,5,50,0,0,0,0,0\"\n"),
                font("Ubuntu", 11.0),
            ),
            (
                from_gtk_ini("[Settings]\ngtk-font-name=Noto Sans,  10\n"),
                font("Noto Sans", 10.0),
            ),
            (
                from_xfce(
                    r#"<property name="Gtk"><property name="FontName" type="string" value="Sans 10"/>
                    <property name="MonospaceFontName" type="string" value="Mono 9"/>"#,
                ),
                font("Sans", 10.0),
            ),
            (
                from_cosmic("(\n    family: \"Open Sans\",\n    weight: Normal,\n)"),
                InterfaceFont::new("Open Sans", None).unwrap(),
            ),
        ] {
            assert_eq!(parsed, Some(expected));
        }
        assert_eq!(from_kdeglobals("[General]\nColorScheme=Breeze\n"), None);
        assert_eq!(
            from_xfce(r#"<property name="FontName" type="empty"/>"#),
            None
        );
        assert_eq!(from_cosmic("()"), None);
    }

    #[test]
    fn each_desktop_asks_its_own_settings_first() {
        assert_eq!(first_portal("KDE"), Some("org.kde.kdeglobals.General"));
        assert_eq!(first_portal("COSMIC"), None);
        for desktop in [
            "ubuntu:GNOME",
            "Budgie:GNOME",
            "sway",
            "Hyprland",
            "",
            "XFCE",
            "MATE",
        ] {
            assert_eq!(
                first_portal(desktop),
                Some("org.gnome.desktop.interface"),
                "{desktop}"
            );
        }
        let first = |desktop| sources_for(desktop, &dirs("/config".as_ref())).remove(0);
        assert!(matches!(first("XFCE"), Source::File { .. }));
        assert!(matches!(first("LXQt"), Source::File { .. }));
        assert!(matches!(first("X-Cinnamon"), Source::GSettings { .. }));
    }

    #[test]
    fn settings_files_are_followed_when_no_portal_answers() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("kdeglobals");
        let sources = sources_for("KDE", &dirs(tmp.path()));
        let (send, receive) = mpsc::channel();
        let (applied, fonts) = mpsc::channel();
        let sender = send.clone();
        std::thread::spawn(move || {
            run(
                &sources,
                &sender,
                &receive,
                Duration::from_millis(50),
                |font| {
                    applied.send(font.clone()).ok();
                },
            );
        });
        let wait_for = |expected: InterfaceFont| {
            let deadline = Instant::now() + Duration::from_secs(10);
            while fonts.recv_timeout(deadline - Instant::now()).unwrap() != expected {}
        };
        wait_for(font("Noto Sans", 10.0));

        // The watch starts just after the first font is applied.
        std::thread::sleep(Duration::from_millis(300));
        let replacement = tmp.path().join("kdeglobals.new");
        std::fs::write(&replacement, "[General]\nfont=Lexend,12,-1\n").unwrap();
        std::fs::rename(&replacement, &path).unwrap();
        wait_for(font("Lexend", 12.0));

        send.send(Message::Portal(0, Some(font("Inter", 9.0))))
            .unwrap();
        wait_for(font("Inter", 9.0));
    }
}
