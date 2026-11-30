use crate::catalog::{BUNDLED_PREFIX, load_and_compile_shader};
use crate::compiler::CompiledShader;
use crate::error::{ShaderDiagnostic, ShaderError};
use crate::gpu::bridge::TerminalTextureBridge;
use crate::gpu::loader::create_gl_context_for_surface;
use crate::gpu::pipeline::GlShaderPipeline;
use crate::gpu::target_pool::RenderTargetPool;
use crate::gpu::texture_cache::ChannelTextureCache;
use crate::types::{AnimationKind, ShaderAnimationMode, ShaderExecutionMode, ShaderMode};
use crate::uniforms::{BoxxyExtUbo, GlobalsUbo, UserControlsUbo};
use gtk4::glib;
use gtk4::prelude::*;
use gtk4::subclass::prelude::*;
use gtk4::{gdk, graphene};
use parking_lot::RwLock;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

static COMPILED_SHADER_CACHE: LazyLock<RwLock<HashMap<String, Arc<CompiledShader>>>> =
    LazyLock::new(|| RwLock::new(HashMap::new()));

/// Clears cached user shaders so the next reload or hot-reload reads fresh `.glsl` sources.
pub fn invalidate_compiled_shader_cache() {
    COMPILED_SHADER_CACHE
        .write()
        .retain(|id, _| id.starts_with(BUNDLED_PREFIX));
}

/// Configuration for a single shader pass inside [`ShaderRuntimeConfig`].
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ShaderPassConfig {
    pub id: String,
    pub mode_override: ShaderExecutionMode,
    pub brightness: Option<f32>,
    pub animation_speed: Option<f32>,
    pub text_opacity: Option<f32>,
    pub auto_dim_under_text: Option<bool>,
    pub auto_dim_strength: Option<f32>,
    pub channels: [Option<String>; 4],
    pub uniforms: HashMap<String, serde_json::Value>,
}

/// Complete per-pane shader configuration pushed from `Settings`.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, PartialEq)]
pub struct ShaderRuntimeConfig {
    pub enabled: bool,
    pub background_chain: Vec<ShaderPassConfig>,
    pub cursor_shader: Option<ShaderPassConfig>,
    pub cursor_hides_native: bool,
    pub cursor_disable_in_alt_screen: bool,
    pub animation_mode: ShaderAnimationMode,
    pub global_brightness: f32,
    pub global_animation_speed: f32,
    pub paused_on_battery: bool,
    pub readability_mode: bool,
    pub window_opacity: f32,
    pub theme_accent: [f32; 4],
    pub theme_secondary: [f32; 4],
    pub theme_highlight: [f32; 4],
    pub character_color: [f32; 4],
    pub claw_state: u8,
}

impl Default for ShaderRuntimeConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            background_chain: Vec::new(),
            cursor_shader: None,
            cursor_hides_native: false,
            cursor_disable_in_alt_screen: false,
            animation_mode: ShaderAnimationMode::FocusedOnly,
            global_brightness: 0.35,
            global_animation_speed: 1.0,
            paused_on_battery: false,
            readability_mode: false,
            window_opacity: 1.0,
            theme_accent: [0.486, 0.361, 1.0, 1.0],
            theme_secondary: [0.235, 0.784, 0.706, 1.0],
            theme_highlight: [1.0, 0.549, 0.412, 1.0],
            character_color: [0.486, 0.361, 1.0, 1.0],
            claw_state: 0,
        }
    }
}

impl ShaderRuntimeConfig {
    #[must_use]
    pub fn has_any_shader(&self) -> bool {
        self.enabled
            && (!self.background_chain.is_empty()
                || self
                    .cursor_shader
                    .as_ref()
                    .is_some_and(|c| !c.id.trim().is_empty()))
    }
}

/// Per-frame terminal & pointer telemetry supplied by the host pane.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Copy)]
pub struct ShaderFrameTelemetry {
    pub capture_token: u64,
    pub logical_width: f32,
    pub logical_height: f32,
    pub scale: f64,
    pub current_cursor_rect: [f32; 4],
    pub previous_cursor_rect: [f32; 4],
    pub current_cursor_color: [f32; 4],
    pub previous_cursor_color: [f32; 4],
    pub current_cursor_style: i32,
    pub previous_cursor_style: i32,
    pub cursor_visible: bool,
    pub last_cursor_change: Option<Instant>,
    pub last_keystroke: Option<Instant>,
    pub last_focus_change: Option<Instant>,
    pub pane_focused: bool,
    pub background_color: [f32; 4],
    pub foreground_color: [f32; 4],
    pub configured_cursor_color: [f32; 4],
    pub cursor_text_color: [f32; 4],
    pub selection_fg_color: [f32; 4],
    pub selection_bg_color: [f32; 4],
    pub palette_epoch: (u64, u64),
    pub mouse_pos: Option<(f64, f64)>,
    pub mouse_click_pos: Option<(f64, f64)>,
    pub mouse_pressed: bool,
    pub scroll_metrics: [f32; 4],
    pub osc133_command: (u8, i32, Option<Instant>),
    pub osc9_progress: (u8, u8),
    pub is_alt_screen: bool,
}

#[derive(Clone)]
struct ResolvedPass {
    config: ShaderPassConfig,
    compiled: Arc<CompiledShader>,
    packed_controls: UserControlsUbo,
    mode: ShaderMode,
    animation: AnimationKind,
}

struct GlRuntime {
    gl_ctx: gdk::GLContext,
    gl: glow::Context,
    max_tex_size: i32,
    pipeline: GlShaderPipeline,
    main_pool: RenderTargetPool,
    cursor_pool: RenderTargetPool,
    textures: ChannelTextureCache,
    bridge: TerminalTextureBridge,
}

