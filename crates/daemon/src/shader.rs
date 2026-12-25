use std::{
    borrow::Cow,
    cell::Cell,
    fs,
    num::NonZeroIsize,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use deskbloom_shared::{
    Config, Kind, Scaling, Wallpaper, append_log,
    builtins::Builtin,
    reactive::{
        Effects, PointerSample, Quality, REACTIVE_BYTES, REACTIVE_FLOATS, Reactive,
        display_position, fold_clock,
    },
    shaders::{
        MAX_SHADER_BYTES, VERTEX, VERTEX_HLSL, compile_hlsl, find_precompiled_spirv, read_hlsl,
        uniforms, validate_wgsl_source,
    },
    validate_local_file,
};
use raw_window_handle::{
    RawDisplayHandle, RawWindowHandle, Win32WindowHandle, WindowsDisplayHandle,
};
use wgpu::*;
use windows::Win32::{
    Foundation::{HWND, POINT},
    Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1},
    UI::{
        Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON},
        WindowsAndMessaging::{
            GA_ROOT, GWL_EXSTYLE, GetAncestor, GetCursorPos, GetSystemMetrics, GetWindowLongPtrW,
            SM_SWAPBUTTON, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
            SetWindowLongPtrW, SetWindowPos, WS_EX_NOREDIRECTIONBITMAP, WindowFromPoint,
        },
    },
};

use crate::{governor, shell::Bounds, spectrum::Analysis};

const OCCLUSION_POLL_INTERVAL: Duration = Duration::from_millis(300);

enum Code {
    Wgsl(Cow<'static, str>),
    SpirV(Vec<u32>),
    Hlsl(String),
}

impl Code {
    fn read(item: &Wallpaper, allow_passthrough: bool) -> Result<Self> {
        if item.kind.builtin() {
            return Builtin::find(&item.id)
                .map(|builtin| Self::Wgsl(builtin.code().into()))
                .context("This built-in shader is not part of this DeskBloom version");
        }
        let path = item
            .path
            .as_deref()
            .context("Wallpaper source file is unavailable")?;
        let path = validate_local_file(path, Some(MAX_SHADER_BYTES))?;
        if item.kind == Kind::Wgsl {
            let source = fs::read_to_string(&path).context("Shader file must be valid UTF-8")?;
            validate_wgsl_source(&source)?;
            return Ok(Self::Wgsl(source.into()));
        }
        let source = read_hlsl(&path)?;
        if let Some(words) = find_precompiled_spirv(&path) {
            return Ok(Self::SpirV(words));
        }
        match compile_hlsl(&path) {
            Ok(words) => Ok(Self::SpirV(words)),
            Err(_) if allow_passthrough => {
                // Universal Windows fallback: compile HLSL in-process via built-in d3dcompiler_47.dll
                // when no SPIR-V-capable dxc.exe is present on the user's machine.
                Ok(Self::Hlsl(source))
            }
            Err(dxc_err) => Err(dxc_err),
        }
    }
}

pub(crate) struct Gpu {
    pub(crate) instance: Instance,
    pub(crate) adapter: Adapter,
    pub(crate) device: Device,
    pub(crate) queue: Queue,
    lost: Arc<AtomicBool>,
    /// Made before `instance`, to notice when its list of displays is out of date.
    displays: Option<IDXGIFactory1>,
}

impl Gpu {
    fn instance(backends: Backends) -> Instance {
        let mut desc = InstanceDescriptor::new_without_display_handle();
        desc.backends = backends;
        Instance::new(desc)
    }

