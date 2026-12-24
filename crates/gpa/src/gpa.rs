//! GTK Grappa (`.gpa`) animated vector icon parser, keyframe evaluator, and 0 Hz idle playback
//! controller for Rune.

#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::fmt::Write as _;

use parking_lot::Mutex;
use rune::OwnedIcon;

use crate::path_math::PathMetrics;
use crate::xml::{XmlElement, scan_elements};

/// Easing curve for Grappa `gpa:animation-easing`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GpaEasing {
    Linear,
    EaseIn,
    EaseOut,
    EaseInOut,
}

impl GpaEasing {
    fn parse(raw: Option<&str>) -> Self {
        match raw.map(str::trim) {
            Some("ease-in") => Self::EaseIn,
            Some("ease-out") => Self::EaseOut,
            Some("ease-in-out" | "ease") => Self::EaseInOut,
            _ => Self::Linear,
        }
    }

    #[must_use]
    pub fn eval(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Self::Linear => t,
            Self::EaseIn => t * t,
            Self::EaseOut => 1.0 - (1.0 - t) * (1.0 - t),
            Self::EaseInOut => t * t * (3.0 - 2.0 * t),
        }
    }
}

/// Direction / stroke-segment mode for Grappa `gpa:animation-direction`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GpaAnimationDirection {
    Normal,
    Alternate,
    Segment,
    SegmentAlternate,
}

impl GpaAnimationDirection {
    fn parse(raw: Option<&str>) -> Self {
        match raw.map(str::trim) {
            Some("alternate") => Self::Alternate,
            Some("segment") => Self::Segment,
            Some("segment-alternate") => Self::SegmentAlternate,
            _ => Self::Normal,
        }
    }
}

/// Parsed Grappa animation metadata for a single shape.
#[derive(Clone, Debug)]
pub struct GpaAnimation {
    pub automatic: bool,
    pub direction: GpaAnimationDirection,
    pub duration_secs: f32,
    pub segment: f32,
    pub easing: GpaEasing,
    pub origin: f32,
}

impl GpaAnimation {
    fn from_element(el: &XmlElement) -> Option<Self> {
        let anim_type = el.attr("gpa:animation-type");
        let automatic = anim_type.is_some_and(|v| v.trim().eq_ignore_ascii_case("automatic"));
        if !automatic {
            return None;
        }
        let duration_secs = parse_duration_secs(el.attr("gpa:animation-duration")).unwrap_or(1.0);
        let segment = el
            .attr("gpa:animation-segment")
            .and_then(|v| v.trim().parse::<f32>().ok())
            .unwrap_or(0.25)
            .clamp(0.02, 1.0);
        let origin = el
            .attr("gpa:origin")
            .and_then(|v| v.trim().parse::<f32>().ok())
            .unwrap_or(0.0)
            .clamp(0.0, 1.0);

        Some(Self {
            automatic,
            direction: GpaAnimationDirection::parse(el.attr("gpa:animation-direction")),
            duration_secs: duration_secs.max(0.05),
            segment,
            easing: GpaEasing::parse(el.attr("gpa:animation-easing")),
            origin,
        })
    }

    /// Evaluates normalized progress in `[0.0, 1.0]` at `elapsed_secs`.
    #[must_use]
    pub fn progress(&self, elapsed_secs: f32) -> f32 {
        let elapsed = elapsed_secs.max(0.0);
        let cycle = elapsed / self.duration_secs;
        match self.direction {
            GpaAnimationDirection::Alternate | GpaAnimationDirection::SegmentAlternate => {
                let phase = cycle % 2.0;
                let linear = if phase <= 1.0 { phase } else { 2.0 - phase };
                self.easing.eval(linear)
            }
            GpaAnimationDirection::Normal | GpaAnimationDirection::Segment => {
                let linear = cycle.fract();
                self.easing.eval(linear)
            }
        }
    }
}

#[derive(Clone, Debug)]
enum StateFilter {
    All,
    Set(Vec<String>),
}

impl StateFilter {
    fn parse(raw: Option<&str>) -> Self {
        let Some(raw) = raw else {
            return Self::All;
        };
        let tokens: Vec<String> = raw.split_whitespace().map(ToString::to_string).collect();
        if tokens.is_empty() || tokens.iter().any(|t| t == "all") {
            Self::All
        } else {
            Self::Set(tokens)
        }
    }

    fn matches(&self, state: &str) -> bool {
        match self {
            Self::All => true,
            Self::Set(list) => list.iter().any(|s| s == state),
        }
    }
}