type TelemetryProvider = Box<dyn Fn() -> ShaderFrameTelemetry + 'static>;
type PaletteProvider = Box<dyn Fn(&mut [[f32; 4]; 256]) + 'static>;
type StateSyncCallback = Box<dyn Fn(bool, bool) + 'static>;

mod imp {
    #[allow(clippy::wildcard_imports)]
    use super::*;

    pub struct ShaderCompositor {
        pub(super) child: RefCell<Option<gtk4::Widget>>,
        pub(super) config: RefCell<ShaderRuntimeConfig>,
        pub(super) resolved_bg: RefCell<Vec<ResolvedPass>>,
        pub(super) resolved_cursor: RefCell<Option<ResolvedPass>>,
        pub(super) load_generation: Cell<u64>,
        pub(super) gl_runtime: RefCell<Option<GlRuntime>>,
        pub(super) gl_init_failed: Cell<bool>,
        pub(super) diagnostics: RefCell<Vec<(String, ShaderDiagnostic)>>,
        pub(super) telemetry_provider: RefCell<Option<TelemetryProvider>>,
        pub(super) palette_provider: RefCell<Option<PaletteProvider>>,
        pub(super) state_sync_cb: RefCell<Option<StateSyncCallback>>,
        pub(super) cached_globals: RefCell<GlobalsUbo>,
        pub(super) last_palette_epoch: Cell<Option<(u64, u64)>>,
        pub(super) start_instant: Cell<Instant>,
        pub(super) last_frame_instant: Cell<Option<Instant>>,
        pub(super) last_activity_instant: Cell<Instant>,
        pub(super) last_claw_state: Cell<(u8, f32)>,
        pub(super) frame_counter: Cell<i32>,
        pub(super) tick_id: RefCell<Option<gtk4::TickCallbackId>>,
        pub(super) toplevel_state_handler: RefCell<Option<(gdk::Surface, glib::SignalHandlerId)>>,
    }

    impl Default for ShaderCompositor {
        fn default() -> Self {
            let now = Instant::now();
            Self {
                child: RefCell::new(None),
                config: RefCell::new(ShaderRuntimeConfig::default()),
                resolved_bg: RefCell::new(Vec::new()),
                resolved_cursor: RefCell::new(None),
                load_generation: Cell::new(0),
                gl_runtime: RefCell::new(None),
                gl_init_failed: Cell::new(false),
                diagnostics: RefCell::new(Vec::new()),
                telemetry_provider: RefCell::new(None),
                palette_provider: RefCell::new(None),
                state_sync_cb: RefCell::new(None),
                cached_globals: RefCell::new(GlobalsUbo::default()),
                last_palette_epoch: Cell::new(None),
                start_instant: Cell::new(now),
                last_frame_instant: Cell::new(None),
                last_activity_instant: Cell::new(now),
                last_claw_state: Cell::new((0, 0.0)),
                frame_counter: Cell::new(0),
                tick_id: RefCell::new(None),
                toplevel_state_handler: RefCell::new(None),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ShaderCompositor {
        const NAME: &'static str = "BoxxyShaderCompositor";
        type Type = super::ShaderCompositor;
        type ParentType = gtk4::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_layout_manager_type::<gtk4::BinLayout>();
            klass.set_css_name("boxxyshadercompositor");
        }
    }

    impl ObjectImpl for ShaderCompositor {
        fn dispose(&self) {
            self.stop_tick();
            if let Some(child) = self.child.borrow_mut().take() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for ShaderCompositor {
        fn snapshot(&self, snapshot: &gtk4::Snapshot) {
            self.paint_composited(snapshot);
        }

        fn map(&self) {
            self.parent_map();
            self.sync_tick_schedule(&self.obj());
            self.obj().queue_draw();
        }

        fn unmap(&self) {
            self.stop_tick();
            if let Some(ref mut rt) = *self.gl_runtime.borrow_mut() {
                rt.gl_ctx.make_current();
                rt.main_pool.trim_for_unmap(&rt.gl);
                rt.cursor_pool.trim_for_unmap(&rt.gl);
                rt.bridge.trim_for_unmap(&rt.gl);
                gdk::GLContext::clear_current();
            }
            self.parent_unmap();
        }

        fn realize(&self) {
            self.parent_realize();
            if let Some(surface) = self.obj().native().and_then(|n| n.surface()) {
                let obj_weak = self.obj().downgrade();
                let id = surface.connect_notify_local(Some("state"), move |_, _| {
                    if let Some(comp) = obj_weak.upgrade() {
                        comp.imp().sync_tick_schedule(&comp);
                    }
                });
                self.toplevel_state_handler.replace(Some((surface, id)));
            }
            self.sync_tick_schedule(&self.obj());
        }

        fn unrealize(&self) {
            self.stop_tick();
            if let Some((surface, id)) = self.toplevel_state_handler.borrow_mut().take() {
                surface.disconnect(id);
            }
            // Strict GTK4 teardown order: make GLContext current, release all GdkGLTextures,
            // delete all GL programs/VAOs/UBOs/FBOs/textures, clear current, drop GLContext,
            // and only then chain up to `parent_unrealize()`.
            if let Some(mut rt) = self.gl_runtime.borrow_mut().take() {
                rt.gl_ctx.make_current();
                rt.main_pool.destroy(&rt.gl);
                rt.cursor_pool.destroy(&rt.gl);
                rt.textures.destroy(&rt.gl);
                rt.bridge.destroy(&rt.gl);
                rt.pipeline.destroy(&rt.gl);
                if gdk::GLContext::current().as_ref() == Some(&rt.gl_ctx) {
                    gdk::GLContext::clear_current();
                }
                drop(rt);
            }
            self.gl_init_failed.set(false);
            self.parent_unrealize();
        }
    }
}

glib::wrapper! {
    pub struct ShaderCompositor(ObjectSubclass<imp::ShaderCompositor>)
        @extends gtk4::Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget;
}

impl ShaderCompositor {
    #[must_use]
    pub fn new(child: &impl IsA<gtk4::Widget>) -> Self {
        let obj: Self = glib::Object::builder().build();
        obj.set_hexpand(true);
        obj.set_vexpand(true);
        let child_widget = child.as_ref().clone();
        child_widget.set_parent(&obj);
        obj.imp().child.replace(Some(child_widget));
        obj
    }

    pub fn set_telemetry_provider<F: Fn() -> ShaderFrameTelemetry + 'static>(&self, f: F) {
        self.imp().telemetry_provider.replace(Some(Box::new(f)));
    }

    pub fn set_palette_provider<F: Fn(&mut [[f32; 4]; 256]) + 'static>(&self, f: F) {
        self.imp().palette_provider.replace(Some(Box::new(f)));
    }

    /// Registers a callback `(transparent_terminal_bg, hide_native_cursor)` invoked whenever
    /// the active shader stages change so the host terminal updates its flags immediately.
    pub fn set_terminal_state_sync<F: Fn(bool, bool) + 'static>(&self, f: F) {
        self.imp().state_sync_cb.replace(Some(Box::new(f)));
    }