    /// Open a device, and the surface it draws to if `surface` makes one.
    ///
    /// Direct3D 12 comes first and alone: only it can stretch a smaller picture
    /// over the display, and each further backend loads another driver.
    fn open(
        surface: impl Fn(&Instance) -> Result<Option<Surface<'static>>>,
    ) -> Result<(Self, Option<Surface<'static>>)> {
        let attempt = |backends| -> Result<_> {
            // SAFETY: Creates a DXGI object that this structure owns.
            let displays = unsafe { CreateDXGIFactory1() }.ok();
            let instance = Self::instance(backends);
            let surface = surface(&instance)?;
            let mut gpu = Self::new(instance, surface.as_ref())?;
            gpu.displays = displays;
            Ok((gpu, surface))
        };
        let direct3d = attempt(Backends::DX12);
        if let Ok((gpu, _)) = &direct3d
            && gpu.adapter.get_info().device_type != DeviceType::Cpu
        {
            return direct3d;
        }
        drop(direct3d);
        attempt(Backends::DX12 | Backends::VULKAN | Backends::GL)
    }

    /// A device that draws to no window, for thumbnails.
    pub(crate) fn offscreen() -> Result<Self> {
        Ok(Self::open(|_| Ok(None))?.0)
    }

    /// Whether the driver dropped this device, so a new one is needed.
    pub(crate) fn lost(&self) -> bool {
        self.lost.load(Ordering::Relaxed)
    }

    /// Whether displays or graphics cards changed since this device was opened,
    /// for example after sleep. Drawing on with the old one appears to make
    /// Windows list them again for every frame, and that memory adds up.
    pub(crate) fn outdated(&self) -> bool {
        self.displays
            .as_ref()
            // SAFETY: Read-only query on a live factory.
            .is_some_and(|factory| !unsafe { factory.IsCurrent() }.as_bool())
    }

