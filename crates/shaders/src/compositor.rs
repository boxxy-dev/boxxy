//! Native Rune GPU (`wgpu`) shader compositor implementing Stage 1 (`Background`
//! & `Cursor`) and Stage 2 (`FullContent` + lazy `iPreviousFrame` feedback)
//! terminal shaders with strict 5-gate 0 Hz power discipline.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rune::compose::{CacheTrim, Compositor, DeviceKey, Frame};
use rune::render::{EffectPhase, EffectSite};
use rune::wgpu;

use crate::compiler::CompiledShader;
use crate::noise::GeneratedNoiseTexture;
use crate::types::{AnimationKind, ShaderCategory, ShaderMode};
use crate::uniforms::{BoxxyExtUbo, GlobalsUbo, UserControlsUbo};

/// Per-pane shader execution snapshot read by [`BoxxyShaderCompositor`] on each frame.
#[derive(Clone)]
pub struct PaneShaderSlot {
    pub shader: Arc<CompiledShader>,
    /// Effective stage mode (`Background`, `Cursor`, or `FullContent`).
    pub mode: ShaderMode,
    /// Ghostty-compatible 4496 B `Globals` UBO.
    pub globals: GlobalsUbo,
    /// Boxxy 192 B `BoxxyExt` UBO.
    pub boxxy_ext: BoxxyExtUbo,
    /// 512 B user `// control` UBO.
    pub user_controls: UserControlsUbo,
    /// Pane focus flag (Power Gate 3).
    pub focused: bool,
    /// Pane visibility flag (Power Gate 4: background tabs / occluded windows).
    pub visible: bool,
    /// Stops shaders that never sleep on their own (Power Gate 5).
    pub battery_paused: bool,
    /// Elapsed seconds since the last cursor/key/command event (Power Gate 2: `OnEvent` settle).
    pub seconds_since_event: f32,
    /// Monotonic token bumped only when terminal content changes (`capture_token`).
    pub capture_token: u64,
}

impl PaneShaderSlot {
    fn animation(&self) -> AnimationKind {
        self.shader
            .capabilities
            .effective_animation(&self.shader.metadata)
    }

    /// Evaluates the 5-gate power discipline: returns `true` only when the compositor
    /// should keep the display link animating for this pane.
    #[must_use]
    pub fn should_animate(&self) -> bool {
        self.visible
            && self.focused
            && match self.animation() {
                AnimationKind::Static => false,
                AnimationKind::OnEvent => {
                    self.seconds_since_event < self.shader.metadata.settle_seconds
                }
                AnimationKind::Continuous => !self.battery_paused,
            }
    }

    /// Whether the shader has nothing to add until its next event. Others keep drawing at rest.
    #[must_use]
    pub fn is_asleep(&self) -> bool {
        let meta = &self.shader.metadata;
        let is_overlay =
            self.mode == ShaderMode::FullContent || meta.category == Some(ShaderCategory::Cursor);
        self.animation() == AnimationKind::OnEvent
            && is_overlay
            && meta.passthrough_when_settled
            && !self.should_animate()
    }

    fn uses_previous_frame(&self) -> bool {
        self.mode == ShaderMode::FullContent && self.shader.capabilities.uses_previous_frame
    }
}

/// Provider callback mapping an `El::effect(mark)` to its active [`PaneShaderSlot`].
pub type SlotProvider<S> = Box<dyn Fn(&S, u32) -> Option<PaneShaderSlot> + 'static>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct PipelineKey {
    sha256: [u8; 32],
    format: wgpu::TextureFormat,
    blend_alpha: bool,
}

struct CachedPipeline {
    pipeline: wgpu::RenderPipeline,
}

/// `iPreviousFrame`: one texture is read while the next frame goes into the other.
struct History {
    size: [u32; 2],
    format: wgpu::TextureFormat,
    views: [wgpu::TextureView; 2],
    /// The view with the last frame.
    last: usize,
}

struct PaneGpuResources {
    globals_buf: wgpu::Buffer,
    boxxy_ext_buf: wgpu::Buffer,
    user_controls_buf: wgpu::Buffer,
    /// Allocated only for shaders that read `iPreviousFrame`.
    history: Option<History>,
}

struct ChannelTexture {
    picture: Arc<GeneratedNoiseTexture>,
    view: wgpu::TextureView,
}

/// Rune [`Compositor`] executing Boxxy's Naga-transpiled WGSL shaders at `El::effect` slots.
pub struct BoxxyShaderCompositor<S: 'static> {
    provider: SlotProvider<S>,
    device_key: Option<DeviceKey>,
    bind_group_layout: Option<wgpu::BindGroupLayout>,
    clamp_sampler: Option<wgpu::Sampler>,
    repeat_sampler: Option<wgpu::Sampler>,
    fallback_view: Option<wgpu::TextureView>,
    pipelines: HashMap<PipelineKey, CachedPipeline>,
    panes: HashMap<u32, PaneGpuResources>,
    /// By shader and `iChannel` number.
    channels: HashMap<([u8; 32], usize), ChannelTexture>,
    seen_marks: HashSet<u32>,
    any_animating: bool,
    any_drew: bool,
}