    /// Wakes `AnimationKind::OnEvent` shaders (cursor trails, keypress ripples, command glitches)
    /// and resets their automatic settle-to-0Hz countdown.
    pub fn notify_event_activity(&self) {
        let imp = self.imp();
        imp.last_activity_instant.set(Instant::now());
        imp.sync_tick_schedule(self);
        if imp.has_active_passes() && imp::ShaderCompositor::is_surface_awake(self) {
            self.queue_draw();
        }
    }

    /// Applies updated shader configuration, loading any uncached user `.glsl` files off-thread.
    pub fn set_runtime_config(&self, config: ShaderRuntimeConfig) {
        let imp = self.imp();
        if *imp.config.borrow() == config {
            imp.sync_tick_schedule(self);
            return;
        }
        let prev_claw = imp.last_claw_state.get();
        if prev_claw.0 != config.claw_state {
            let t = imp.current_shader_time(&config);
            imp.last_claw_state.set((config.claw_state, t));
        }

        let want_active = config.has_any_shader();
        imp.config.replace(config.clone());

        if !want_active {
            imp.load_generation.set(imp.load_generation.get().wrapping_add(1));
            imp.resolved_bg.borrow_mut().clear();
            imp.resolved_cursor.replace(None);
            imp.diagnostics.borrow_mut().clear();
            imp.stop_tick();
            imp.emit_terminal_state_sync();
            self.queue_draw();
            return;
        }

        let load_gen = imp.load_generation.get().wrapping_add(1);
        imp.load_generation.set(load_gen);

        // Fast synchronous path if every requested shader is bundled or already cached in RAM.
        if let Some((bg, cursor, diags)) = try_resolve_cached_or_bundled(&config) {
            imp.apply_resolved(self, bg, cursor, diags);
            return;
        }

        // Off-thread load + Naga compilation for uncached user `.glsl` files.
        let comp_weak = self.downgrade();
        glib::spawn_future_local(async move {
            let cfg_for_task = config;
            let resolved = boxxy_sys_utils::runtime()
                .spawn_blocking(move || resolve_all_blocking(&cfg_for_task))
                .await;
            if let Ok((bg, cursor, diags)) = resolved
                && let Some(comp) = comp_weak.upgrade()
                && comp.imp().load_generation.get() == load_gen
            {
                comp.imp().apply_resolved(&comp, bg, cursor, diags);
            }
        });
    }

    /// Flushes compiled shader & channel texture caches and recompiles active custom shaders.
    pub fn reload_custom_shaders(&self) {
        invalidate_compiled_shader_cache();
        let imp = self.imp();
        if let Some(ref mut rt) = *imp.gl_runtime.borrow_mut() {
            rt.gl_ctx.make_current();
            rt.pipeline.invalidate_programs(&rt.gl);
            rt.textures.invalidate_all(&rt.gl);
            gdk::GLContext::clear_current();
        }
        let cfg = imp.config.borrow().clone();
        if !cfg.has_any_shader() {
            return;
        }
        let load_gen = imp.load_generation.get().wrapping_add(1);
        imp.load_generation.set(load_gen);
        let comp_weak = self.downgrade();
        glib::spawn_future_local(async move {
            let res = boxxy_sys_utils::runtime()
                .spawn_blocking(move || resolve_all_blocking(&cfg))
                .await;
            if let Ok((bg, cursor, diags)) = res
                && let Some(comp) = comp_weak.upgrade()
                && comp.imp().load_generation.get() == load_gen
            {
                comp.imp().apply_resolved(&comp, bg, cursor, diags);
            }
        });
    }

    #[must_use]
    pub fn diagnostics(&self) -> Vec<(String, ShaderDiagnostic)> {
        self.imp().diagnostics.borrow().clone()
    }
}

impl imp::ShaderCompositor {
    fn apply_resolved(
        &self,
        obj: &super::ShaderCompositor,
        bg: Vec<ResolvedPass>,
        cursor: Option<ResolvedPass>,
        diags: Vec<(String, ShaderDiagnostic)>,
    ) {
        self.resolved_bg.replace(bg);
        self.resolved_cursor.replace(cursor);
        self.diagnostics.replace(diags);
        self.last_activity_instant.set(Instant::now());
        self.emit_terminal_state_sync();
        self.sync_tick_schedule(obj);
        obj.queue_draw();
    }

