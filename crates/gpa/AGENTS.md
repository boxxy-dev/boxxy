# boxxy-gpa Agents & Architecture

## Responsibilities
Pure-Rust compile-time icon catalog and GTK Grappa (`.gpa`) animated vector icon engine for Boxxy Terminal on Rune. Replaces GTK 4.22's `gtk4::Svg` paintable and GResource icon bundles with zero C/GObject dependencies.

## Module Layout
- **`build.rs`**: Scans `resources/icons/` at build time and emits `$OUT_DIR/generated_icons.rs`:
  - Static `.svg` icons compiled directly into `&'static rune::Icon` entries (with non-zero `viewBox` origins such as Material Symbols `0 -960 960 960` translated into `[0..view, 0..view]`, `*-symbolic.svg` ink colors normalized to `currentColor`, and full-color SVGs preserved verbatim).
  - Grappa `.gpa` icon sources embedded via `include_str!`.
  - Raster `.png` assets embedded via `include_bytes!`.
- **`src/xml.rs`**: Zero-dependency `#![forbid(unsafe_code)]` XML tag & attribute scanner supporting single/double quotes, comments, processing instructions, entity unescaping, and `gpa:*` namespaced attributes.
- **`src/path_math.rs`**: SVG path (`M/L/H/V/C/S/Q/T/A/Z`) polyline flattener, exact arc-length calculator, and parametric `point_at_fraction(t)` evaluator for `segment` / `segment-alternate` dash animation and `gpa:attach-to` anchor tracking.
- **`src/gpa.rs`**: `GpaIconDoc`, `GpaPlayback` (0 Hz idle controller), state resolver (`default_state`, `primary_visible_state`), easing evaluator, and `render_icon(state, elapsed_secs) -> rune::OwnedIcon` with static-state caching.
- **`src/lib.rs`**: Unified lookup helpers (`static_icon`, `gpa_icon`, `png_asset`, `icon_source`, `icon_el`, `gpa_icon_el`).
- **`src/tests.rs`**: Exhaustive parsing, animation progression, and 0 Hz idle contract tests across every icon in `resources/icons/`.

## Mandatory Rune Invariants
1. **Strict 0 Hz Idle Discipline:** Static `.svg` icons, non-animated `.gpa` states, paused `.gpa` icons, and hidden or unfocused-window `.gpa` icons return `needs_tick() == false` and schedule **zero** frame wakes.
2. **Zero Disk I/O at Runtime:** Every icon and PNG asset is compiled into the binary at build time.
3. **Stable `OwnedIcon` Identities for Static `.gpa` States:** Non-animated `.gpa` states cache their rendered `OwnedIcon` so Rune's GPU icon atlas and memoization never re-rasterize settled icons.