#[derive(Clone, Debug)]
struct GpaShape {
    id: Option<String>,
    tag: String,
    /// Filtered standard SVG attributes (excluding `gpa:*`, `class`, `visibility`, `stroke-dasharray`).
    svg_attrs: Vec<(String, String)>,
    fill: String,
    stroke: String,
    states: StateFilter,
    animation: Option<GpaAnimation>,
    attach_to: Option<String>,
    metrics: Option<PathMetrics>,
    /// True when the element is an invisible motion guide (e.g., `fill="none" stroke="none"`).
    is_guide_only: bool,
}

/// Parsed Grappa (`.gpa`) vector icon document with static-state `OwnedIcon` caching.
pub struct GpaIconDoc {
    name: String,
    view: f32,
    state_names: Vec<String>,
    default_state: String,
    shapes: Vec<GpaShape>,
    static_cache: Mutex<HashMap<String, OwnedIcon>>,
}

impl std::fmt::Debug for GpaIconDoc {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GpaIconDoc")
            .field("name", &self.name)
            .field("view", &self.view)
            .field("default_state", &self.default_state)
            .field("shapes", &self.shapes.len())
            .finish_non_exhaustive()
    }
}

impl GpaIconDoc {
    /// Parses a Grappa `.gpa` XML document into a reusable [`GpaIconDoc`].
    #[must_use]
    pub fn parse(name: &str, xml_src: &str) -> Self {
        let elements = scan_elements(xml_src);
        let mut view = 16.0_f32;
        let mut state_names: Vec<String> = Vec::new();
        let mut default_state = String::from("0");
        let mut shapes = Vec::new();

        for el in &elements {
            if el.tag == "svg" {
                view = parse_view_size(el).unwrap_or(16.0);
                if let Some(names) = el.attr("gpa:state-names") {
                    state_names = names.split_whitespace().map(ToString::to_string).collect();
                }
                if let Some(st) = el.attr("gpa:state") {
                    default_state = st.trim().to_string();
                } else if let Some(first) = state_names.first() {
                    default_state.clone_from(first);
                }
                continue;
            }

            if !matches!(
                el.tag.as_str(),
                "path" | "circle" | "rect" | "line" | "polyline" | "polygon" | "ellipse"
            ) {
                continue;
            }

            let id = el.attr("id").map(ToString::to_string);
            let class_str = el.attr("class").unwrap_or("");
            let classes: Vec<&str> = class_str.split_whitespace().collect();
            let has_fg_stroke = classes.contains(&"foreground-stroke")
                || el.attr("gpa:stroke") == Some("foreground")
                || el
                    .attr("stroke")
                    .is_some_and(|s| s.contains("#gpa:foreground"));
            let has_fg_fill = classes.contains(&"foreground-fill")
                || el.attr("gpa:fill") == Some("foreground")
                || el
                    .attr("fill")
                    .is_some_and(|s| s.contains("#gpa:foreground"));
            let has_transparent_fill =
                classes.contains(&"transparent-fill") || el.attr("gpa:fill") == Some("none");

            let fill = if has_transparent_fill {
                "none".to_string()
            } else if has_fg_fill {
                "currentColor".to_string()
            } else if let Some(gpa_fill) = el.attr("gpa:fill") {
                resolve_paint_token(gpa_fill)
            } else if let Some(raw_fill) = el.attr("fill") {
                resolve_paint_token(raw_fill)
            } else {
                "none".to_string()
            };

            let stroke = if has_fg_stroke {
                "currentColor".to_string()
            } else if let Some(gpa_stroke) = el.attr("gpa:stroke") {
                resolve_paint_token(gpa_stroke)
            } else if let Some(raw_stroke) = el.attr("stroke") {
                resolve_paint_token(raw_stroke)
            } else {
                "none".to_string()
            };

            let is_guide_only = fill == "none" && stroke == "none";
            let metrics = if el.tag == "path" {
                el.attr("d").map(PathMetrics::from_svg_path)
            } else {
                None
            };

            let mut svg_attrs = Vec::new();
            for (k, v) in &el.attrs {
                if k.starts_with("gpa:")
                    || matches!(
                        k.as_str(),
                        "id" | "class"
                            | "fill"
                            | "stroke"
                            | "visibility"
                            | "stroke-dasharray"
                            | "stroke-dashoffset"
                    )
                {
                    continue;
                }
                svg_attrs.push((k.clone(), v.clone()));
            }

            shapes.push(GpaShape {
                id,
                tag: el.tag.clone(),
                svg_attrs,
                fill,
                stroke,
                states: StateFilter::parse(el.attr("gpa:states")),
                animation: GpaAnimation::from_element(el),
                attach_to: el.attr("gpa:attach-to").map(ToString::to_string),
                metrics,
                is_guide_only,
            });
        }

        Self {
            name: name.to_string(),
            view,
            state_names,
            default_state,
            shapes,
            static_cache: Mutex::new(HashMap::new()),
        }
    }