    fn new(instance: Instance, surface: Option<&Surface<'_>>) -> Result<Self> {
        let adapter = pollster::block_on(instance.request_adapter(&RequestAdapterOptions {
            power_preference: PowerPreference::LowPower,
            compatible_surface: surface,
            ..Default::default()
        }))
        .or_else(|_| {
            pollster::block_on(instance.request_adapter(&RequestAdapterOptions {
                power_preference: PowerPreference::None,
                compatible_surface: surface,
                ..Default::default()
            }))
        })
        .or_else(|_| {
            pollster::block_on(instance.request_adapter(&RequestAdapterOptions {
                power_preference: PowerPreference::None,
                compatible_surface: surface,
                force_fallback_adapter: true,
                ..Default::default()
            }))
        })
        .context("No compatible graphics adapter found")?;
        let required_features = if adapter.features().contains(Features::PASSTHROUGH_SHADERS) {
            Features::PASSTHROUGH_SHADERS
        } else {
            Features::empty()
        };
        let memory_hints = MemoryHints::Manual {
            suballocated_device_memory_block_size: 4 * 1024 * 1024..16 * 1024 * 1024,
        };
        // The default sets aside room for a million bindings, about 32 MB.
        let limits = |base: Limits| Limits {
            max_non_sampler_bindings: 1024,
            ..base
        };
        let (device, queue) = pollster::block_on(adapter.request_device(&DeviceDescriptor {
            required_features,
            required_limits: limits(Limits::default()),
            // SAFETY: Passthrough shaders only run validated local HLSL compiled by D3DCompile.
            experimental_features: unsafe { ExperimentalFeatures::enabled() },
            memory_hints: memory_hints.clone(),
            ..Default::default()
        }))
        .or_else(|_| {
            pollster::block_on(adapter.request_device(&DeviceDescriptor {
                required_features,
                required_limits: limits(
                    Limits::downlevel_defaults().using_resolution(adapter.limits()),
                ),
                // SAFETY: Passthrough shaders only run validated local HLSL compiled by D3DCompile.
                experimental_features: unsafe { ExperimentalFeatures::enabled() },
                memory_hints,
                ..Default::default()
            }))
        })?;
        let lost = Arc::new(AtomicBool::new(false));
        let flag = lost.clone();
        device.set_device_lost_callback(move |_, _| flag.store(true, Ordering::Relaxed));
        Ok(Self {
            instance,
            adapter,
            device,
            queue,
            lost,
            displays: None,
        })
    }
}

pub struct Shader {
    pipeline: RenderPipeline,
    /// The common values, then the reactive ones at `REACTIVE_OFFSET` if used.
    uniforms: Buffer,
    group: BindGroup,
}

const COMMON_BYTES: u64 = 80;
/// Every graphics card accepts a binding that starts at a multiple of 256.
const REACTIVE_OFFSET: u64 = 256;

/// Values for one frame; the second block exists only for reactive built-ins.
type FrameData = ([f32; 20], Option<[f32; REACTIVE_FLOATS]>);

impl Shader {
    fn new(gpu: &Gpu, item: &Wallpaper, format: TextureFormat) -> Result<Self> {
        let allow_passthrough = gpu
            .device
            .features()
            .contains(Features::PASSTHROUGH_SHADERS);
        let code = Code::read(item, allow_passthrough)?;
        let d = &gpu.device;
        let errors = d.push_error_scope(ErrorFilter::Validation);
        let (vertex, fragment) = match &code {
            Code::Wgsl(wgsl) => (
                d.create_shader_module(ShaderModuleDescriptor {
                    label: Some("Fullscreen triangle"),
                    source: ShaderSource::Wgsl(VERTEX.into()),
                }),
                d.create_shader_module(ShaderModuleDescriptor {
                    label: Some(&item.title),
                    source: ShaderSource::Wgsl(Cow::Borrowed(wgsl)),
                }),
            ),
            Code::SpirV(words) => (
                d.create_shader_module(ShaderModuleDescriptor {
                    label: Some("Fullscreen triangle"),
                    source: ShaderSource::Wgsl(VERTEX.into()),
                }),
                d.create_shader_module(ShaderModuleDescriptor {
                    label: Some(&item.title),
                    source: ShaderSource::SpirV(Cow::Borrowed(words)),
                }),
            ),
            Code::Hlsl(hlsl) => {
                // SAFETY: Both HLSL shaders have been validated (no null bytes / #include) and
                // match the fixed DeskBloomUniforms cbuffer (b0) and SV_VertexID/TEXCOORD0 signature.
                unsafe {
                    (
                        d.create_shader_module_passthrough(ShaderModuleDescriptorPassthrough {
                            label: Some("Fullscreen triangle HLSL"),
                            entry_points: Cow::Borrowed(&[PassthroughShaderEntryPoint {
                                name: Cow::Borrowed("vs_main"),
                                workgroup_size: (0, 0, 0),
                            }]),
                            hlsl: Some(Cow::Borrowed(VERTEX_HLSL)),
                            ..Default::default()
                        }),
                        d.create_shader_module_passthrough(ShaderModuleDescriptorPassthrough {
                            label: Some(&item.title),
                            entry_points: Cow::Borrowed(&[PassthroughShaderEntryPoint {
                                name: Cow::Borrowed("fs_main"),
                                workgroup_size: (0, 0, 0),
                            }]),
                            hlsl: Some(Cow::Borrowed(hlsl)),
                            ..Default::default()
                        }),
                    )
                }
            }
        };
        let mut blocks = vec![(0, COMMON_BYTES)];
        if item.inputs().reactive {
            blocks.push((REACTIVE_OFFSET, REACTIVE_BYTES));
        }
        let uniforms = d.create_buffer(&BufferDescriptor {
            label: Some("Wallpaper uniforms"),
            size: blocks.iter().map(|(at, size)| at + size).max().unwrap_or(0),
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let layout = d.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: None,
            entries: &(0..)
                .zip(&blocks)
                .map(|(binding, (_, size))| BindGroupLayoutEntry {
                    binding,
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Buffer {
                        ty: BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: BufferSize::new(*size),
                    },
                    count: None,
                })
                .collect::<Vec<_>>(),
        });
        let group = d.create_bind_group(&BindGroupDescriptor {
            label: None,
            layout: &layout,
            entries: &(0..)
                .zip(&blocks)
                .map(|(binding, (offset, size))| BindGroupEntry {
                    binding,
                    resource: BindingResource::Buffer(BufferBinding {
                        buffer: &uniforms,
                        offset: *offset,
                        size: BufferSize::new(*size),
                    }),
                })
                .collect::<Vec<_>>(),
        });
        let pipeline_layout = d.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = d.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some(&item.title),
            layout: Some(&pipeline_layout),
            vertex: VertexState {
                module: &vertex,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(FragmentState {
                module: &fragment,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(format.into())],
            }),
            primitive: PrimitiveState::default(),
            depth_stencil: None,
            multisample: MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        if let Some(error) = pollster::block_on(errors.pop()) {
            bail!("{}: {error}", item.title);
        }
        Ok(Self {
            pipeline,
            uniforms,
            group,
        })
    }