impl<S: 'static> BoxxyShaderCompositor<S> {
    #[must_use]
    pub fn new(provider: impl Fn(&S, u32) -> Option<PaneShaderSlot> + 'static) -> Self {
        Self {
            provider: Box::new(provider),
            device_key: None,
            bind_group_layout: None,
            clamp_sampler: None,
            repeat_sampler: None,
            fallback_view: None,
            pipelines: HashMap::new(),
            panes: HashMap::new(),
            channels: HashMap::new(),
            seen_marks: HashSet::new(),
            any_animating: false,
            any_drew: false,
        }
    }

    fn ensure_device_resources(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        key: DeviceKey,
    ) {
        if self.device_key == Some(key) && self.bind_group_layout.is_some() {
            return;
        }
        self.clear_all_gpu();
        self.device_key = Some(key);

        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("boxxy-shader-bgl"),
            entries: &[
                ubo_entry(0),
                ubo_entry(1),
                ubo_entry(2),
                tex_entry(3),
                tex_entry(4),
                tex_entry(5),
                tex_entry(6),
                tex_entry(7),
                sampler_entry(8),
                sampler_entry(9),
            ],
        });

        let sampler = |label, wrap| {
            device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some(label),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Nearest,
                address_mode_u: wrap,
                address_mode_v: wrap,
                ..Default::default()
            })
        };
        self.clamp_sampler = Some(sampler(
            "boxxy-shader-clamp",
            wgpu::AddressMode::ClampToEdge,
        ));
        self.repeat_sampler = Some(sampler("boxxy-shader-repeat", wgpu::AddressMode::Repeat));

        // 1x1 transparent RGBA8 fallback texture for unused iChannel0..3 / iPreviousFrame.
        let fallback = GeneratedNoiseTexture {
            width: 1,
            height: 1,
            rgba8: vec![0; 4],
        };
        self.bind_group_layout = Some(bgl);
        self.fallback_view = Some(upload_picture(device, queue, &fallback));
    }

    fn clear_all_gpu(&mut self) {
        self.device_key = None;
        self.bind_group_layout = None;
        self.clamp_sampler = None;
        self.repeat_sampler = None;
        self.fallback_view = None;
        self.pipelines.clear();
        self.channels.clear();
        self.panes.clear();
    }

    fn get_or_build_pipeline(
        &mut self,
        device: &wgpu::Device,
        shader: &CompiledShader,
        format: wgpu::TextureFormat,
        blend_alpha: bool,
    ) -> &wgpu::RenderPipeline {
        let key = PipelineKey {
            sha256: shader.source_sha256,
            format,
            blend_alpha,
        };
        let bgl = self
            .bind_group_layout
            .as_ref()
            .expect("device resources initialized");

        &self
            .pipelines
            .entry(key)
            .or_insert_with(|| {
                let vs_mod = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("boxxy-shader-vs"),
                    source: wgpu::ShaderSource::Wgsl(shader.vertex_wgsl.as_str().into()),
                });
                let fs_mod = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some(&shader.id),
                    source: wgpu::ShaderSource::Wgsl(shader.fragment_wgsl.as_str().into()),
                });
                let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("boxxy-shader-pipeline-layout"),
                    bind_group_layouts: &[Some(bgl)],
                    immediate_size: 0,
                });
                let blend = if blend_alpha {
                    Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING)
                } else {
                    Some(wgpu::BlendState::REPLACE)
                };
                let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some(&shader.id),
                    layout: Some(&layout),
                    vertex: wgpu::VertexState {
                        module: &vs_mod,
                        entry_point: Some("vs_main"),
                        buffers: &[],
                        compilation_options: wgpu::PipelineCompilationOptions::default(),
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &fs_mod,
                        entry_point: Some("main"),
                        targets: &[Some(wgpu::ColorTargetState {
                            format,
                            blend,
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                        compilation_options: wgpu::PipelineCompilationOptions::default(),
                    }),
                    primitive: wgpu::PrimitiveState::default(),
                    depth_stencil: None,
                    multisample: wgpu::MultisampleState::default(),
                    multiview_mask: None,
                    cache: None,
                });
                CachedPipeline { pipeline }
            })
            .pipeline
    }

    fn ensure_pane_resources(&mut self, device: &wgpu::Device, mark: u32) -> &mut PaneGpuResources {
        self.panes.entry(mark).or_insert_with(|| PaneGpuResources {
            globals_buf: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("boxxy-shader-globals-ubo"),
                size: std::mem::size_of::<GlobalsUbo>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            boxxy_ext_buf: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("boxxy-shader-ext-ubo"),
                size: std::mem::size_of::<BoxxyExtUbo>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            user_controls_buf: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("boxxy-shader-controls-ubo"),
                size: std::mem::size_of::<UserControlsUbo>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            history: None,
        })
    }

    /// Uploads everything `slot` draws with.
    fn prepare_slot(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        site: &EffectSite<'_>,
        slot: &PaneShaderSlot,
    ) {
        let shader = &slot.shader;
        let [_, _, width, height] = slot_rect(site);
        let size = [width, height, 1.0];
        let mut globals = slot.globals;
        globals.i_resolution = size;
        let is_full_content = slot.mode == ShaderMode::FullContent;
        for (index, picture) in shader.channels.iter().enumerate() {
            let Some(picture) = picture else {
                continue;
            };
            globals.i_channel_resolution[index] =
                [picture.width as f32, picture.height as f32, 1.0, 0.0];
            let key = (shader.source_sha256, index);
            let is_current = self
                .channels
                .get(&key)
                .is_some_and(|known| Arc::ptr_eq(&known.picture, picture));
            if !is_current {
                let texture = ChannelTexture {
                    picture: picture.clone(),
                    view: upload_picture(device, queue, picture),
                };
                self.channels.insert(key, texture);
            }
        }
        if is_full_content {
            globals.i_channel_resolution[0] = [size[0], size[1], 1.0, 0.0];
        }

        let mut ext = slot.boxxy_ext;
        ext.i_full_content = f32::from(u8::from(is_full_content));
        ext.screen_rect = backdrop_rect(site);

        let pane = self.ensure_pane_resources(device, site.mark);
        queue.write_buffer(&pane.globals_buf, 0, bytemuck::bytes_of(&globals));
        queue.write_buffer(&pane.boxxy_ext_buf, 0, bytemuck::bytes_of(&ext));
        queue.write_buffer(
            &pane.user_controls_buf,
            0,
            bytemuck::bytes_of(&slot.user_controls),
        );
        let history_size = [width as u32, height as u32];
        if !slot.uses_previous_frame() {
            pane.history = None;
        } else if pane
            .history
            .as_ref()
            .is_none_or(|h| h.size != history_size || h.format != site.format)
        {
            pane.history = Some(History {
                size: history_size,
                format: site.format,
                views: [(); 2].map(|()| history_view(device, history_size, site.format)),
                last: 0,
            });
        }
        let _ = self.get_or_build_pipeline(device, shader, site.format, !is_full_content);
    }

    /// Draws a slot after [`Self::prepare_slot`], with the viewport already set.
    fn draw_slot(
        &self,
        device: &wgpu::Device,
        pass: &mut wgpu::RenderPass<'_>,
        site: &EffectSite<'_>,
        slot: &PaneShaderSlot,
    ) {
        let shader = &slot.shader;
        let is_full_content = slot.mode == ShaderMode::FullContent;
        let key = PipelineKey {
            sha256: shader.source_sha256,
            format: site.format,
            blend_alpha: !is_full_content,
        };
        let (Some(layout), Some(clamp), Some(repeat), Some(fallback), Some(pane), Some(cached)) = (
            &self.bind_group_layout,
            &self.clamp_sampler,
            &self.repeat_sampler,
            &self.fallback_view,
            self.panes.get(&site.mark),
            self.pipelines.get(&key),
        ) else {
            return;
        };
        let channel = |index: usize| {
            self.channels
                .get(&(shader.source_sha256, index))
                .map_or(fallback, |texture| &texture.view)
        };
        let (channel0, sampler0) = if is_full_content {
            (site.backdrop.unwrap_or(fallback), clamp)
        } else {
            (channel(0), repeat)
        };
        let previous = pane
            .history
            .as_ref()
            .map_or(fallback, |history| &history.views[history.last]);

        let texture = |binding, view| wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::TextureView(view),
        };
        let sampler = |binding, sampler| wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::Sampler(sampler),
        };
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("boxxy-shader-bg"),
            layout,
            entries: &[
                buffer_entry(0, &pane.globals_buf),
                buffer_entry(1, &pane.boxxy_ext_buf),
                buffer_entry(2, &pane.user_controls_buf),
                texture(3, channel0),
                texture(4, channel(1)),
                texture(5, channel(2)),
                texture(6, channel(3)),
                texture(7, previous),
                sampler(8, sampler0),
                sampler(9, repeat),
            ],
        });
        pass.set_pipeline(&cached.pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Draws this frame into the texture that the next one reads as `iPreviousFrame`.
    fn record_history(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        site: &EffectSite<'_>,
        slot: &PaneShaderSlot,
    ) {
        let Some(history) = self.panes.get(&site.mark).and_then(|p| p.history.as_ref()) else {
            return;
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("boxxy-shader-history"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &history.views[1 - history.last],
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        self.draw_slot(device, &mut pass, site, slot);
    }
}

impl<S: 'static> Compositor<S> for BoxxyShaderCompositor<S> {
    fn render(&mut self, f: &mut Frame<'_, S>) {
        let device = f.device;
        let queue = f.queue;
        let clear = f.rt.clear_color();
        let dev_key = f.device_key();
        self.ensure_device_resources(device, queue, dev_key);
        f.prepare_ui();

        self.seen_marks.clear();
        self.any_animating = false;
        self.any_drew = false;

        // Gather active slots from `f.rt.state` before borrowing `f.ui` mutably.
        let state_ref: &S = &f.rt.state;
        f.ui.draw_with_backdrop(f.encoder, f.target, clear, &mut |phase, site| {
            let Some(slot) = (self.provider)(state_ref, site.mark) else {
                return;
            };
            let [x, y, width, height] = slot_rect(site);
            if width < 1.0 || height < 1.0 {
                return;
            }
            match phase {
                EffectPhase::Backdrop(encoder) => {
                    if slot.uses_previous_frame() && !slot.is_asleep() {
                        self.prepare_slot(device, queue, site, &slot);
                        self.record_history(device, encoder, site, &slot);
                    }
                }
                EffectPhase::Draw(pass) => {
                    self.seen_marks.insert(site.mark);
                    self.any_animating |= slot.should_animate();
                    if slot.is_asleep() {
                        return;
                    }
                    self.prepare_slot(device, queue, site, &slot);
                    pass.set_viewport(x, y, width, height, 0.0, 1.0);
                    let [x, y, width, height] = site.scissor;
                    pass.set_scissor_rect(x, y, width, height);
                    self.draw_slot(device, pass, site, &slot);
                    self.any_drew = true;
                    if let Some(history) = self
                        .panes
                        .get_mut(&site.mark)
                        .and_then(|pane| pane.history.as_mut())
                    {
                        history.last = 1 - history.last;
                    }
                }
            }
        });

        // Drop buffers and textures of closed panes while keeping compiled pipelines.
        self.panes.retain(|mark, _| self.seen_marks.contains(mark));
    }

    fn animating(&self) -> bool {
        self.any_animating
    }

    fn draws_own(&self) -> bool {
        self.any_drew
    }

    fn release_gpu(&mut self) {
        self.clear_all_gpu();
    }

    fn trim_caches(&mut self, trim: CacheTrim) -> bool {
        let mut dropped = false;
        for pane in self.panes.values_mut() {
            dropped |= pane.history.take().is_some();
        }
        if matches!(
            trim,
            CacheTrim::Rest { all: true } | CacheTrim::MemoryWarning { all: true }
        ) {
            dropped |= !self.panes.is_empty() || !self.channels.is_empty();
            self.panes.clear();
            self.channels.clear();
        }
        dropped
    }
}

/// The slot in pixels of the render target, as `[x, y, width, height]`. A site's own origin and size
/// are those of the whole target.
fn slot_rect(site: &EffectSite<'_>) -> [f32; 4] {
    let [x, y, width, height] = site.instance.rect;
    let [left, top] = site.origin;
    [
        (x - left).round(),
        (y - top).round(),
        width.round(),
        height.round(),
    ]
}

/// The slot in pixels of [`EffectSite::backdrop`], as `[x, y, width, height]`. That texture always
/// covers the whole window, even when the slot is drawn into the layer of a fading pane.
fn backdrop_rect(site: &EffectSite<'_>) -> [f32; 4] {
    site.instance.rect.map(f32::round)
}

fn history_view(
    device: &wgpu::Device,
    [width, height]: [u32; 2],
    format: wgpu::TextureFormat,
) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("boxxy-shader-history"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        })
        .create_view(&wgpu::TextureViewDescriptor::default())
}

fn upload_picture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    picture: &GeneratedNoiseTexture,
) -> wgpu::TextureView {
    let size = wgpu::Extent3d {
        width: picture.width,
        height: picture.height,
        depth_or_array_layers: 1,
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("boxxy-shader-channel"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &picture.rgba8,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(4 * picture.width),
            rows_per_image: Some(picture.height),
        },
        size,
    );
    texture.create_view(&wgpu::TextureViewDescriptor::default())
}

fn buffer_entry(binding: u32, buffer: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: buffer.as_entire_binding(),
    }
}

const fn sampler_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        count: None,
    }
}

const fn ubo_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

const fn tex_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

#[cfg(test)]
#[path = "compositor_tests.rs"]
mod tests;