    fn has_active_passes(&self) -> bool {
        self.config.borrow().enabled
            && (!self.resolved_bg.borrow().is_empty() || self.resolved_cursor.borrow().is_some())
            && !self.gl_init_failed.get()
    }

    fn is_stage2_full_content(&self) -> bool {
        self.resolved_bg
            .borrow()
            .iter()
            .any(|p| p.mode == ShaderMode::FullContent)
    }

    fn emit_terminal_state_sync(&self) {
        let active = self.has_active_passes();
        let bg_passes = self.resolved_bg.borrow();
        let transparent_bg = active
            && !bg_passes.is_empty()
            && (!self.is_stage2_full_content()
                || bg_passes
                    .first()
                    .is_some_and(|p| p.compiled.metadata.transparent_backdrop));
        let cfg = self.config.borrow();
        let hide_cursor =
            active && cfg.cursor_hides_native && self.resolved_cursor.borrow().is_some();
        drop(cfg);
        drop(bg_passes);

        if let Some(ref cb) = *self.state_sync_cb.borrow() {
            cb(transparent_bg, hide_cursor);
        }
    }

    fn is_surface_awake(obj: &super::ShaderCompositor) -> bool {
        if !obj.is_mapped() {
            return false;
        }
        if let Some(toplevel) = obj
            .native()
            .and_then(|n| n.surface())
            .and_then(|s| s.downcast::<gdk::Toplevel>().ok())
        {
            return !toplevel.state().contains(gdk::ToplevelState::SUSPENDED);
        }
        true
    }

    fn max_settle_duration(&self) -> Duration {
        let mut secs = 0.0f32;
        for p in self.resolved_bg.borrow().iter() {
            if p.animation == AnimationKind::OnEvent {
                secs = secs.max(p.compiled.metadata.settle_seconds);
            }
        }
        if let Some(ref c) = *self.resolved_cursor.borrow()
            && c.animation == AnimationKind::OnEvent
        {
            secs = secs.max(c.compiled.metadata.settle_seconds);
        }
        Duration::from_secs_f32(secs.max(0.25))
    }

    fn wants_tick(&self, obj: &super::ShaderCompositor) -> bool {
        if !self.has_active_passes() || !Self::is_surface_awake(obj) {
            return false;
        }
        let cfg = self.config.borrow();
        if cfg.paused_on_battery || cfg.animation_mode == ShaderAnimationMode::Static {
            return false;
        }
        let (pane_focused, is_alt) = self
            .telemetry_provider
            .borrow()
            .as_ref()
            .map_or((true, false), |f| {
                let t = f();
                (t.pane_focused, t.is_alt_screen)
            });

        if cfg.animation_mode == ShaderAnimationMode::FocusedOnly && !pane_focused {
            return false;
        }

        let mut any_continuous = false;
        let mut any_on_event = false;
        for p in self.resolved_bg.borrow().iter() {
            match p.animation {
                AnimationKind::Continuous => any_continuous = true,
                AnimationKind::OnEvent => any_on_event = true,
                AnimationKind::Static => {}
            }
        }
        if let Some(ref c) = *self.resolved_cursor.borrow()
            && !(cfg.cursor_disable_in_alt_screen && is_alt)
        {
            match c.animation {
                AnimationKind::Continuous => any_continuous = true,
                AnimationKind::OnEvent => any_on_event = true,
                AnimationKind::Static => {}
            }
        }

        if any_continuous {
            return true;
        }
        if any_on_event {
            return self.last_activity_instant.get().elapsed() <= self.max_settle_duration();
        }
        false
    }

    fn sync_tick_schedule(&self, obj: &super::ShaderCompositor) {
        if !self.wants_tick(obj) {
            self.stop_tick();
            return;
        }
        if self.tick_id.borrow().is_some() {
            return;
        }
        let id = obj.add_tick_callback(|widget, _clock| {
            let imp = widget.imp();
            if !imp.wants_tick(widget) {
                let _ = imp.tick_id.borrow_mut().take();
                return glib::ControlFlow::Break;
            }
            widget.queue_draw();
            glib::ControlFlow::Continue
        });
        self.tick_id.replace(Some(id));
    }

    fn stop_tick(&self) {
        if let Some(id) = self.tick_id.borrow_mut().take() {
            id.remove();
        }
        self.last_frame_instant.set(None);
    }

    fn current_shader_time(&self, cfg: &ShaderRuntimeConfig) -> f32 {
        if cfg.animation_mode == ShaderAnimationMode::Static {
            0.0
        } else {
            self.start_instant.get().elapsed().as_secs_f32() * cfg.global_animation_speed.max(0.0)
        }
    }

    fn ensure_gl_initialized(&self, obj: &super::ShaderCompositor) -> bool {
        if self.gl_runtime.borrow().is_some() {
            return true;
        }
        if self.gl_init_failed.get() {
            return false;
        }
        let Some(surface) = obj.native().and_then(|n| n.surface()) else {
            return false;
        };
        match create_gl_context_for_surface(&surface) {
            Ok((gl_ctx, gl, target, max_tex_size)) => match GlShaderPipeline::new(&gl, target) {
                Ok(pipeline) => {
                    gdk::GLContext::clear_current();
                    self.gl_runtime.replace(Some(GlRuntime {
                        gl_ctx,
                        gl,
                        max_tex_size,
                        pipeline,
                        main_pool: RenderTargetPool::new(),
                        cursor_pool: RenderTargetPool::new(),
                        textures: ChannelTextureCache::new(),
                        bridge: TerminalTextureBridge::new(),
                    }));
                    true
                }
                Err(e) => {
                    log::warn!("ShaderCompositor pipeline init failed: {e}");
                    gdk::GLContext::clear_current();
                    self.gl_init_failed.set(true);
                    self.emit_terminal_state_sync();
                    false
                }
            },
            Err(e) => {
                log::warn!("ShaderCompositor GL context unavailable: {e}");
                self.gl_init_failed.set(true);
                self.emit_terminal_state_sync();
                false
            }
        }
    }