    /// Icon name (file stem without `.gpa`).
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Intrinsic square viewBox size.
    #[must_use]
    pub const fn view(&self) -> f32 {
        self.view
    }

    /// Declared `gpa:state-names`, if any.
    #[must_use]
    pub fn state_names(&self) -> &[String] {
        &self.state_names
    }

    /// The XML document's `gpa:state` attribute (may be `"hidden"`).
    #[must_use]
    pub fn default_state(&self) -> &str {
        &self.default_state
    }

    /// Returns the primary visible state name for rendering when no explicit state is provided.
    ///
    /// Icons whose XML `gpa:state` starts as `"hidden"` (e.g. `boxxy-boxxyclaw.gpa`,
    /// `boxxy-celestial-loader.gpa`) resolve to their first non-hidden named state (`"visible"`,
    /// `"north"`, etc.), and icons with `gpa:states="outline"` resolve to `"outline"`.
    #[must_use]
    pub fn primary_visible_state(&self) -> &str {
        if self.default_state != "hidden"
            && self
                .shapes
                .iter()
                .any(|s| !s.is_guide_only && s.states.matches(&self.default_state))
        {
            return &self.default_state;
        }
        if let Some(first_visible) = self.state_names.iter().find(|s| s.as_str() != "hidden") {
            return first_visible.as_str();
        }
        for shape in &self.shapes {
            if !shape.is_guide_only
                && let StateFilter::Set(ref list) = shape.states
                && let Some(first) = list.iter().find(|s| s.as_str() != "hidden")
            {
                return first.as_str();
            }
        }
        &self.default_state
    }

    /// Returns `true` if any visible shape (or attached motion guide) in `state` has an automatic
    /// Grappa animation. Static icons and settled states return `false` so Rune stays at 0 Hz idle.
    #[must_use]
    pub fn is_animated_in_state(&self, state: Option<&str>) -> bool {
        let active_state = state.unwrap_or_else(|| self.primary_visible_state());
        for shape in &self.shapes {
            if shape.is_guide_only || !shape.states.matches(active_state) {
                continue;
            }
            if shape.animation.is_some() {
                return true;
            }
            if let Some(ref anchor_id) = shape.attach_to
                && self
                    .shapes
                    .iter()
                    .any(|g| g.id.as_deref() == Some(anchor_id.as_str()) && g.animation.is_some())
            {
                return true;
            }
        }
        false
    }

    /// Evaluates the icon at `(state, elapsed_secs)` into a Rune [`OwnedIcon`].
    ///
    /// Non-animated states are cached permanently so repeated calls return the exact same
    /// [`OwnedIcon`] identity with zero allocations and zero GPU atlas re-uploads.
    #[must_use]
    pub fn render_icon(&self, state: Option<&str>, elapsed_secs: f32) -> OwnedIcon {
        let active_state = state.unwrap_or_else(|| self.primary_visible_state());
        let animated = self.is_animated_in_state(Some(active_state));

        if !animated {
            let mut cache = self.static_cache.lock();
            if let Some(cached) = cache.get(active_state) {
                return cached.clone();
            }
            let body = self.build_svg_body(active_state, 0.0);
            let icon =
                OwnedIcon::from_parts(format!("{}:{active_state}", self.name), self.view, body);
            cache.insert(active_state.to_string(), icon.clone());
            return icon;
        }

        let body = self.build_svg_body(active_state, elapsed_secs);
        OwnedIcon::from_parts(format!("{}:{active_state}", self.name), self.view, body)
    }

    /// Builds the evaluated SVG inner markup for `(active_state, elapsed_secs)`.
    #[must_use]
    pub fn build_svg_body(&self, active_state: &str, elapsed_secs: f32) -> String {
        let mut out = String::with_capacity(512);

        for shape in &self.shapes {
            if shape.is_guide_only || !shape.states.matches(active_state) {
                continue;
            }

            let translate = shape
                .attach_to
                .as_deref()
                .and_then(|anchor_id| self.eval_anchor_offset(anchor_id, elapsed_secs));

            let _ = write!(
                out,
                "<{} fill=\"{}\" stroke=\"{}\"",
                shape.tag, shape.fill, shape.stroke
            );

            for (k, v) in &shape.svg_attrs {
                let _ = write!(out, " {k}=\"{v}\"");
            }

            if let Some([dx, dy]) = translate
                && (dx.abs() > 1e-4 || dy.abs() > 1e-4)
            {
                let _ = write!(out, " transform=\"translate({dx:.3} {dy:.3})\"");
            }

            if let Some(ref anim) = shape.animation
                && let Some(ref metrics) = shape.metrics
                && metrics.total_length > 1e-3
            {
                let total = metrics.total_length;
                let progress = anim.progress(elapsed_secs);
                match anim.direction {
                    GpaAnimationDirection::Segment => {
                        let dash = (total * anim.segment).max(0.5);
                        let gap = (total - dash).max(0.5);
                        let offset = -(progress * total);
                        let _ = write!(
                            out,
                            " stroke-dasharray=\"{dash:.3} {gap:.3}\" stroke-dashoffset=\"{offset:.3}\""
                        );
                    }
                    GpaAnimationDirection::SegmentAlternate => {
                        // Equalizer-style growth & retraction along the path
                        let visible_len = (total * (0.18 + 0.82 * progress)).max(0.5);
                        let gap = (total + 4.0).max(1.0);
                        let _ = write!(
                            out,
                            " stroke-dasharray=\"{visible_len:.3} {gap:.3}\" stroke-dashoffset=\"0\""
                        );
                    }
                    GpaAnimationDirection::Normal | GpaAnimationDirection::Alternate => {}
                }
            }

            out.push_str("/>");
        }

        out
    }

