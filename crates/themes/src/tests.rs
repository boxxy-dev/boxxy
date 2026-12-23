use super::*;

#[test]
fn compiles_and_loads_builtin_palettes() {
    let all = list_palettes();
    assert!(
        all.len() >= 800,
        "expected ~889 compiled terminal palettes, found {}",
        all.len()
    );
    let dracula = load_palette("Dracula").expect("Dracula palette present");
    assert_eq!(dracula.name, "Dracula");
    assert_eq!(load_palette("dracula").map(|p| p.id), Some(dracula.id));
    assert!(load_palette("System").is_none());
    assert!(load_palette("").is_none());
    assert!(load_palette("none").is_none());
}

#[test]
fn filter_palettes_matches_case_insensitively_and_multi_token_queries() {
    let all = filter_palettes("   ");
    assert_eq!(all.len(), list_palettes().len());

    let dracula = filter_palettes("dRaCuLa");
    assert!(dracula.iter().any(|p| p.name == "Dracula"));

    let multi = filter_palettes("adventure time");
    assert!(multi.iter().any(|p| p.name == "Adventure Time"));

    let hyphen = filter_palettes("adventure-time");
    assert!(hyphen.iter().any(|p| p.name == "Adventure Time"));

    assert!(filter_palettes("definitely_nonexistent_palette_xyz_999").is_empty());
}

#[test]
fn type_scale_matches_gtk_sizes_at_eleven_points() {
    use type_scale::{BODY, CAPTION, HEADING, SUBTITLE, TITLE_1, TITLE_2, TITLE_4};

    for (style, px, weight) in [
        (TITLE_1, 26.55, 800.0),
        (TITLE_2, 19.95, 800.0),
        (TITLE_4, 17.31, 700.0),
        (HEADING, 14.67, 700.0),
        (BODY, 14.67, 400.0),
        (SUBTITLE, 12.22, 400.0),
        (CAPTION, 12.03, 400.0),
    ] {
        assert!((style.size - px).abs() < 0.01, "{} != {px}", style.size);
        assert_eq!(style.weight, weight);
    }
}