    fn paint_composited(&self, snapshot: &gtk4::Snapshot) {
        let obj = self.obj();
        let Some(child) = self.child.borrow().clone() else {
            return;
        };

        // Zero-cost fast path when shaders are disabled or none are configured.
        if !self.has_active_passes() {
            obj.snapshot_child(&child, snapshot);
            return;
        }

        let (logical_w, logical_h) = (obj.width() as f32, obj.height() as f32);
        if logical_w <= 1.0 || logical_h <= 1.0 || !self.ensure_gl_initialized(&obj) {
            obj.snapshot_child(&child, snapshot);
            return;
        }

        let Some(telemetry) = self.telemetry_provider.borrow().as_ref().map(|f| f()) else {
            obj.snapshot_child(&child, snapshot);
            return;
        };

        let cfg = self.config.borrow().clone();
        let bg_passes = self.resolved_bg.borrow().clone();
        let cursor_pass = self.resolved_cursor.borrow().clone().filter(|_| {
            !(cfg.cursor_disable_in_alt_screen && telemetry.is_alt_screen)
        });

        let scale = telemetry.scale.max(1.0);
        let stage2 = bg_passes.iter().any(|p| p.mode == ShaderMode::FullContent);

        // In Stage 2, snapshot the child widget into an offscreen `RenderNode` ONLY when
        // needed (always clearing GTK's child redraw flag while skipping `GLRenderer` on
        // unchanged `capture_token` ticks!).
        let stage2_child_node = if stage2 {
            let child_snap = gtk4::Snapshot::new();
            obj.snapshot_child(&child, &child_snap);
            child_snap.to_node()
        } else {
            None
        };

        let (bg_tex_opt, cursor_tex_opt) = self.execute_gpu_passes(
            &obj,
            &cfg,
            &telemetry,
            scale,
            &bg_passes,
            cursor_pass.as_ref(),
            stage2,
            stage2_child_node.as_ref(),
        );

        if stage2 {
            if let Some(ref tex) = bg_tex_opt {
                append_flipped_gl_texture(snapshot, tex, logical_w, logical_h);
            } else if let Some(ref fallback_node) = stage2_child_node {
                snapshot.append_node(fallback_node);
            }
        } else {
            if let Some(ref tex) = bg_tex_opt {
                append_flipped_gl_texture(snapshot, tex, logical_w, logical_h);
            }
            obj.snapshot_child(&child, snapshot);
        }
        if let Some(ref ctex) = cursor_tex_opt {
            append_flipped_gl_texture(snapshot, ctex, logical_w, logical_h);
        }
    }

    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    fn execute_gpu_passes(
        &self,
        obj: &super::ShaderCompositor,
        cfg: &ShaderRuntimeConfig,
        tel: &ShaderFrameTelemetry,
        scale: f64,
        bg_passes: &[ResolvedPass],
        cursor_pass: Option<&ResolvedPass>,
        stage2: bool,
        stage2_node: Option<&gtk4::gsk::RenderNode>,
    ) -> (Option<gdk::Texture>, Option<gdk::Texture>) {
        let mut rt_guard = self.gl_runtime.borrow_mut();
        let Some(rt) = rt_guard.as_mut() else {
            return (None, None);
        };

        let phys_w = ((f64::from(tel.logical_width) * scale).ceil() as i32).clamp(1, rt.max_tex_size);
        let phys_h =
            ((f64::from(tel.logical_height) * scale).ceil() as i32).clamp(1, rt.max_tex_size);

        rt.gl_ctx.make_current();
        if rt.textures.poll_uploads(&rt.gl) {
            obj.queue_draw();
        }
        rt.main_pool.prepare_frame(&rt.gl, phys_w, phys_h);
        rt.cursor_pool.prepare_frame(&rt.gl, phys_w, phys_h);

        let Some(fallback_ch) = rt.textures.fallback(&rt.gl) else {
            gdk::GLContext::clear_current();
            return (None, None);
        };

        // Update Globals UBO (palette span uploaded strictly when palette_epoch changes).
        let palette_dirty = self.last_palette_epoch.get() != Some(tel.palette_epoch);
        {
            let mut globals = self.cached_globals.borrow_mut();
            if palette_dirty {
                if let Some(ref fill_palette) = *self.palette_provider.borrow() {
                    fill_palette(&mut globals.i_palette);
                }
                self.last_palette_epoch.set(Some(tel.palette_epoch));
            }
            self.populate_globals_dynamic(&mut globals, cfg, tel, scale, phys_w, phys_h);
            rt.pipeline.upload_globals(&rt.gl, &globals, palette_dirty);
        }

        // Capture Stage 2 terminal texture if needed (skips GSK rasterization if token matches).
        let captured_term_tex = if stage2 {
            if rt.bridge.is_up_to_date(tel.capture_token, phys_w, phys_h) {
                rt.bridge.cached_texture()
            } else if let Some(node) = stage2_node {
                let display = obj.display();
                rt.bridge.capture_node(
                    &display,
                    &rt.gl_ctx,
                    &rt.gl,
                    node,
                    scale,
                    phys_w,
                    phys_h,
                    tel.capture_token,
                )
            } else {
                None
            }
        } else {
            None
        };

        let mut new_diags: Vec<(String, ShaderDiagnostic)> = Vec::new();
        let mut valid_bg: Vec<&ResolvedPass> = Vec::with_capacity(bg_passes.len());
        for p in bg_passes {
            match rt.pipeline.ensure_program(&rt.gl, &p.compiled) {
                Ok(()) => valid_bg.push(p),
                Err(d) => new_diags.push((p.config.id.clone(), d)),
            }
        }

        let main_output_tex = if !valid_bg.is_empty() && (!stage2 || captured_term_tex.is_some()) {
            let mut prev_pass_tex: Option<glow::NativeTexture> = None;
            let mut final_present_target = None;
            let count = valid_bg.len();

            for (idx, pass) in valid_bg.iter().enumerate() {
                let is_last = idx + 1 == count;
                let target_opt = if is_last {
                    rt.main_pool.acquire_present_target(&rt.gl)
                } else {
                    rt.main_pool.acquire_scratch_target(&rt.gl, idx)
                };
                let Some(target) = target_opt else {
                    break;
                };

                let (prev_frame_tex, history_write_target) =
                    if pass.compiled.capabilities.uses_previous_frame {
                        rt.main_pool.ensure_history_targets(&rt.gl)
                    } else {
                        (None, None)
                    };

                let mut units = [fallback_ch.texture; 5];
                let mut ch_res = [[1.0f32, 1.0, 1.0, 0.0]; 4];

                for ch_idx in 0..4 {
                    if ch_idx == 0 && idx > 0 {
                        if let Some(prev_out) = prev_pass_tex {
                            units[0] = prev_out;
                            ch_res[0] = [phys_w as f32, phys_h as f32, 1.0, 0.0];
                            continue;
                        }
                    } else if ch_idx == 0
                        && stage2
                        && let Some(term_tex) = captured_term_tex
                    {
                        units[0] = term_tex;
                        ch_res[0] = [phys_w as f32, phys_h as f32, 1.0, 0.0];
                        continue;
                    }
                    if let Some(spec) = pass
                        .config
                        .channels
                        .get(ch_idx)
                        .and_then(Option::as_deref)
                        .or_else(|| pass.compiled.metadata.defaults.channel(ch_idx))
                    {
                        let comp_weak = obj.downgrade();
                        if let Some(ct) = rt.textures.get_or_request(&rt.gl, spec, move || {
                            if let Some(c) = comp_weak.upgrade() {
                                c.queue_draw();
                            }
                        }) {
                            units[ch_idx] = ct.texture;
                            ch_res[ch_idx] = [ct.width as f32, ct.height as f32, 1.0, 0.0];
                        }
                    }
                }
                if let Some(pf_tex) = prev_frame_tex {
                    units[4] = pf_tex;
                }

                // Update channel resolutions if any channel texture is bound.
                {
                    let mut globals = self.cached_globals.borrow_mut();
                    if globals.i_channel_resolution != ch_res {
                        globals.i_channel_resolution = ch_res;
                        rt.pipeline.upload_globals(&rt.gl, &globals, false);
                    }
                }

                let ext = self.build_boxxy_ext_for_pass(cfg, tel, scale, pass, stage2, is_last);
                rt.pipeline.upload_boxxy_ext(&rt.gl, &ext);

                let ok = rt.pipeline.execute_pass(
                    &rt.gl,
                    &pass.compiled.id,
                    target.framebuffer,
                    phys_w,
                    phys_h,
                    (!pass.compiled.controls.specs.is_empty()).then_some(&pass.packed_controls),
                    units,
                );
                if !ok {
                    break;
                }

                if let Some(hist_dst) = history_write_target {
                    rt.pipeline.blit_fbo(
                        &rt.gl,
                        target.framebuffer,
                        hist_dst.framebuffer,
                        phys_w,
                        phys_h,
                    );
                    rt.main_pool.advance_history();
                }

                if is_last {
                    final_present_target = Some(target);
                } else {
                    prev_pass_tex = Some(target.texture);
                }
            }

            final_present_target
                .map(|target| rt.main_pool.wrap_for_presentation(&rt.gl, &rt.gl_ctx, target))
        } else {
            None
        };

        let cursor_output_tex = if let Some(cpass) = cursor_pass {
            match rt.pipeline.ensure_program(&rt.gl, &cpass.compiled) {
                Ok(()) => {
                    if let Some(ctarget) = rt.cursor_pool.acquire_present_target(&rt.gl) {
                        let units = [fallback_ch.texture; 5];
                        let ext =
                            self.build_boxxy_ext_for_pass(cfg, tel, scale, cpass, false, true);
                        rt.pipeline.upload_boxxy_ext(&rt.gl, &ext);
                        if rt.pipeline.execute_pass(
                            &rt.gl,
                            &cpass.compiled.id,
                            ctarget.framebuffer,
                            phys_w,
                            phys_h,
                            (!cpass.compiled.controls.specs.is_empty())
                                .then_some(&cpass.packed_controls),
                            units,
                        ) {
                            Some(
                                rt.cursor_pool
                                    .wrap_for_presentation(&rt.gl, &rt.gl_ctx, ctarget),
                            )
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                }
                Err(d) => {
                    new_diags.push((cpass.config.id.clone(), d));
                    None
                }
            }
        } else {
            None
        };

        gdk::GLContext::clear_current();

        if !new_diags.is_empty() {
            let mut diags = self.diagnostics.borrow_mut();
            for item in new_diags {
                if !diags.iter().any(|existing| existing.0 == item.0) {
                    diags.push(item);
                }
            }
        }

        (main_output_tex, cursor_output_tex)
    }

    fn populate_globals_dynamic(
        &self,
        g: &mut GlobalsUbo,
        cfg: &ShaderRuntimeConfig,
        tel: &ShaderFrameTelemetry,
        scale: f64,
        phys_w: i32,
        phys_h: i32,
    ) {
        let now = Instant::now();
        let start = self.start_instant.get();
        let speed = if cfg.animation_mode == ShaderAnimationMode::Static {
            0.0
        } else {
            cfg.global_animation_speed.max(0.0)
        };
        let i_time = if speed == 0.0 {
            0.0
        } else {
            now.saturating_duration_since(start).as_secs_f32() * speed
        };
        let dt = self
            .last_frame_instant
            .replace(Some(now))
            .map_or(1.0 / 60.0, |prev| {
                now.saturating_duration_since(prev)
                    .as_secs_f32()
                    .clamp(0.0005, 0.25)
            });
        let fps = (1.0 / dt).clamp(1.0, 1000.0);
        let frame = self.frame_counter.get();
        self.frame_counter.set(frame.wrapping_add(1));

        let s = scale as f32;
        let fh = phys_h as f32;
        let to_bottom_up_rect = |r: [f32; 4]| -> [f32; 4] {
            [r[0] * s, r[1].mul_add(-s, fh), r[2] * s, r[3] * s]
        };

        let instant_to_itime = |inst: Option<Instant>| -> f32 {
            inst.and_then(|t| t.checked_duration_since(start))
                .map_or(-1000.0, |d| d.as_secs_f32() * speed)
        };

        g.i_resolution = [phys_w as f32, fh, 1.0];
        g.i_time = i_time;
        g.i_time_delta = dt;
        g.i_frame_rate = fps;
        g.i_frame = frame;
        for ch in &mut g.i_channel_time {
            ch[0] = i_time;
        }
        g.i_date = current_local_idate();

        if let Some((mx, my)) = tel.mouse_pos {
            let px = (mx * scale) as f32;
            let py = fh - (my * scale) as f32;
            let (cx, cy) = tel
                .mouse_click_pos
                .map_or((px, py), |(x, y)| ((x * scale) as f32, fh - (y * scale) as f32));
            let sign = if tel.mouse_pressed { 1.0 } else { -1.0 };
            g.i_mouse = [px, py, cx * sign, cy * sign];
        }

        g.i_current_cursor = to_bottom_up_rect(tel.current_cursor_rect);
        g.i_previous_cursor = to_bottom_up_rect(tel.previous_cursor_rect);
        g.i_current_cursor_color = tel.current_cursor_color;
        g.i_previous_cursor_color = tel.previous_cursor_color;
        g.i_current_cursor_style = tel.current_cursor_style;
        g.i_previous_cursor_style = tel.previous_cursor_style;
        g.i_cursor_visible = i32::from(tel.cursor_visible);
        g.i_time_cursor_change = instant_to_itime(tel.last_cursor_change);
        g.i_time_focus = instant_to_itime(tel.last_focus_change);
        g.i_focus = i32::from(tel.pane_focused);

        g.i_background_color = tel.background_color;
        g.i_foreground_color = tel.foreground_color;
        g.i_cursor_color = tel.configured_cursor_color;
        g.i_cursor_text = tel.cursor_text_color;
        g.i_selection_foreground_color = tel.selection_fg_color;
        g.i_selection_background_color = tel.selection_bg_color;
    }

    fn build_boxxy_ext_for_pass(
        &self,
        cfg: &ShaderRuntimeConfig,
        tel: &ShaderFrameTelemetry,
        scale: f64,
        pass: &ResolvedPass,
        stage2: bool,
        is_last_pass: bool,
    ) -> BoxxyExtUbo {
        let start = self.start_instant.get();
        let speed = if cfg.animation_mode == ShaderAnimationMode::Static {
            0.0
        } else {
            cfg.global_animation_speed.max(0.0)
        };
        let instant_to_itime = |inst: Option<Instant>| -> f32 {
            inst.and_then(|t| t.checked_duration_since(start))
                .map_or(-1000.0, |d| d.as_secs_f32() * speed)
        };

        let default_brightness = if stage2
            || pass.compiled.metadata.category == Some(crate::types::ShaderCategory::Cursor)
        {
            1.0
        } else {
            pass.compiled
                .metadata
                .defaults
                .brightness
                .unwrap_or(cfg.global_brightness)
        };
        let mut brightness = pass.config.brightness.unwrap_or(default_brightness);
        if cfg.readability_mode && !stage2 {
            brightness *= 0.35;
        }

        let (cmd_state, exit_code, cmd_instant) = tel.osc133_command;
        let (prog_state, prog_pct) = tel.osc9_progress;
        let (claw_st, claw_change_t) = self.last_claw_state.get();

        BoxxyExtUbo {
            i_opacity: if is_last_pass {
                cfg.window_opacity.clamp(0.0, 1.0)
            } else {
                1.0
            },
            i_text_opacity: pass.config.text_opacity.unwrap_or(1.0).clamp(0.1, 1.0),
            i_brightness: brightness.clamp(0.05, 1.0),
            i_full_content: if stage2 { 1.0 } else { 0.0 },
            i_time_key_press: instant_to_itime(tel.last_keystroke),
            i_cursor_trail_duration: 0.30,
            i_cursor_glow_radius: 48.0 * (scale as f32),
            i_cursor_glow_intensity: 0.55,
            i_cursor_shader_color: cfg.character_color,
            i_command: [
                f32::from(cmd_state),
                exit_code as f32,
                instant_to_itime(cmd_instant),
                if cmd_state == 1 { 1.0 } else { 0.0 },
            ],
            i_progress: [
                f32::from(prog_state),
                f32::from(prog_pct) / 100.0,
                if prog_state != 0 { 1.0 } else { 0.0 },
                1.0,
            ],
            i_scroll: tel.scroll_metrics,
            i_readability: [
                if pass.config.auto_dim_under_text.unwrap_or(false) {
                    1.0
                } else {
                    0.0
                },
                pass.config.auto_dim_strength.unwrap_or(0.5),
                scale as f32,
                if cfg.readability_mode { 1.0 } else { 0.0 },
            ],
            i_boxxy_accent_color: cfg.theme_accent,
            i_boxxy_secondary_color: cfg.theme_secondary,
            i_boxxy_highlight_color: cfg.theme_highlight,
            i_boxxy_character_color: cfg.character_color,
            i_boxxy_claw_state: [f32::from(claw_st), claw_change_t, 0.0, 0.0],
        }
    }
}

fn append_flipped_gl_texture(
    snapshot: &gtk4::Snapshot,
    texture: &gdk::Texture,
    logical_w: f32,
    logical_h: f32,
) {
    // OpenGL FBOs have bottom-left row 0 whereas GSK expects top-left row 0; flip Y
    // identically to GTK4's native `GtkGLArea::snapshot` implementation.
    snapshot.save();
    snapshot.translate(&graphene::Point::new(0.0, logical_h));
    snapshot.scale(1.0, -1.0);
    snapshot.append_texture(
        texture,
        &graphene::Rect::new(0.0, 0.0, logical_w, logical_h),
    );
    snapshot.restore();
}

type ResolvedShaderBatch = (
    Vec<ResolvedPass>,
    Option<ResolvedPass>,
    Vec<(String, ShaderDiagnostic)>,
);

fn try_resolve_cached_or_bundled(cfg: &ShaderRuntimeConfig) -> Option<ResolvedShaderBatch> {
    let all_cached_or_bundled = cfg
        .background_chain
        .iter()
        .chain(cfg.cursor_shader.iter())
        .filter(|p| !p.id.trim().is_empty())
        .all(|p| {
            p.id.starts_with(BUNDLED_PREFIX) || COMPILED_SHADER_CACHE.read().contains_key(&p.id)
        });
    if !all_cached_or_bundled {
        return None;
    }
    Some(resolve_all_blocking(cfg))
}

fn resolve_all_blocking(cfg: &ShaderRuntimeConfig) -> ResolvedShaderBatch {
    let mut bg = Vec::with_capacity(cfg.background_chain.len().min(4));
    let mut diags = Vec::new();

    for pass_cfg in cfg.background_chain.iter().take(4) {
        if pass_cfg.id.trim().is_empty() {
            continue;
        }
        match resolve_single_pass(pass_cfg, false) {
            Ok(rp) => {
                for d in &rp.compiled.diagnostics {
                    diags.push((pass_cfg.id.clone(), d.clone()));
                }
                bg.push(rp);
            }
            Err(err) => diags.push((pass_cfg.id.clone(), error_to_diag(&err))),
        }
    }

    let cursor = if let Some(ref c_cfg) = cfg.cursor_shader
        && !c_cfg.id.trim().is_empty()
    {
        match resolve_single_pass(c_cfg, true) {
            Ok(rp) => {
                for d in &rp.compiled.diagnostics {
                    diags.push((c_cfg.id.clone(), d.clone()));
                }
                Some(rp)
            }
            Err(err) => {
                diags.push((c_cfg.id.clone(), error_to_diag(&err)));
                None
            }
        }
    } else {
        None
    };

    (bg, cursor, diags)
}

fn resolve_single_pass(
    pass_cfg: &ShaderPassConfig,
    force_cursor_overlay: bool,
) -> Result<ResolvedPass, ShaderError> {
    let cached_opt = COMPILED_SHADER_CACHE.read().get(&pass_cfg.id).cloned();
    let compiled = if let Some(cached) = cached_opt {
        cached
    } else {
        let loaded = Arc::new(load_and_compile_shader(&pass_cfg.id)?);
        COMPILED_SHADER_CACHE
            .write()
            .insert(pass_cfg.id.clone(), Arc::clone(&loaded));
        loaded
    };

    let packed_controls = compiled.controls.pack_ubo(&pass_cfg.uniforms);
    let has_ch0 = pass_cfg.channels[0].is_some() || compiled.metadata.defaults.channel0.is_some();
    let mode = if force_cursor_overlay {
        ShaderMode::Background
    } else {
        compiled
            .capabilities
            .effective_mode(&compiled.metadata, pass_cfg.mode_override, has_ch0)
    };
    let animation = compiled.capabilities.effective_animation(&compiled.metadata);

    Ok(ResolvedPass {
        config: pass_cfg.clone(),
        compiled,
        packed_controls,
        mode,
        animation,
    })
}

fn error_to_diag(err: &ShaderError) -> ShaderDiagnostic {
    match err {
        ShaderError::GlslParse { diagnostics, .. }
        | ShaderError::Validation { diagnostics, .. } => diagnostics
            .first()
            .cloned()
            .unwrap_or_else(|| ShaderDiagnostic::error(err.to_string(), None, None)),
        ShaderError::ControlParse { line, message } => {
            ShaderDiagnostic::error(message.clone(), Some(*line), None)
        }
        other => ShaderDiagnostic::error(other.to_string(), None, None),
    }
}

fn current_local_idate() -> [f32; 4] {
    // Zero-allocation POSIX wall-clock `iDate` (`[year, month(0..11), day(1..31), secs_in_day]`).
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let secs = now.as_secs() as libc::time_t;
    let subsec = now.subsec_nanos() as f32 * 1e-9;
    // SAFETY: `localtime_r` writes into our stack-allocated `libc::tm` without touching globals.
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&raw const secs, &raw mut tm).is_null() {
            return [2026.0, 0.0, 1.0, 0.0];
        }
        let day_secs =
            (tm.tm_hour * 3600 + tm.tm_min * 60 + tm.tm_sec) as f32 + subsec;
        [
            (tm.tm_year + 1900) as f32,
            tm.tm_mon as f32,
            tm.tm_mday as f32,
            day_secs,
        ]
    }
}
