use crate::hud::{HUD_HEIGHT, HUD_WIDTH};
use bytemuck::{Pod, Zeroable};
use log::{info, warn};
use myekraken_core::{AudioFeatureFrame, RenderConfiguration, StereoWaveformFrame};
use myekraken_render::{RendererMetrics, WgpuVisualizerRenderer};
use raw_window_handle::{
    AndroidDisplayHandle, AndroidNdkWindowHandle, RawDisplayHandle, RawWindowHandle,
};
use std::ptr::NonNull;

const BLIT_WGSL: &str = include_str!("blit.wgsl");

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct PresentUniforms {
    display_id: u32,
    palette_shift: u32,
    apply_srgb: u32,
    _pad0: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResolutionMode {
    P540,
    P720,
    P1080,
    Retro,
}

impl ResolutionMode {
    pub fn next(self) -> Self {
        match self {
            Self::P540 => Self::P720,
            Self::P720 => Self::P1080,
            Self::P1080 => Self::Retro,
            Self::Retro => Self::P540,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::P540 => "540p (960x540)",
            Self::P720 => "720p (1280x720)",
            Self::P1080 => "1080p (1920x1080)",
            Self::Retro => "Retro (400x225)",
        }
    }

    pub fn target_dims(self, surface_w: u32, surface_h: u32) -> (u32, u32, bool) {
        let aspect = (surface_w.max(1) as f64) / (surface_h.max(1) as f64);
        match self {
            Self::P540 => {
                let h = 540u32.min(surface_h.max(1));
                let w = ((h as f64) * aspect).round().max(1.0) as u32;
                (w, h, false)
            }
            Self::P720 => {
                let h = 720u32.min(surface_h.max(1));
                let w = ((h as f64) * aspect).round().max(1.0) as u32;
                (w, h, false)
            }
            Self::P1080 => (surface_w.max(1), surface_h.max(1), false),
            Self::Retro => (400, 225, true),
        }
    }
}

pub struct AndroidGpuState {
    surface: wgpu::Surface<'static>,
    surface_config: wgpu::SurfaceConfiguration,
    device: wgpu::Device,
    queue: wgpu::Queue,
    visualizer: WgpuVisualizerRenderer,

    present_pipeline: wgpu::RenderPipeline,
    present_bgl: wgpu::BindGroupLayout,
    /// `[sim_idx][sampler_idx]`: `sampler_idx` 0 = linear (smooth), 1 = nearest (retro).
    present_bgs: [[wgpu::BindGroup; 2]; 2],
    linear_sampler: wgpu::Sampler,
    nearest_sampler: wgpu::Sampler,
    present_uniform_buf: wgpu::Buffer,
    palette_lut_tex: wgpu::Texture,
    palette_lut_view: wgpu::TextureView,
    uploaded_lut_key: Option<([[u8; 4]; 256], u32)>,

    hud_pipeline: wgpu::RenderPipeline,
    hud_bg: wgpu::BindGroup,
    hud_texture: wgpu::Texture,
    hud_visible: bool,

    gpu_summary: String,
    gpu_short_name: String,
    res_mode: ResolutionMode,
}

impl AndroidGpuState {
    pub fn new(
        native_window_ptr: NonNull<std::ffi::c_void>,
        surface_w: u32,
        surface_h: u32,
        res_mode: ResolutionMode,
        hud_visible: bool,
    ) -> Result<Self, String> {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::VULKAN,
            ..Default::default()
        });

        let raw_display_handle = RawDisplayHandle::Android(AndroidDisplayHandle::new());
        let raw_window_handle =
            RawWindowHandle::AndroidNdk(AndroidNdkWindowHandle::new(native_window_ptr));

        // SAFETY: `native_window_ptr` is a valid `ANativeWindow*` owned by AndroidApp for the
        // duration of `InitWindow` .. `TermWindow`. `AndroidGpuState` is dropped on `TermWindow`.
        let surface = unsafe {
            instance
                .create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle {
                    raw_display_handle,
                    raw_window_handle,
                })
                .map_err(|e| format!("create_surface_unsafe failed: {e}"))?
        };

        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
        }))
        .ok_or_else(|| "No Vulkan adapter compatible with Android surface".to_string())?;

        let info = adapter.get_info();
        let adapter_limits = adapter.limits();
        let supports_r16f = WgpuVisualizerRenderer::adapter_supports_r16f_storage(&adapter);
        let sim_format = if supports_r16f {
            wgpu::TextureFormat::R16Float
        } else {
            wgpu::TextureFormat::Rgba16Float
        };
        let required_features = if supports_r16f {
            wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES
        } else {
            wgpu::Features::empty()
        };

        let gpu_short_name = format!("{} ({:?}, {:?})", info.name, info.backend, sim_format);
        let gpu_summary = format!(
            "{} ({:?}, driver='{}' '{}', sim_format={:?})",
            info.name, info.backend, info.driver, info.driver_info, sim_format
        );
        info!("Vulkan Adapter: {gpu_summary}");

        let required_limits = wgpu::Limits::downlevel_defaults().using_resolution(adapter_limits);
        let (device, queue) = pollster::block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("myekraken_tv_device"),
                required_features,
                required_limits,
                memory_hints: wgpu::MemoryHints::Performance,
            },
            None,
        ))
        .map_err(|e| format!("request_device failed: {e}"))?;

        let caps = surface.get_capabilities(&adapter);
        let surface_format = caps
            .formats
            .iter()
            .copied()
            .find(|f| f.is_srgb())
            .or_else(|| caps.formats.first().copied())
            .ok_or_else(|| "Android Vulkan surface reports no supported formats".to_string())?;
        let alpha_mode = caps
            .alpha_modes
            .first()
            .copied()
            .unwrap_or(wgpu::CompositeAlphaMode::Opaque);

        let w = surface_w.max(1);
        let h = surface_h.max(1);
        let surface_config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: surface_format,
            width: w,
            height: h,
            present_mode: wgpu::PresentMode::Fifo,
            desired_maximum_frame_latency: 2,
            alpha_mode,
            view_formats: vec![],
        };
        surface.configure(&device, &surface_config);
        info!(
            "Configured Vulkan surface: {}x{}, format={:?} (is_srgb={}), present_mode=Fifo",
            w,
            h,
            surface_format,
            surface_format.is_srgb()
        );

        let (vis_w, vis_h, retro) = res_mode.target_dims(w, h);
        let visualizer = WgpuVisualizerRenderer::new_with_sim_format(
            &device, &queue, vis_w, vis_h, retro, sim_format,
        );

        let blit_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("tv_fused_present_blit_wgsl"),
            source: wgpu::ShaderSource::Wgsl(BLIT_WGSL.into()),
        });

        let linear_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("tv_linear_sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let nearest_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("tv_nearest_sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });

        // 256x1 sRGB palette LUT baked with gamma on CPU (hardware sRGB -> linear on load).
        let palette_lut_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("tv_palette_lut_tex"),
            size: wgpu::Extent3d {
                width: 256,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let palette_lut_view =
            palette_lut_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let present_uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("tv_present_uniform_buf"),
            size: std::mem::size_of::<PresentUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let present_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("tv_present_bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });

        let present_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("tv_present_pl"),
            bind_group_layouts: &[&present_bgl],
            push_constant_ranges: &[],
        });
        let present_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("tv_fused_present_pipeline"),
            layout: Some(&present_pl),
            vertex: wgpu::VertexState {
                module: &blit_shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &blit_shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: surface_format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let present_bgs = build_present_bgs(
            &device,
            &present_bgl,
            &visualizer,
            &linear_sampler,
            &nearest_sampler,
            &palette_lut_view,
            &present_uniform_buf,
        );

        // Separate viewport-clipped HUD overlay pipeline with hardware alpha blending.
        let hud_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("tv_hud_tex"),
            size: wgpu::Extent3d {
                width: HUD_WIDTH,
                height: HUD_HEIGHT,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let hud_view = hud_texture.create_view(&wgpu::TextureViewDescriptor::default());

        let hud_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("tv_hud_bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let hud_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("tv_hud_pl"),
            bind_group_layouts: &[&hud_bgl],
            push_constant_ranges: &[],
        });
        let hud_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("tv_hud_pipeline"),
            layout: Some(&hud_pl),
            vertex: wgpu::VertexState {
                module: &blit_shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &blit_shader,
                entry_point: Some("hud_fs"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: surface_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });
        let hud_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("tv_hud_bg"),
            layout: &hud_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&hud_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&linear_sampler),
                },
            ],
        });

        Ok(Self {
            surface,
            surface_config,
            device,
            queue,
            visualizer,
            present_pipeline,
            present_bgl,
            present_bgs,
            linear_sampler,
            nearest_sampler,
            present_uniform_buf,
            palette_lut_tex,
            palette_lut_view,
            uploaded_lut_key: None,
            hud_pipeline,
            hud_bg,
            hud_texture,
            hud_visible,
            gpu_summary,
            gpu_short_name,
            res_mode,
        })
    }

    pub fn gpu_summary(&self) -> &str {
        &self.gpu_summary
    }

    pub fn gpu_short_name(&self) -> &str {
        &self.gpu_short_name
    }

    pub fn surface_size(&self) -> (u32, u32) {
        (self.surface_config.width, self.surface_config.height)
    }

    pub fn resolution_mode(&self) -> ResolutionMode {
        self.res_mode
    }

    pub fn metrics(&self) -> RendererMetrics {
        self.visualizer.metrics()
    }

    pub fn set_hud_visible(&mut self, visible: bool) {
        self.hud_visible = visible;
    }

    pub fn upload_hud_pixels(&self, rgba: &[u8]) {
        self.queue.write_texture(
            self.hud_texture.as_image_copy(),
            rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(HUD_WIDTH * 4),
                rows_per_image: Some(HUD_HEIGHT),
            },
            wgpu::Extent3d {
                width: HUD_WIDTH,
                height: HUD_HEIGHT,
                depth_or_array_layers: 1,
            },
        );
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        let w = width.max(1);
        let h = height.max(1);
        if w != self.surface_config.width || h != self.surface_config.height {
            self.device.poll(wgpu::Maintain::Wait);
            self.surface_config.width = w;
            self.surface_config.height = h;
            self.surface.configure(&self.device, &self.surface_config);
            self.apply_resolution_mode(self.res_mode);
        }
    }

    pub fn set_resolution_mode(&mut self, mode: ResolutionMode) {
        self.apply_resolution_mode(mode);
    }

    fn apply_resolution_mode(&mut self, mode: ResolutionMode) {
        self.res_mode = mode;
        let (vis_w, vis_h, retro) =
            mode.target_dims(self.surface_config.width, self.surface_config.height);
        let (_present_rec, sim_rec) =
            self.visualizer
                .ensure_size_detailed(&self.device, &self.queue, vis_w, vis_h, retro);
        if sim_rec {
            self.rebuild_present_bgs();
        }
        let m = self.visualizer.metrics();
        info!(
            "Resolution mode -> {}: sim={}x{}, surface={}x{}, sim_fmt={:?}",
            mode.label(),
            m.sim_width,
            m.sim_height,
            self.surface_config.width,
            self.surface_config.height,
            self.visualizer.sim_format(),
        );
    }

    fn rebuild_present_bgs(&mut self) {
        self.present_bgs = build_present_bgs(
            &self.device,
            &self.present_bgl,
            &self.visualizer,
            &self.linear_sampler,
            &self.nearest_sampler,
            &self.palette_lut_view,
            &self.present_uniform_buf,
        );
    }

    fn sync_palette_lut(&mut self, config: &RenderConfiguration) {
        let gamma = config.parameters.gamma.clamp(0.40, 2.20);
        let lut_rgba: [[u8; 4]; 256] = std::array::from_fn(|i| {
            let s = config.palette_stops[i];
            let r = (s.red.max(0.0).powf(gamma).clamp(0.0, 1.0) * 255.0).round() as u8;
            let g = (s.green.max(0.0).powf(gamma).clamp(0.0, 1.0) * 255.0).round() as u8;
            let b = (s.blue.max(0.0).powf(gamma).clamp(0.0, 1.0) * 255.0).round() as u8;
            [r, g, b, 255]
        });
        let key = (lut_rgba, gamma.to_bits());
        if self.uploaded_lut_key.as_ref() != Some(&key) {
            self.queue.write_texture(
                self.palette_lut_tex.as_image_copy(),
                bytemuck::cast_slice(&lut_rgba),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(256 * 4),
                    rows_per_image: Some(1),
                },
                wgpu::Extent3d {
                    width: 256,
                    height: 1,
                    depth_or_array_layers: 1,
                },
            );
            self.uploaded_lut_key = Some(key);
        }
    }

    pub fn render_frame(
        &mut self,
        config: &RenderConfiguration,
        features: &AudioFeatureFrame,
        waveform: &StereoWaveformFrame,
        dt: f32,
    ) {
        let surface_tex = match self.surface.get_current_texture() {
            Ok(tex) => tex,
            Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                self.surface.configure(&self.device, &self.surface_config);
                return;
            }
            Err(wgpu::SurfaceError::Timeout) => {
                warn!("Vulkan surface acquire timed out");
                return;
            }
            Err(err) => {
                warn!("Vulkan surface error: {err:?}");
                return;
            }
        };

        self.sync_palette_lut(config);

        let retro = self.res_mode == ResolutionMode::Retro;
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("tv_single_submit_encoder"),
            });

        // 1. Encode simulation passes only (skips `present_kernel` + `present_texture` completely).
        let (sim_recreated, sim_out_idx, palette_shift) = self.visualizer.encode_sim_frame(
            &mut encoder,
            &self.device,
            &self.queue,
            config,
            retro,
            features,
            waveform,
            dt,
        );
        if sim_recreated {
            self.rebuild_present_bgs();
        }

        let pu = PresentUniforms {
            display_id: config.display_transform.shader_id(),
            palette_shift,
            apply_srgb: if self.surface_config.format.is_srgb() {
                0
            } else {
                1
            },
            _pad0: 0,
        };
        self.queue
            .write_buffer(&self.present_uniform_buf, 0, bytemuck::bytes_of(&pu));

        // 2. Fused present + display-fold + LUT + optional viewport-clipped HUD in ONE render pass!
        let view = surface_tex
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let sampler_idx = usize::from(retro);
        {
            let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("tv_fused_present_pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            rpass.set_pipeline(&self.present_pipeline);
            rpass.set_bind_group(0, &self.present_bgs[sim_out_idx][sampler_idx], &[]);
            rpass.draw(0..3, 0..1);

            if self.hud_visible {
                let sw = self.surface_config.width.max(1) as f32;
                let sh = self.surface_config.height.max(1) as f32;
                let scale = (sh / 740.0).clamp(0.8, 2.5);
                let margin = (44.0 * (sh / 1080.0)).round();
                let w_px = ((HUD_WIDTH as f32) * scale).round().min(sw - margin);
                let h_px = ((HUD_HEIGHT as f32) * scale).round().min(sh - margin);
                rpass.set_viewport(margin, margin, w_px.max(1.0), h_px.max(1.0), 0.0, 1.0);
                rpass.set_pipeline(&self.hud_pipeline);
                rpass.set_bind_group(0, &self.hud_bg, &[]);
                rpass.draw(0..3, 0..1);
            }
        }

        // Single queue submission per frame (zero fragment -> compute cross-submit bubble).
        self.queue.submit(Some(encoder.finish()));
        surface_tex.present();
    }
}

fn build_present_bgs(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    visualizer: &WgpuVisualizerRenderer,
    linear_sampler: &wgpu::Sampler,
    nearest_sampler: &wgpu::Sampler,
    palette_lut_view: &wgpu::TextureView,
    uniform_buf: &wgpu::Buffer,
) -> [[wgpu::BindGroup; 2]; 2] {
    std::array::from_fn(|sim_idx| {
        let sim_view = visualizer.sim_view(sim_idx);
        let mk = |samp: &wgpu::Sampler| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("tv_present_bg"),
                layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(sim_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(samp),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(palette_lut_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: uniform_buf.as_entire_binding(),
                    },
                ],
            })
        };
        [mk(linear_sampler), mk(nearest_sampler)]
    })
}