    fn eval_anchor_offset(&self, anchor_id: &str, elapsed_secs: f32) -> Option<[f32; 2]> {
        let guide = self
            .shapes
            .iter()
            .find(|s| s.id.as_deref() == Some(anchor_id))?;
        let metrics = guide.metrics.as_ref()?;
        let anim = guide.animation.as_ref()?;
        let rest = metrics.point_at_fraction(0.5);
        let cur = metrics.point_at_fraction(anim.progress(elapsed_secs));
        Some([cur[0] - rest[0], cur[1] - rest[1]])
    }
}

/// Playback & 0 Hz idle gate for a mounted `.gpa` icon instance.
///
/// Call [`Self::needs_tick`] inside `App::poll` or `Compositor::animating`: it returns `false`
/// whenever the icon is static, paused, hidden/unmapped, or the host window is unfocused/occluded.
#[derive(Clone, Debug)]
pub struct GpaPlayback {
    pub state: Option<String>,
    pub paused: bool,
    pub elapsed_secs: f32,
}

impl Default for GpaPlayback {
    fn default() -> Self {
        Self {
            state: None,
            paused: false,
            elapsed_secs: 0.0,
        }
    }
}

impl GpaPlayback {
    #[must_use]
    pub fn with_state(state: impl Into<String>) -> Self {
        Self {
            state: Some(state.into()),
            paused: false,
            elapsed_secs: 0.0,
        }
    }

    /// Returns `true` ONLY when `doc` has an active automatic animation in the current state AND
    /// the icon is unpaused, visible, and inside a focused/mapped window.
    #[must_use]
    pub fn needs_tick(&self, doc: &GpaIconDoc, visible: bool, window_focused: bool) -> bool {
        if self.paused || !visible || !window_focused {
            return false;
        }
        doc.is_animated_in_state(self.state.as_deref())
    }

    /// Advances `elapsed_secs` by `dt_secs` only when [`Self::needs_tick`] is `true`.
    /// Returns `true` if visible animation state actually advanced (matching Rune's `poll` contract).
    pub fn advance(
        &mut self,
        doc: &GpaIconDoc,
        dt_secs: f32,
        visible: bool,
        window_focused: bool,
    ) -> bool {
        if !self.needs_tick(doc, visible, window_focused) || dt_secs <= 0.0 || !dt_secs.is_finite()
        {
            return false;
        }
        self.elapsed_secs = (self.elapsed_secs + dt_secs) % 3600.0;
        true
    }
}

fn parse_view_size(svg_el: &XmlElement) -> Option<f32> {
    if let Some(vb) = svg_el.attr("viewBox") {
        let nums: Vec<f32> = vb
            .split(|c: char| c.is_ascii_whitespace() || c == ',')
            .filter(|s| !s.is_empty())
            .filter_map(|s| s.parse::<f32>().ok())
            .collect();
        if nums.len() == 4 && nums[2] > 0.0 && nums[3] > 0.0 {
            return Some(nums[2].max(nums[3]));
        }
    }
    svg_el
        .attr("width")
        .and_then(|w| w.trim().trim_end_matches("px").parse::<f32>().ok())
        .filter(|&v| v > 0.0)
}

fn parse_duration_secs(raw: Option<&str>) -> Option<f32> {
    let raw = raw?.trim();
    if let Some(ms) = raw.strip_suffix("ms") {
        ms.trim().parse::<f32>().ok().map(|v| v / 1000.0)
    } else if let Some(s) = raw.strip_suffix('s') {
        s.trim().parse::<f32>().ok()
    } else {
        raw.parse::<f32>().ok().map(|v| v / 1000.0)
    }
}

fn resolve_paint_token(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("foreground") || trimmed.contains("#gpa:foreground") {
        "currentColor".to_string()
    } else if trimmed.eq_ignore_ascii_case("none") {
        "none".to_string()
    } else {
        trimmed.to_string()
    }
}
