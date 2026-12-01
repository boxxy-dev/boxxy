# Kitty Terminal Protocol Coverage (`boxxy-vte`)

This document tracks which [Kitty Terminal Protocol Extensions](https://sw.kovidgoyal.net/kitty/protocol-extensions/) `boxxy-vte` implements, how they map to our lock-free GTK4/GSK architecture, and which extensions are **intentionally excluded** to keep the terminal engine fast, memory-safe, and easy to maintain.

---

## 1. Implemented Protocols

### A. Kitty Graphics Protocol (`APC G` — `engine/kitty/` & `terminal/imp/kitty.rs`)

| Feature | Keys / Syntax | Status | Notes |
|---|---|---|---|
| Actions | `a=t` (default), `a=T`, `a=p`, `a=q`, `a=d` | **Supported** | Spec-compliant `EINVAL` (`i`+`I`, bad `f`/`t`/`o`), `ENOENT` (`a=p` missing image), and silent `a=d` deletes. Re-transmitting an existing `i=<id>` clears its stale placements. |
| Pixel Formats | `f=8`, `f=16`, `f=24`, `f=32` (default), `f=100` (PNG) | **Supported** | Includes Kitty 0.50 palette-indexed `f=8` (1 B/px) and `f=16` (2 B/px `[index, alpha]`) with automatic live re-coloring on theme switches and `OSC 4/10/11/12` updates via epoch-tagged `gdk::MemoryTexture` caching. |
| Feature Queries (Kitty 0.50) | `a=q,i=<id>,e=<action>,...` | **Supported** | Non-destructively reports supported non-default parameters for `t`, `T`, `p`, `d`, `q` without disturbing in-flight `m=1` uploads, and omits `e=` for unsupported animation actions (`f`, `a`, `c`). |
| Transmission Mediums | `t=d` (default), `t=f`, `t=t`, `t=s` | **Supported** | SIMD base64 (`PAD_INDIFFERENT`), `O=`/`S=` byte-slice reads across all local mediums, sensitive-path (`/proc`, `/sys`, `/dev`) and regular-file guards, `/dev/shm` traversal protection, uniform `EBADF:Failed to read image file` errors, and strict `t=t` temp-dir + `"tty-graphics-protocol"` unlink verification. |
| Compression | `o=z` (RFC 1950 Zlib) | **Supported** | Bounded by `max_image_bytes` (`256 MiB`) via `miniz_oxide` to prevent zip-bomb OOMs. |
| Layout, Cropping & Layers | `x,y,w,h`, `X,Y`, `c,r`, `C=1`, `z` | **Supported** | 3-layer GSK rendering (`z < -2^30` below cell backgrounds, `-2^30..0` below text, `z >= 0` above text) plus 2D quad coalescing (`coalesce_kitty_quads`) for seamless cell-sliced TUI previews (e.g. Yazi). |
| Unicode Placeholders | `U=1` + `U+10EEEE` | **Supported** | Supports 8-bit/24-bit foreground `image_id` matching, underline-color `placement_id` matching, Pango glyph suppression, and retention across `CSI 2 J` / `d=a` / `d=A` clears. |
| Selective Deletion | `d=a/A, i/I, n/N, c/C, p/P, q/Q, r/R, x/X, y/Y, z/Z` | **Supported** | Lowercase removes placements; uppercase frees image data once no active or inactive-screen placements remain. |
| Storage Quotas & Hints | `N=1` (`transient`), `I=<number>` | **Supported** | `256 MiB` / `1,024`-image cap; eviction prioritizes unplaced `N=1` transient images first, then other unplaced images, then LRU placed images. Separate primary / `ALT_SCREEN` placement lists. |

---

### B. Kitty Keyboard Protocol (`CSI u` — `terminal/input.rs`, `terminal/imp/gestures.rs`, `engine/term/modes.rs`)

| Feature | Syntax / Bit | Status | Notes |
|---|---|---|---|
| Mode Stack & Queries | `CSI > flags u`, `CSI < n u`, `CSI = flags;mode u`, `CSI ? u` | **Supported** | Independent primary and `ALT_SCREEN` (`?1049h`/`?1049l`) stacks; cleared on `RIS` (`\x1bc`) and `DECSTR` (`CSI ! p`). Advertised via `XTGETTCAP` `fullkbd`. |
| Disambiguate Escape Codes | `0b1` (`1`) | **Supported** | Disambiguates `Esc` (`CSI 27 u`), modified keys, `Shift+Space`, and extended function keys while keeping unmodified `Enter`, `Tab`, and `Backspace` as legacy bytes. |
| Report Event Types | `0b10` (`2`) | **Supported** | Reports `:1` (press, omitted when default), `:2` (repeat via hardware keycode tracking), and `:3` (release). Enforces Kitty's safety rule: plain text keys and unmodified `Enter`/`Tab`/`Backspace` never emit `:3` release events unless flag `8` is also active. |
| Report Alternate Keys | `0b100` (`4`) | **Supported** | Reports `unicode:shifted` and (on non-Latin XKB layouts such as Cyrillic/Greek) `unicode:shifted:base_pc101` / `unicode::base_pc101`. |
| Report All Keys as Escapes | `0b1000` (`8`) | **Supported** | Encodes all text keys, `Enter`/`Tab`/`Backspace`, standalone `Shift`/`Ctrl`/`Alt`/`Super`/`Hyper`/`Meta` modifier keys (`57441`–`57452`), and `CapsLock`/`ScrollLock`/`NumLock` (`57358`–`57360`, `+64` modifier bit). |
| Report Associated Text | `0b10000` (`16`) | **Supported** | Embeds associated Unicode codepoint in the third `CSI u` parameter on press/repeat. |

---

### C. Other Kitty & Modern Terminal Extensions Implemented

- **Colored & Styled Underlines (`SGR 4:0..5`, `SGR 58` / `59`, `XTGETTCAP` `Smulx` / `Setulc`):** Native GSK geometry rendering for single, double, undercurl, dotted, and dashed underlines with independent 24-bit RGB or palette colors.
- **Mouse Pointer Shapes (`OSC 22` — `engine/term/pointer_shape.rs`):** Full support for all 30 mandatory CSS pointer shape names plus legacy X11 `cursorfont.h` aliases, `=` set, `>` stack push (depth 32), `<` pop, `?` capability & `__current__`/`__default__`/`__grabbed__` queries, `ALT_SCREEN` stack isolation, and $O(1)$ cursor deduplication in `TerminalWidget`.
- **Desktop Notifications (`OSC 99`):** Parses metadata (`d=`, `p=`), ignores capability probes (`p=?`) and partial chunks (`d=0`), and routes completed notifications to `Event::Bell`.
- **Clipboard (`OSC 52`):** Base64 copy/paste across clipboard (`c`) and primary selection (`p`/`s`), governed by `Osc52` policy.
- **Synchronized Output (`DECSET 2026`), Grapheme Clustering (`DECSET 2027`), Color Scheme Updates (`DECSET 2031` / `CSI ? 996 n`), Visibility Reports (`DECSET 2033` / `CSI ? 998 n`), & In-Band Resize (`DECSET 2048`):** All implemented natively.

---

## 2. Intentionally Excluded Kitty Protocols (And Why)

To keep `boxxy-vte` fast, compact, auditable, and free of unnecessary attack surface, we deliberately **do not** implement the following Kitty-specific extensions:

1. **KGP Animations & Frame Composition (`a=f`, `a=a`, `a=c`, `d=f/F`):**
   - *Why omitted:* Requires per-image multi-frame backing stores, sub-rectangle alpha/overwrite compositing, disk spill quotas, and background frame timers for negligible real-world TUI usage. Clients probing via Kitty 0.50's `a=q,e=f` receive a clean `OK` without `e=f`, allowing graceful fallback to static frames or client-paced updates.
2. **KGP Relative Placements (`P=`, `Q=`, `H=`, `V=`):**
   - *Why omitted:* Parent-child DAG tracking and cycle detection add placement indirection overhead; standard `U=1` Unicode placeholders and direct cursor placements cover mainstream tools (`yazi`, `kitten icat`, `chafa`, `timg`, `viu`). Omitted from `e=T`/`e=p` feature-query replies so clients never assume support.
3. **Text Sizing Protocol (`OSC 66`):**
   - *Why omitted:* Multi-row and fractional-width variable-sized cells violate the fixed 24-byte `Cell` grid layout, two-generation row `gsk::RenderNode` caching, and bidirectional reflow invariants, while third-party adoption remains minimal.
4. **File Transfer over the TTY (`OSC 5113`) & Remote Drag-and-Drop (`OSC 5114`):**
   - *Why omitted:* Large filesystem/symlink attack surface over untrusted SSH streams. Local file and URI drag-and-drop is handled directly and safely by GTK4 in `terminal/imp/dnd.rs`, and structured host file operations belong to Boxxy-Claw's `ApprovalHandler`-gated toolbox.
5. **Clipboard Arbitrary MIME Protocol (`OSC 5522`):**
   - *Why omitted:* High complexity for streaming multi-MIME desktop clipboard objects into raw TTYs; standard `OSC 52` + native GTK clipboard shortcuts cover terminal text workflows cleanly.
6. **Multiple Cursors Protocol (`CSI ... SP q` extension) & Kitty Remote Control (`DCS @kitty-...`):**
   - *Why omitted:* Kitty-internal/kitten-specific protocols. Boxxy exposes workspace orchestration, pane control, and headless automation through typed D-Bus interfaces (`boxxy-agent`) and `boxxy-cli` (`+agent`, etc.) rather than untrusted in-band escape sequences.