    fn draw(&self, gpu: &Gpu, target: &Texture, data: &FrameData, encoder: &mut CommandEncoder) {
        // Each write costs a temporary buffer, so send both blocks in one.
        let mut bytes = [0u8; (REACTIVE_OFFSET + REACTIVE_BYTES) as usize];
        let length = (self.uniforms.size() as usize).min(bytes.len());
        bytes[..COMMON_BYTES as usize].copy_from_slice(bytemuck::cast_slice(&data.0));
        if let Some(values) = &data.1 {
            bytes[REACTIVE_OFFSET as usize..].copy_from_slice(bytemuck::cast_slice(values));
        }
        gpu.queue.write_buffer(&self.uniforms, 0, &bytes[..length]);
        let view = target.create_view(&TextureViewDescriptor::default());
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            color_attachments: &[Some(RenderPassColorAttachment {
                view: &view,
                resolve_target: None,
                depth_slice: None,
                ops: Operations {
                    load: LoadOp::Clear(Color::BLACK),
                    store: StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.group, &[]);
        pass.draw(0..3, 0..1);
    }
}

pub struct DesktopShader {
    hwnd: HWND,
    surface: Surface<'static>,
    surface_config: SurfaceConfiguration,
    shader: Shader,
    gpu: Arc<Gpu>,
    id: String,
    builtin: bool,
    /// Size of the swapchain at full detail.
    full_size: (u32, u32),
    /// DX12 stretches a smaller swapchain over the window; others do not.
    scalable: bool,
    clock: f64,
    last_draw: Instant,
    reactive: Option<Reactive>,
    source_aspect: f32,
    origin: [i32; 2],
    window_size: [u32; 2],
    occlusion: Cell<(Instant, bool)>,
}

fn client_dimensions(hwnd: HWND, fallback: Bounds) -> (u32, u32) {
    let mut rect = windows::Win32::Foundation::RECT::default();
    // SAFETY: Read-only client rect query on a live daemon-owned window.
    if unsafe { windows::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut rect) }.is_ok() {
        let w = rect.right.saturating_sub(rect.left);
        let h = rect.bottom.saturating_sub(rect.top);
        if w > 0 && h > 0 {
            return (w as u32, h as u32);
        }
    }
    (fallback.width.max(1), fallback.height.max(1))
}

fn surface_render_size(
    width: u32,
    height: u32,
    backend: Backend,
    lite: bool,
    max_dim: u32,
) -> (u32, u32) {
    let max_dim = max_dim.max(1);
    let w = width.clamp(1, max_dim);
    let h = height.clamp(1, max_dim);
    // Vulkan and OpenGL swapchains render 1:1 into the window without stretching,
    // so only cap when DXGI_SCALING_STRETCH (DX12) handles upscale cleanly, and
    // keep 1080p native on non-4K monitors to prevent half/corner-clipped output.
    if backend != Backend::Dx12 || (!lite && w <= 1920 && h <= 1080) {
        return (w, h);
    }
    let (max_w, max_h) = if lite { (1920, 1080) } else { (2560, 1440) };
    let max_w = max_w.min(max_dim);
    let max_h = max_h.min(max_dim);
    if w <= max_w && h <= max_h {
        return (w, h);
    }
    let scale = (max_w as f64 / w as f64).min(max_h as f64 / h as f64);
    (
        ((w as f64 * scale).round() as u32).clamp(1, max_dim),
        ((h as f64 * scale).round() as u32).clamp(1, max_dim),
    )
}

impl DesktopShader {
    pub fn new(
        shared_gpu: Option<&Arc<Gpu>>,
        hwnd: HWND,
        bounds: Bounds,
        item: &Wallpaper,
        lite: bool,
    ) -> Result<(Self, Arc<Gpu>)> {
        let hwnd_raw = hwnd;
        let hwnd = NonZeroIsize::new(hwnd.0 as isize).context("Missing desktop window")?;
        let create_surface = |instance: &Instance| -> Result<Surface<'static>> {
            // SAFETY: The window and renderer outlive this surface.
            Ok(unsafe {
                instance.create_surface_unsafe(SurfaceTargetUnsafe::RawHandle {
                    raw_display_handle: Some(
                        RawDisplayHandle::Windows(WindowsDisplayHandle::new()),
                    ),
                    raw_window_handle: RawWindowHandle::Win32(Win32WindowHandle::new(hwnd)),
                })
            }?)
        };
        let shared = shared_gpu.and_then(|gpu| {
            let surface = create_surface(&gpu.instance).ok()?;
            gpu.adapter
                .is_surface_supported(&surface)
                .then(|| (gpu.clone(), surface))
        });
        let (gpu, surface) = match shared {
            Some(shared) => shared,
            None => {
                let (gpu, surface) = Gpu::open(|instance| create_surface(instance).map(Some))?;
                let info = gpu.adapter.get_info();
                append_log(
                    "daemon.log",
                    "INFO",
                    &format!("Drawing with {} ({:?})", info.name, info.backend),
                );
                (Arc::new(gpu), surface.context("Missing desktop surface")?)
            }
        };
        let info = gpu.adapter.get_info();
        if info.backend == Backend::Gl {
            // OpenGL/WGL presents via GDI redirection and is invisible when
            // WS_EX_NOREDIRECTIONBITMAP is set on the target window.
            // SAFETY: hwnd_raw is a live daemon-owned child window on this thread.
            unsafe {
                let ex_style = GetWindowLongPtrW(hwnd_raw, GWL_EXSTYLE);
                let stripped = ex_style & !(WS_EX_NOREDIRECTIONBITMAP.0 as isize);
                if stripped != ex_style {
                    SetWindowLongPtrW(hwnd_raw, GWL_EXSTYLE, stripped);
                    let _ = SetWindowPos(
                        hwnd_raw,
                        None,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                    );
                }
            }
        }
        let effective_lite = lite
            || matches!(
                info.device_type,
                DeviceType::IntegratedGpu | DeviceType::Cpu | DeviceType::VirtualGpu
            );
        let max_dim = gpu.device.limits().max_texture_dimension_2d;
        let (client_w, client_h) = client_dimensions(hwnd_raw, bounds);
        let (render_w, render_h) =
            surface_render_size(client_w, client_h, info.backend, effective_lite, max_dim);
        let mut surface_config = surface
            .get_default_config(&gpu.adapter, render_w, render_h)
            .context("Wallpaper surface is incompatible with this GPU")?;
        let caps = surface.get_capabilities(&gpu.adapter);
        if caps.alpha_modes.contains(&CompositeAlphaMode::Opaque) {
            surface_config.alpha_mode = CompositeAlphaMode::Opaque;
        }
        // Reactive built-ins write display-ready colours, so an sRGB surface
        // would brighten them a second time.
        let linear = surface_config.format.remove_srgb_suffix();
        let reactive = item.inputs().reactive;
        if reactive && caps.formats.contains(&linear) {
            surface_config.format = linear;
        }
        surface_config.desired_maximum_frame_latency = 1;
        surface_config.present_mode = PresentMode::Fifo;
        surface.configure(&gpu.device, &surface_config);
        let shader = Shader::new(&gpu, item, surface_config.format)?;
        let mut desktop = Self {
            hwnd: hwnd_raw,
            surface,
            surface_config,
            shader,
            gpu: gpu.clone(),
            id: item.id.clone(),
            builtin: item.kind.builtin(),
            full_size: (render_w, render_h),
            scalable: info.backend == Backend::Dx12,
            clock: 0.0,
            last_draw: Instant::now(),
            reactive: reactive.then(Reactive::default),
            source_aspect: item.width as f32 / item.height.max(1) as f32,
            origin: [bounds.x, bounds.y],
            window_size: [bounds.width.max(1), bounds.height.max(1)],
            occlusion: Cell::new((Instant::now() - OCCLUSION_POLL_INTERVAL, false)),
        };
        // Present frame 0 before ShowWindow so newly attached surfaces never flash blank.
        desktop.present(&Config::default(), &Inputs::default(), 1.0)?;
        Ok((desktop, gpu))
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    /// Whether the pointer recently moved over this reactive wallpaper.
    pub fn pointer_moving(&self) -> bool {
        self.reactive.as_ref().is_some_and(Reactive::pointer_moving)
    }

    pub fn is_occluded(&self) -> bool {
        let (last_at, last_val) = self.occlusion.get();
        if last_at.elapsed() < OCCLUSION_POLL_INTERVAL {
            return last_val;
        }
        let occluded = governor::is_hwnd_occluded(self.hwnd);
        self.occlusion.set((Instant::now(), occluded));
        occluded
    }

    /// Returns `false` without drawing while other windows hide the wallpaper.
    pub fn draw(&mut self, config: &Config, inputs: &Inputs, detail: f32) -> Result<bool> {
        if self.surface_config.width == 0 || self.surface_config.height == 0 || self.is_occluded() {
            return Ok(false);
        }
        self.present(config, inputs, detail).map(|()| true)
    }

    fn set_detail(&mut self, detail: f32) {
        let scaled = |size: u32| ((size as f32 * detail).round() as u32).max(1);
        let (width, height) = (scaled(self.full_size.0), scaled(self.full_size.1));
        if self.scalable
            && (self.surface_config.width, self.surface_config.height) != (width, height)
        {
            self.surface_config.width = width;
            self.surface_config.height = height;
            self.surface
                .configure(&self.gpu.device, &self.surface_config);
        }
    }

    fn present(&mut self, config: &Config, inputs: &Inputs, automatic: f32) -> Result<()> {
        let item = config.wallpaper(&self.id);
        let effects = item.map_or_else(Effects::default, Wallpaper::effects);
        let (mouse_on, audio_on) = item.map_or((false, false), |item| config.reactions(item));
        let pointer = inputs.pointer.filter(|_| mouse_on);
        let audio = inputs.audio.filter(|_| audio_on);
        let detail = effects.quality.detail(automatic);
        if self.builtin {
            self.set_detail(detail);
        }

        use CurrentSurfaceTexture::*;
        let frame = match self.surface.get_current_texture() {
            Success(frame) | Suboptimal(frame) => frame,
            Timeout | Occluded => return Ok(()),
            Outdated => {
                self.surface
                    .configure(&self.gpu.device, &self.surface_config);
                return Ok(());
            }
            Lost => bail!("The desktop graphics surface was lost"),
            Validation => bail!("The desktop graphics surface failed validation"),
        };
        let step = self.last_draw.elapsed().as_secs_f32();
        self.last_draw = Instant::now();
        // Adding up steps keeps the picture in place when the speed changes.
        self.clock += f64::from(step.min(0.25) * config.shader_speed);
        let sample = pointer.map(|pointer| pointer.sample(self.origin, self.window_size));
        let reactive = self.reactive.as_mut().map(|state| {
            let speed = config.shader_speed * effects.speed;
            let frame = audio.as_ref().map(|audio| &audio.frame);
            state.advance(
                step,
                sample.map(|(sample, _)| sample),
                frame,
                &effects,
                speed,
            );
            state.uniforms(&effects, detail)
        });
        let mouse = sample.map_or([0.0; 4], |(sample, inside)| {
            [
                sample.position[0],
                sample.position[1],
                f32::from(sample.pressed),
                f32::from(inside),
            ]
        });
        let data = uniforms(
            [self.surface_config.width, self.surface_config.height],
            if self.builtin {
                fold_clock(self.clock)
            } else {
                self.clock as f32
            },
            config.shader_color,
            audio.map_or([0.0; 4], |audio| audio.levels),
            mouse,
            config.scaling,
            self.source_aspect,
        );
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        self.shader
            .draw(&self.gpu, &frame.texture, &(data, reactive), &mut encoder);
        let submitted = self.gpu.queue.submit([encoder.finish()]);
        // Sleep until the picture is done. Presenting sooner makes some drivers
        // check for it again and again, which costs processor time.
        let _ = self.gpu.device.poll(PollType::Wait {
            submission_index: submitted,
            timeout: Some(Duration::from_millis(100)),
        });
        self.gpu.queue.present(frame);
        Ok(())
    }
}

/// Input state shared by every display for one round of drawing.
#[derive(Clone, Copy, Default)]
pub struct Inputs {
    pub pointer: Option<Pointer>,
    pub audio: Option<Analysis>,
}

#[derive(Clone, Copy)]
pub struct Pointer {
    point: POINT,
    /// The desktop itself is under the pointer, not a window or the taskbar.
    on_desktop: bool,
    pressed: bool,
}

impl Pointer {
    /// Look at the pointer once. This reads its state and hooks nothing.
    pub fn read() -> Option<Self> {
        let mut point = POINT::default();
        // SAFETY: Read-only queries; `point` is a valid writable Win32 point.
        unsafe {
            GetCursorPos(&mut point).ok()?;
            let root = GetAncestor(WindowFromPoint(point), GA_ROOT);
            let on_desktop = governor::is_desktop_shell_window(root);
            // This call reports physical buttons, so follow a swapped mouse.
            let button = if GetSystemMetrics(SM_SWAPBUTTON) != 0 {
                VK_RBUTTON
            } else {
                VK_LBUTTON
            };
            let pressed = on_desktop && GetAsyncKeyState(button.0.into()) as u16 & 0x8000 != 0;
            Some(Self {
                point,
                on_desktop,
                pressed,
            })
        }
    }

    /// Position on one display, and whether the pointer is anywhere inside it.
    fn sample(&self, origin: [i32; 2], size: [u32; 2]) -> (PointerSample, bool) {
        let (position, inside) = display_position([self.point.x, self.point.y], origin, size);
        let sample = PointerSample {
            position,
            active: inside && self.on_desktop,
            pressed: self.pressed,
        };
        (sample, inside)
    }
}

/// Whether the governor may lower this wallpaper's detail to save GPU time.
pub fn adjustable(item: &Wallpaper) -> bool {
    item.kind.builtin() && item.effects().quality == Quality::Auto
}

pub fn thumbnail(gpu: &Gpu, item: &Wallpaper, path: &Path) -> Result<()> {
    let effects = Effects::default();
    let reactive = Reactive::showcase(&effects).uniforms(&effects, 1.0);
    let pixels = render_still(gpu, item, reactive)?;
    save_png(path, STILL[0], STILL[1], &pixels)
}

const STILL: [u32; 2] = [640, 360];

fn render_still(gpu: &Gpu, item: &Wallpaper, reactive: [f32; REACTIVE_FLOATS]) -> Result<Vec<u8>> {
    const W: u32 = STILL[0];
    const H: u32 = STILL[1];
    let format = TextureFormat::Rgba8Unorm;
    let shader = Shader::new(gpu, item, format)?;
    let size = Extent3d {
        width: W,
        height: H,
        depth_or_array_layers: 1,
    };
    let texture = gpu.device.create_texture(&TextureDescriptor {
        label: None,
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format,
        usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let buffer = gpu.device.create_buffer(&BufferDescriptor {
        label: None,
        size: (W * H * 4) as u64,
        usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    shader.draw(
        gpu,
        &texture,
        &(
            uniforms(
                [W, H],
                0.65,
                [255; 3],
                [0.0; 4],
                [0.0; 4],
                Scaling::Fill,
                16.0 / 9.0,
            ),
            Some(reactive),
        ),
        &mut encoder,
    );
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        TexelCopyBufferInfo {
            buffer: &buffer,
            layout: TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(W * 4),
                rows_per_image: Some(H),
            },
        },
        size,
    );
    let index = gpu.queue.submit([encoder.finish()]);
    let (tx, rx) = mpsc::channel();
    buffer.slice(..).map_async(MapMode::Read, move |result| {
        let _ = tx.send(result);
    });
    gpu.device.poll(PollType::Wait {
        submission_index: index,
        timeout: Some(Duration::from_secs(5)),
    })?;
    rx.recv_timeout(Duration::from_secs(2))??;
    let pixels = buffer.slice(..).get_mapped_range()?;
    Ok(pixels.to_vec())
}

pub fn save_png(path: &Path, width: u32, height: u32, pixels: &[u8]) -> Result<()> {
    let file = fs::File::create(path)?;
    let mut encoder = png::Encoder::new(file, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header()?.write_image_data(pixels)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use deskbloom_shared::{builtins::BUILTINS, reactive::AudioFrame};

    use super::*;

    /// Average change per colour channel between two pictures, 0 to 255.
    fn difference(a: &[u8], b: &[u8]) -> f64 {
        let total: u64 = a
            .iter()
            .zip(b)
            .map(|(a, b)| u64::from(a.abs_diff(*b)))
            .sum();
        total as f64 / a.len() as f64
    }

    /// Renders with whatever adapter the machine has; CI uses Windows' own
    /// software renderer, which goes through the same shader compiler as a GPU.
    #[test]
    fn builtins_draw_and_react_to_each_input_they_claim() {
        let gpu = Gpu::offscreen().unwrap();
        println!("adapter: {:?}", gpu.adapter.get_info());
        let effects = Effects::default();
        let settle = |pointer: bool, audio: bool| {
            let mut state = Reactive::default();
            for index in 0..30 {
                let seconds = index as f32 / 30.0;
                let sample = PointerSample {
                    position: [0.3 + 0.3 * seconds, 0.75],
                    active: true,
                    pressed: index == 20,
                };
                let frame = AudioFrame::demo(seconds);
                state.advance(
                    1.0 / 30.0,
                    pointer.then_some(sample),
                    audio.then_some(&frame),
                    &effects,
                    1.0,
                );
            }
            state.uniforms(&effects, 1.0)
        };
        for builtin in &BUILTINS {
            let item = builtin.wallpaper();
            let started = Instant::now();
            let idle = render_still(&gpu, &item, settle(false, false)).unwrap();
            let elapsed = started.elapsed();
            let colours: std::collections::HashSet<_> = idle.chunks_exact(4).collect();
            assert!(colours.len() > 500, "{} looks blank", item.title);
            let mouse = render_still(&gpu, &item, settle(true, false)).unwrap();
            let audio = render_still(&gpu, &item, settle(false, true)).unwrap();
            let (mouse, audio) = (difference(&idle, &mouse), difference(&idle, &audio));
            println!(
                "{}: first picture {elapsed:?}, mouse {mouse:.2}, audio {audio:.2}",
                item.title
            );
            assert_eq!(mouse > 0.5, item.inputs().mouse, "{} mouse", item.title);
            assert_eq!(audio > 0.5, item.inputs().audio, "{} audio", item.title);
        }
    }
}
