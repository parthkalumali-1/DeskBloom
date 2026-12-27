#![windows_subsystem = "windows"]

mod art;
mod live_preview;
mod style;
mod video_preview;
mod views;
mod winter;

use std::{
    collections::HashMap,
    fs,
    os::windows::process::CommandExt,
    path::PathBuf,
    process::{Child, Command as Process, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use deskbloom_shared::{
    Command, Config, Reply, Snapshot, Wallpaper, append_log, config_dir, dpi_awareness,
    is_packaged, lock_name, reactive::Effects, send, updater, validate_thumbnail_path,
};
use eframe::egui::{
    self, Align2, Color32, Context, Image, Rect, Stroke, StrokeKind, Ui, Vec2, ViewportCommand,
    emath::GuiRounding, pos2, vec2,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::{
    Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM},
    Graphics::Dwm::{
        DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmIsCompositionEnabled,
        DwmSetWindowAttribute,
    },
    System::Threading::{
        CreateMutexW, GetCurrentProcessId, OpenMutexW, OpenProcess, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW, ReleaseMutex,
        SYNCHRONIZATION_SYNCHRONIZE,
    },
    UI::{
        Shell::ShellExecuteW,
        WindowsAndMessaging::{
            EnumWindows, GetWindowTextW, GetWindowThreadProcessId, MB_ICONERROR, MB_OK,
            MessageBoxW, SW_RESTORE, SW_SHOWNORMAL, SetForegroundWindow, ShowWindow,
        },
    },
};
use windows::core::{BOOL, HSTRING, PCWSTR, PWSTR, w};

use style::{MUTED, TEXT, Tone, button, child, icon, rect, text};

fn main() {
    dpi_awareness();
    install_panic_hook();
    if let Err(error) = launch() {
        let message = error.to_string();
        eprintln!("{message}");
        append_log("studio.log", "ERROR", &format!("launch failed: {message}"));
        if let Ok(dir) = config_dir() {
            let _ = fs::create_dir_all(&dir);
            let _ = fs::write(dir.join("studio-error.log"), &message);
        }
        show_fatal_error(&format!(
            "DeskBloom Studio could not start.\n\n{message}\n\nCheck %APPDATA%\\DeskBloom\\logs\\studio.log for details."
        ));
    }
}

fn install_panic_hook() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let message = format!("panic: {info}");
        append_log("studio.log", "PANIC", &message);
        if let Ok(dir) = config_dir() {
            let _ = fs::create_dir_all(&dir);
            let _ = fs::write(dir.join("studio-error.log"), &message);
        }
        default_hook(info);
    }));
}

fn show_fatal_error(message: &str) {
    let title: Vec<u16> = "DeskBloom Studio\0".encode_utf16().collect();
    let mut body: Vec<u16> = message.encode_utf16().collect();
    body.push(0);
    // SAFETY: Both pointers reference null-terminated UTF-16 buffers valid for the call.
    unsafe {
        let _ = MessageBoxW(
            None,
            windows::core::PCWSTR(body.as_ptr()),
            windows::core::PCWSTR(title.as_ptr()),
            MB_OK | MB_ICONERROR,
        );
    }
}

fn dwm_composition_enabled() -> bool {
    // SAFETY: Standard Win32 DWM query with no caller pointers.
    unsafe { DwmIsCompositionEnabled() }
        .map(|enabled| enabled.as_bool())
        .unwrap_or(false)
}

fn poll_ready_future<F: std::future::Future>(future: F) -> F::Output {
    use std::pin::pin;
    use std::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};

    fn noop(_: *const ()) {}
    fn clone(data: *const ()) -> RawWaker {
        RawWaker::new(data, &VTABLE)
    }
    static VTABLE: RawWakerVTable = RawWakerVTable::new(clone, noop, noop, noop);

    // SAFETY: The raw waker uses static no-op vtable functions and null data.
    let waker = unsafe { Waker::from_raw(RawWaker::new(std::ptr::null(), &VTABLE)) };
    let mut cx = Context::from_waker(&waker);
    let mut future = pin!(future);
    loop {
        match future.as_mut().poll(&mut cx) {
            Poll::Ready(value) => return value,
            Poll::Pending => std::thread::yield_now(),
        }
    }
}

fn probe_wgpu_backends() -> wgpu::Backends {
    // Direct3D 12 is preferred anyway, and loading a second driver costs memory.
    let mut desc =
        eframe::egui_wgpu::WgpuSetupCreateNew::without_display_handle().instance_descriptor;
    desc.backends = wgpu::Backends::DX12;
    let direct3d =
        poll_ready_future(wgpu::Instance::new(desc).enumerate_adapters(wgpu::Backends::DX12));
    if direct3d
        .iter()
        .any(|adapter| adapter.get_info().device_type != wgpu::DeviceType::Cpu)
    {
        return wgpu::Backends::DX12;
    }
    let mut desc =
        eframe::egui_wgpu::WgpuSetupCreateNew::without_display_handle().instance_descriptor;
    desc.backends = wgpu::Backends::DX12 | wgpu::Backends::VULKAN;
    let instance = wgpu::Instance::new(desc);
    let adapters = poll_ready_future(
        instance.enumerate_adapters(wgpu::Backends::DX12 | wgpu::Backends::VULKAN),
    );
    if !adapters.is_empty() {
        let has_dx12 = adapters
            .iter()
            .any(|adapter| adapter.get_info().backend == wgpu::Backend::Dx12);
        let has_vulkan = adapters
            .iter()
            .any(|adapter| adapter.get_info().backend == wgpu::Backend::Vulkan);
        if has_dx12 && has_vulkan {
            wgpu::Backends::DX12 | wgpu::Backends::VULKAN
        } else if has_dx12 {
            wgpu::Backends::DX12
        } else {
            wgpu::Backends::VULKAN
        }
    } else {
        append_log(
            "studio.log",
            "WARN",
            "No DX12 or Vulkan adapters found; falling back to all wgpu backends",
        );
        wgpu::Backends::DX12 | wgpu::Backends::VULKAN | wgpu::Backends::GL
    }
}

fn select_best_adapter(
    adapters: &[wgpu::Adapter],
    surface: Option<&wgpu::Surface<'_>>,
) -> Result<wgpu::Adapter, String> {
    let compatible: Vec<&wgpu::Adapter> = adapters
        .iter()
        .filter(|adapter| surface.is_none_or(|surf| adapter.is_surface_supported(surf)))
        .collect();
    let pool = if compatible.is_empty() {
        adapters.iter().collect::<Vec<_>>()
    } else {
        compatible
    };
    let score = |adapter: &&wgpu::Adapter| -> u8 {
        let info = adapter.get_info();
        let hardware_bonus = match info.device_type {
            wgpu::DeviceType::IntegratedGpu => 30,
            wgpu::DeviceType::DiscreteGpu => 25,
            wgpu::DeviceType::VirtualGpu => 15,
            wgpu::DeviceType::Other => 10,
            wgpu::DeviceType::Cpu => 0,
        };
        let backend_bonus = match info.backend {
            wgpu::Backend::Dx12 => 4,
            wgpu::Backend::Vulkan => 2,
            _ => 0,
        };
        hardware_bonus + backend_bonus
    };
    pool.into_iter()
        .max_by_key(score)
        .cloned()
        .ok_or_else(|| "No compatible graphics adapter found for DeskBloom Studio".to_string())
}

fn launch() -> eframe::Result {
    let force_opaque = std::env::args().any(|arg| arg == "--opaque");
    // The daemon and Studio use separate singleton mutexes.
    let lock =
        HSTRING::from(lock_name("Studio").unwrap_or_else(|_| "Local\\DeskBloomStudio".into()));
    let mutex = match unsafe { CreateMutexW(None, true, &lock) } {
        Ok(handle) => handle,
        Err(error) => {
            eprintln!("Could not enforce one Studio window: {error}");
            return Ok(());
        }
    };
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        focus_existing_studio();
        let _ = unsafe { CloseHandle(mutex) };
        return Ok(());
    }

    let dwm_enabled = dwm_composition_enabled();
    let want_transparent = !force_opaque && dwm_enabled;
    let backends = probe_wgpu_backends();
    append_log(
        "studio.log",
        "INFO",
        &format!(
            "Launching Studio (version={}, transparent={}, dwm_enabled={}, backends={:?})",
            updater::CURRENT_VERSION,
            want_transparent,
            dwm_enabled,
            backends
        ),
    );

    let result = run_studio(want_transparent, backends);
    // SAFETY: Release the singleton mutex before either exiting or spawning an opaque fallback child
    // (winit forbids creating a second EventLoop in the same process).
    unsafe {
        let _ = ReleaseMutex(mutex);
        let _ = CloseHandle(mutex);
    }

    if let Err(ref error) = result
        && want_transparent
    {
        append_log(
            "studio.log",
            "WARN",
            &format!("Transparent Studio launch failed, spawning --opaque fallback: {error}"),
        );
        if let Ok(exe) = std::env::current_exe()
            && std::process::Command::new(exe)
                .arg("--opaque")
                .spawn()
                .is_ok()
        {
            return Ok(());
        }
    }
    result
}

fn build_native_options(transparent: bool, backends: wgpu::Backends) -> eframe::NativeOptions {
    let mut options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1120.0, 680.0])
            .with_resizable(false)
            .with_maximize_button(false)
            .with_decorations(false)
            .with_transparent(transparent)
            .with_drag_and_drop(true),
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };
    if let eframe::egui_wgpu::WgpuSetup::CreateNew(ref mut create_new) =
        options.wgpu_options.wgpu_setup
    {
        create_new.instance_descriptor.backends = backends;
        create_new.power_preference = wgpu::PowerPreference::LowPower;
        create_new.native_adapter_selector = Some(Arc::new(|adapters, surface| {
            select_best_adapter(adapters, surface)
        }));
        let base_descriptor = create_new.device_descriptor.clone();
        create_new.device_descriptor = Arc::new(move |adapter| {
            let mut desc = base_descriptor(adapter);
            // The default sets aside room for a million bindings, about 32 MB.
            desc.required_limits.max_non_sampler_bindings = 4096;
            // The default reserves blocks of up to 256 MB, far more than this window uses.
            desc.memory_hints = wgpu::MemoryHints::Manual {
                suballocated_device_memory_block_size: 4 * 1024 * 1024..16 * 1024 * 1024,
            };
            if adapter
                .features()
                .contains(wgpu::Features::PASSTHROUGH_SHADERS)
            {
                desc.required_features |= wgpu::Features::PASSTHROUGH_SHADERS;
                // SAFETY: Passthrough shaders only run validated local HLSL via D3DCompile.
                desc.experimental_features = unsafe { wgpu::ExperimentalFeatures::enabled() };
            }
            desc
        });
    }
    if let Ok(icon) =
        eframe::icon_data::from_png_bytes(include_bytes!("../../../assets/brand/icons/256.png"))
    {
        options.viewport = options.viewport.with_icon(icon);
    }
    options
}

fn run_studio(transparent: bool, backends: wgpu::Backends) -> eframe::Result {
    let options = build_native_options(transparent, backends);
    eframe::run_native(
        "DeskBloom",
        options,
        Box::new(move |cc| {
            style::style(&cc.egui_ctx);
            egui_extras::install_image_loaders(&cc.egui_ctx);
            if transparent {
                let _ = window_vibrancy::apply_acrylic(cc, Some((18, 15, 28, 215)));
            }
            let mut window = 0;
            if let Ok(handle) = cc.window_handle()
                && let RawWindowHandle::Win32(win32) = handle.as_raw()
            {
                window = win32.hwnd.get();
                // SAFETY: eframe owns this HWND; DWM copies the preference.
                let _ = unsafe {
                    DwmSetWindowAttribute(
                        HWND(win32.hwnd.get() as *mut _),
                        DWMWA_WINDOW_CORNER_PREFERENCE,
                        (&DWMWCP_ROUND
                            as *const windows::Win32::Graphics::Dwm::DWM_WINDOW_CORNER_PREFERENCE)
                            .cast(),
                        4,
                    )
                };
            }
            Ok(Box::new(Studio::new(
                &cc.egui_ctx,
                cc.wgpu_render_state.clone(),
                transparent,
                window,
            )))
        }),
    )
}

fn is_existing_studio_process(hwnd: HWND) -> bool {
    let mut pid = 0u32;
    // SAFETY: `pid` and `buf` are valid stack-allocated outputs for process inspection.
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 || pid == GetCurrentProcessId() {
            return false;
        }
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let mut buf = [0u16; 512];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(process);
        if !ok || len == 0 {
            return false;
        }
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        path.rsplit(['\\', '/'])
            .next()
            .is_some_and(|name| name.eq_ignore_ascii_case("deskbloom-studio.exe"))
    }
}

fn find_existing_studio_window() -> Option<HWND> {
    let mut found = HWND::default();
    unsafe extern "system" fn enum_window(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let mut buf = [0u16; 64];
        // SAFETY: `buf` is a writable stack buffer of length 64.
        let len = unsafe { GetWindowTextW(hwnd, &mut buf) };
        if len <= 0 {
            return BOOL(1);
        }
        let title = String::from_utf16_lossy(&buf[..len as usize]);
        if title == "DeskBloom" && is_existing_studio_process(hwnd) {
            // SAFETY: `lparam` points to `found` for the duration of `EnumWindows`.
            unsafe {
                *(lparam.0 as *mut HWND) = hwnd;
            }
            return BOOL(0);
        }
        BOOL(1)
    }
    // SAFETY: `found` lives on the stack across the synchronous `EnumWindows` call.
    unsafe {
        let _ = EnumWindows(Some(enum_window), LPARAM(&mut found as *mut HWND as isize));
    }
    (!found.0.is_null()).then_some(found)
}

fn focus_existing_studio() {
    for _ in 0..20 {
        if let Some(window) = find_existing_studio_window() {
            // SAFETY: `window` was verified to belong to another `deskbloom-studio.exe` process.
            unsafe {
                let _ = ShowWindow(window, SW_RESTORE);
                let _ = SetForegroundWindow(window);
            }
            return;
        }
        thread::sleep(Duration::from_millis(50));
    }
}

fn open_social(url: &str) -> anyhow::Result<()> {
    let url: Vec<u16> = format!("{url}\0").encode_utf16().collect();
    // SAFETY: The operation and URL are null-terminated buffers kept live for the call.
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(url.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    if result.0 as usize <= 32 {
        anyhow::bail!("Windows could not open the social link.");
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Library,
    Shaders,
    Audio,
    Displays,
    Settings,
}

impl Page {
    const ITEMS: [(Self, &'static str, &'static str); 4] = [
        (Self::Library, "Library", "library"),
        (Self::Shaders, "HLSL Shaders", "shaders"),
        (Self::Audio, "Audio Reactive", "audio"),
        (Self::Displays, "Displays", "displays"),
    ];

    fn title(self) -> &'static str {
        if self == Self::Settings {
            return "Settings";
        }
        Self::ITEMS
            .iter()
            .find(|item| item.0 == self)
            .map_or("", |item| item.1)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Filter {
    All,
    Videos,
    Shaders,
    Interactive,
    Favorites,
}

enum Dialog {
    Rename { id: String, title: String },
    Remove { id: String, title: String },
}

/// The startup screen, with the time each step began.
enum Splash {
    Waiting,
    Shown(Instant),
    Fading(Instant),
    Done,
}

enum UpdateState {
    Idle,
    Checking,
    Downloading {
        version: String,
        downloaded: u64,
        total: u64,
    },
    Installing {
        version: String,
    },
    UpToDate,
    PortableAvailable {
        version: String,
    },
    Failed(String),
}

enum UpdateEvent {
    Checking,
    Downloading {
        version: String,
        downloaded: u64,
        total: u64,
    },
    ReadyToInstall {
        version: String,
        installer_path: PathBuf,
    },
    UpToDate {
        manual: bool,
    },
    PortableAvailable {
        version: String,
    },
    Failed {
        manual: bool,
        message: String,
    },
}

struct Studio {
    page: Page,
    filter: Filter,
    search: String,
    selected: String,
    target: String,
    snapshot: Snapshot,
    connected: bool,
    connection_error: Option<String>,
    importing: bool,
    notice: Option<(String, bool, Instant)>,
    dialog: Option<Dialog>,
    previews: HashMap<String, Arc<[u8]>>,
    live: Option<live_preview::Preview>,
    requests: mpsc::Sender<Command>,
    replies: mpsc::Receiver<(bool, anyhow::Result<Reply>)>,
    update_cmds: mpsc::Sender<(bool, bool)>,
    update_events: mpsc::Receiver<UpdateEvent>,
    update_state: UpdateState,
    auto_check_sent: bool,
    started_at: Instant,
    pending_install: Option<(String, PathBuf, Instant)>,
    volume: u8,
    gain: f32,
    speed: f32,
    color: [u8; 3],
    /// Reactive settings being edited, and the wallpaper they belong to.
    effects: (String, Effects),
    /// Ask the daemon for live audio levels more often.
    fast_status: Arc<AtomicBool>,
    transparent: bool,
    winter: winter::Winter,
    splash: Splash,
}

impl Studio {
    fn new(
        ctx: &Context,
        render: Option<eframe::egui_wgpu::RenderState>,
        transparent: bool,
        window: isize,
    ) -> Self {
        updater::cleanup_old_updates();
        let config = Config::default();
        let (requests, input) = mpsc::channel();
        let (output, replies) = mpsc::channel();
        let conn_ctx = ctx.clone();
        let fast_status = Arc::new(AtomicBool::new(false));
        let conn_fast = fast_status.clone();
        thread::spawn(move || connection(input, output, conn_ctx, &conn_fast));
        let (update_cmds, update_rx) = mpsc::channel();
        let (update_tx, update_events) = mpsc::channel();
        let update_ctx = ctx.clone();
        thread::spawn(move || update_worker(update_rx, update_tx, update_ctx));
        Self {
            page: Page::Library,
            filter: Filter::All,
            search: String::new(),
            selected: config.current.clone(),
            target: String::new(),
            volume: config.volume,
            gain: config.audio_gain,
            speed: config.shader_speed,
            color: config.shader_color,
            effects: Default::default(),
            fast_status,
            snapshot: Snapshot {
                config,
                ..Default::default()
            },
            connected: false,
            connection_error: None,
            importing: false,
            notice: None,
            dialog: None,
            previews: HashMap::new(),
            live: render.map(live_preview::Preview::new),
            requests,
            replies,
            update_cmds,
            update_events,
            update_state: UpdateState::Idle,
            auto_check_sent: false,
            started_at: Instant::now(),
            pending_install: None,
            transparent,
            winter: winter::Winter::new(window),
            splash: Splash::Waiting,
        }
    }

    fn trigger_update_check(&mut self, manual: bool, auto_update: bool) {
        if matches!(
            self.update_state,
            UpdateState::Checking
                | UpdateState::Downloading { .. }
                | UpdateState::Installing { .. }
        ) {
            return;
        }
        if self.update_cmds.send((manual, auto_update)).is_err() && manual {
            self.update_state = UpdateState::Failed("Update worker stopped".into());
        }
    }

    /// How much of the window the startup screen covers, from 1 to 0. It waits
    /// for the settings, but never keeps Studio back for long.
    fn splash_cover(&mut self, ctx: &Context) -> f32 {
        const FADE: f32 = 0.25;
        match self.splash {
            Splash::Done => 0.0,
            Splash::Waiting => {
                self.splash = Splash::Shown(Instant::now());
                ctx.request_repaint();
                1.0
            }
            Splash::Shown(since) => {
                let shown = since.elapsed().as_secs_f32();
                if shown >= 2.5 || (shown >= 0.9 && self.connected) {
                    self.splash = Splash::Fading(Instant::now());
                    ctx.request_repaint();
                } else {
                    ctx.request_repaint_after(Duration::from_millis(50));
                }
                1.0
            }
            Splash::Fading(since) => {
                let left = 1.0 - since.elapsed().as_secs_f32() / FADE;
                if left <= 0.0 || self.winter.reduced_motion {
                    self.splash = Splash::Done;
                    return 0.0;
                }
                ctx.request_repaint();
                left
            }
        }
    }

    fn draw_update_overlay(&self, ctx: &Context) {
        let UpdateState::Installing { version } = &self.update_state else {
            return;
        };
        egui::Window::new("Installing Update")
            .collapsible(false)
            .resizable(false)
            .title_bar(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_width(340.0);
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.add_space(10.0);
                    ui.heading(format!("Installing DeskBloom v{version}..."));
                });
                ui.add_space(6.0);
                ui.label(
                    "Applying verified update in the background. Studio will reopen automatically.",
                );
            });
    }

    fn command(&mut self, command: Command) {
        if !self.connected {
            self.notice = Some((
                "Waiting for the wallpaper daemon".into(),
                true,
                Instant::now(),
            ));
            return;
        }
        if matches!(command, Command::Import(_)) {
            self.importing = true;
        }
        if self.requests.send(command).is_err() {
            self.importing = false;
            self.notice = Some(("The daemon connection closed".into(), true, Instant::now()));
        }
    }

    fn pick(&mut self, shaders: bool) {
        if self.importing {
            return;
        }
        let picker = rfd::FileDialog::new().set_title("Add wallpaper");
        let picker = if shaders {
            picker.add_filter("Shaders", &["wgsl", "hlsl"])
        } else {
            picker.add_filter("Wallpapers", &["mp4", "webm", "mkv", "wgsl", "hlsl"])
        };
        if let Some(paths) = picker.pick_files() {
            self.command(Command::Import(paths));
        }
    }

    fn select_or_apply(&mut self, id: String, apply: bool) {
        self.selected = id.clone();
        if apply {
            self.command(Command::Apply {
                id,
                display: self.target.clone(),
            });
        }
    }

    fn receive(&mut self, ctx: &Context, ui_active: bool) {
        while let Ok((import, reply)) = self.replies.try_recv() {
            if import {
                self.importing = false;
            }
            match reply {
                Ok(reply) => {
                    let config = &reply.snapshot.config;
                    if config.library.len() < self.snapshot.config.library.len() {
                        self.previews.retain(|id, _| {
                            if config.wallpaper(id).is_some() {
                                return true;
                            }
                            ctx.forget_image(&format!("bytes://deskbloom-preview-{id}.png"));
                            false
                        });
                        if config.library.is_empty()
                            && let Some(live) = &mut self.live
                        {
                            live.clear();
                        }
                    }
                    if config.wallpaper(&self.selected).is_none() {
                        self.selected = if config.wallpaper(&config.current).is_some() {
                            config.current.clone()
                        } else {
                            config
                                .library
                                .first()
                                .map_or_else(String::new, |item| item.id.clone())
                        };
                    }
                    if !self.target.is_empty()
                        && !reply
                            .snapshot
                            .displays
                            .iter()
                            .any(|display| display.id == self.target)
                    {
                        self.target.clear();
                    }
                    if !self.connected || !ui_active {
                        self.volume = config.volume;
                        self.gain = config.audio_gain;
                        self.speed = config.shader_speed;
                        self.color = config.shader_color;
                        // Loaded again from the new snapshot when next shown.
                        self.effects.0.clear();
                    }
                    self.connected = true;
                    self.connection_error = None;
                    let auto_update = reply.snapshot.config.auto_update;
                    self.snapshot = reply.snapshot;
                    if !self.auto_check_sent {
                        self.auto_check_sent = true;
                        if auto_update && !is_packaged() {
                            self.trigger_update_check(false, true);
                        }
                    }
                    if let Some(error) = reply.error {
                        self.notice = Some((error, true, Instant::now()));
                    } else if let Some(message) = reply.message {
                        self.notice = Some((message, false, Instant::now()));
                    } else if let Some(notice) = self.snapshot.config.notice.clone() {
                        self.notice = Some((notice, false, Instant::now()));
                        self.command(Command::DismissNotice);
                    }
                }
                Err(error) => {
                    let message = format!("Daemon connection lost. {error}");
                    if self.connected || import {
                        self.notice = Some((message.clone(), true, Instant::now()));
                    }
                    self.connection_error = Some(message);
                    self.connected = false;
                }
            }
        }
    }

    fn preview(&mut self, ui: &Ui, r: Rect, item: &Wallpaper, radius: egui::CornerRadius) {
        ui.painter()
            .rect_filled(r, radius, Color32::from_rgb(28, 22, 47));
        // A thumbnail still being generated must not be cached as missing.
        if item.thumbnail.is_none() {
            self.previews.remove(&item.id);
        }
        let bytes = self.previews.entry(item.id.clone()).or_insert_with(|| {
            item.thumbnail
                .as_deref()
                .and_then(validate_thumbnail_path)
                .filter(|path| fs::metadata(path).is_ok_and(|meta| meta.len() <= 10 * 1024 * 1024))
                .and_then(|path| fs::read(path).ok())
                .map(Arc::<[u8]>::from)
                .unwrap_or_default()
        });
        if !bytes.is_empty() {
            let ratio = r.width() / r.height();
            let source_ratio = if item.kind.shader() {
                16.0 / 9.0
            } else {
                item.width as f32 / item.height.max(1) as f32
            };
            let factor = ratio / source_ratio;
            let uv = Rect::from_center_size(
                pos2(0.5, 0.5),
                vec2(factor.min(1.0), factor.recip().min(1.0)),
            );
            Image::from_bytes(
                format!("bytes://deskbloom-preview-{}.png", item.id),
                bytes.clone(),
            )
            .uv(uv)
            .corner_radius(radius)
            .paint_at(ui, r);
        } else {
            icon(
                ui,
                Rect::from_center_size(r.center(), Vec2::splat(30.0)),
                if item.kind.shader() {
                    "shaders"
                } else {
                    "play"
                },
            );
        }
    }

    fn header(&self, ui: &mut Ui, r: Rect) {
        let size = 32.0;
        let mark = rect(r.left() + 16.0, r.center().y - size * 0.5, size, size);
        art::paint(ui, art::Art::Icon, mark, 7);
        ui.put(
            rect(r.left() + 54.0, r.center().y - 13.0, 157.0, 26.0),
            egui::Label::new(
                egui::RichText::new("DeskBloom")
                    .size(20.0)
                    .strong()
                    .color(TEXT),
            )
            .selectable(false),
        );

        let p = ui.painter();
        let t = &self.snapshot.telemetry;
        let pill = Rect::from_center_size(r.center(), vec2(397.0, 30.0));
        style::panel(p, pill, 8);
        winter::cap(ui, pill, 8.0, 4.5, 5);
        let online = if self.connected {
            Color32::from_rgb(67, 228, 146)
        } else {
            MUTED
        };
        p.circle_filled(pos2(pill.left() + 15.0, pill.center().y), 3.5, online);
        let fmt = |value: Option<f64>, unit: &str, precision| {
            value.map_or("—".into(), |v| format!("{v:.precision$}{unit}"))
        };
        let values = [
            format!("CPU {}", fmt(t.cpu, "%", 1)),
            format!("GPU {}", fmt(t.gpu, "%", 1)),
            format!("VRAM {}", fmt(t.vram_mb, " MB", 0)),
            format!("RAM {}", fmt(t.ram_mb, " MB", 0)),
        ];
        for (i, label) in values.iter().enumerate() {
            let x = pill.left() + 26.0 + i as f32 * 92.0;
            if i != 0 {
                p.line_segment(
                    [
                        pos2(x - 9.0, pill.top() + 8.0),
                        pos2(x - 9.0, pill.bottom() - 8.0),
                    ],
                    egui::Stroke::new(1.0, style::EDGE),
                );
            }
            text(
                p,
                pos2(x, pill.center().y),
                Align2::LEFT_CENTER,
                label,
                12.5,
                TEXT,
            );
        }
        let button_width = 42.0;
        style::drag_region(
            ui,
            rect(
                r.left(),
                r.top(),
                r.width() - button_width * 2.0 - 4.0,
                r.height(),
            ),
        );
        let chrome = [
            ("win_minimize", "Minimize", ViewportCommand::Minimized(true)),
            ("win_close", "Close Studio", ViewportCommand::Close),
        ];
        for (i, (symbol, tip, command)) in chrome.into_iter().enumerate() {
            let r = rect(
                r.right() - (2 - i) as f32 * button_width,
                r.top() + 2.0,
                button_width,
                r.height() - 4.0,
            );
            if button(ui, r, "", Some(symbol), Tone::Bare)
                .on_hover_text(tip)
                .clicked()
            {
                ui.ctx().send_viewport_cmd(command);
            }
        }
    }
}

impl eframe::App for Studio {
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        if self.transparent {
            [0.0; 4]
        } else {
            [8.0 / 255.0, 5.0 / 255.0, 18.0 / 255.0, 1.0]
        }
    }

    fn logic(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        if ctx.input(|i| i.pointer.hover_pos().is_none() || i.viewport().minimized == Some(true))
            && let Some(live) = &mut self.live
        {
            live.clear();
        }
        self.receive(ctx, ctx.input(|i| i.pointer.any_down()));
        let watching = self.page == Page::Audio && ctx.input(|i| i.focused);
        self.fast_status.store(watching, Ordering::Relaxed);
        if !self.auto_check_sent && self.started_at.elapsed() >= Duration::from_secs(3) {
            self.auto_check_sent = true;
            let auto_update = self.snapshot.config.auto_update;
            if auto_update && !is_packaged() {
                self.trigger_update_check(false, true);
            }
        }
        while let Ok(event) = self.update_events.try_recv() {
            match event {
                UpdateEvent::Checking => {
                    self.update_state = UpdateState::Checking;
                }
                UpdateEvent::Downloading {
                    version,
                    downloaded,
                    total,
                } => {
                    self.update_state = UpdateState::Downloading {
                        version,
                        downloaded,
                        total,
                    };
                }
                UpdateEvent::ReadyToInstall {
                    version,
                    installer_path,
                } => {
                    self.update_state = UpdateState::Installing {
                        version: version.clone(),
                    };
                    self.pending_install = Some((version, installer_path, Instant::now()));
                    ctx.request_repaint_after(Duration::from_millis(50));
                }
                UpdateEvent::UpToDate { manual } => {
                    self.update_state = UpdateState::UpToDate;
                    if manual {
                        self.notice =
                            Some(("DeskBloom is up to date.".into(), false, Instant::now()));
                    }
                }
                UpdateEvent::PortableAvailable { version } => {
                    self.update_state = UpdateState::PortableAvailable { version };
                }
                UpdateEvent::Failed { manual, message } => {
                    if manual {
                        self.update_state = UpdateState::Failed(message.clone());
                        self.notice = Some((
                            format!("Update check failed: {message}"),
                            true,
                            Instant::now(),
                        ));
                    } else {
                        // Keep automatic offline/network failures silent in the UI; they are logged.
                        self.update_state = UpdateState::Idle;
                    }
                }
            }
        }
        if let Some((version, installer_path, queued_at)) = self.pending_install.clone() {
            if queued_at.elapsed() >= Duration::from_millis(180) {
                self.pending_install = None;
                append_log(
                    "studio.log",
                    "INFO",
                    &format!("Handing off to silent installer for v{version}"),
                );
                match updater::launch_silent_installer(&installer_path) {
                    Ok(()) => {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    Err(error) => {
                        let message = format!("Could not start update installer: {error}");
                        append_log("studio.log", "ERROR", &message);
                        self.update_state = UpdateState::Failed(message.clone());
                        self.notice = Some((message, true, Instant::now()));
                    }
                }
            } else {
                ctx.request_repaint_after(Duration::from_millis(50));
            }
        }
        let drops = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|file| file.path().to_owned())
                .collect::<Vec<_>>()
        });
        if !drops.is_empty() && !self.importing {
            self.command(Command::Import(drops));
        }
    }

    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        let root = ui.max_rect();
        // Until the settings have arrived there may be a choice to turn it off.
        let snow = self.connected && self.snapshot.config.winter_effects;
        self.winter.begin(ui.ctx(), snow);
        let cover = self.splash_cover(ui.ctx());
        if cover >= 1.0 {
            splash(ui, root, 1.0);
            return;
        }
        let inspector_width = (root.width() * 0.278).clamp(278.0, 325.0);
        let header = rect(root.left(), root.top(), root.width(), 50.0);
        let nav = rect(root.left(), header.bottom(), root.width(), 54.0);
        let workspace = rect(
            root.left(),
            nav.bottom(),
            root.width(),
            root.bottom() - nav.bottom(),
        );
        let inspector = rect(
            root.right() - inspector_width,
            workspace.top(),
            inspector_width,
            workspace.height(),
        );
        let content = Rect::from_min_max(
            pos2(root.left(), workspace.top()),
            pos2(inspector.left(), root.bottom()),
        );
        style::background(ui.painter(), root, nav, inspector, header);
        self.winter.far_snow(ui.painter(), root);
        self.header(&mut child(ui, header, "header"), header);
        let mut nav_ui = child(ui, nav, "nav");
        let mut x = nav.left() + 14.0;
        for (page, title, symbol) in Page::ITEMS {
            let width = match page {
                Page::Library => 112.0,
                Page::Shaders => 143.0,
                Page::Audio => 157.0,
                Page::Displays => 125.0,
                Page::Settings => 120.0,
            };
            let r = rect(x, nav.center().y - 19.0, width, 38.0);
            if style::navigation(&mut nav_ui, r, title, symbol, self.page == page).clicked() {
                self.page = page;
            }
            x += width + 7.0;
        }
        let settings = rect(x, nav.center().y - 19.0, 120.0, 38.0);
        if style::navigation(
            &mut nav_ui,
            settings,
            "Settings",
            "settings",
            self.page == Page::Settings,
        )
        .clicked()
        {
            self.page = Page::Settings;
        }
        let social_y = nav.center().y - 18.0;
        let social_right = nav.right() - 18.0;
        let coffee = rect(social_right - 308.0, social_y - 1.0, 148.0, 36.0);
        let coffee_response = nav_ui
            .interact(
                coffee,
                nav_ui.scope_id().with("buy-me-a-coffee"),
                egui::Sense::click(),
            )
            .on_hover_text("Support Parth on Buy Me a Coffee");
        let coffee_painter = nav_ui.painter();
        if coffee_response.hovered() {
            coffee_painter.rect_filled(
                coffee.expand(5.0),
                12.0,
                Color32::from_rgba_unmultiplied(182, 75, 255, 24),
            );
        }
        coffee_painter.rect_filled(coffee, 8.0, Color32::from_rgb(20, 13, 36));
        coffee_painter.rect_stroke(
            coffee,
            8.0,
            Stroke::new(
                1.0,
                if coffee_response.hovered() {
                    style::ACCENT
                } else {
                    Color32::from_white_alpha(110)
                },
            ),
            StrokeKind::Inside,
        );
        coffee_painter.text(
            coffee.center(),
            Align2::CENTER_CENTER,
            "☕  Buy me a coffee",
            egui::FontId::proportional(12.5),
            Color32::WHITE,
        );
        if coffee_response.clicked()
            && let Err(error) = open_social("https://www.buymeacoffee.com/parthkalumali")
        {
            self.external_error(error.to_string());
        }
        for (index, (label, url, icon)) in [
            (
                "GitHub",
                "https://github.com/parthkalumali-1",
                include_bytes!("../../../assets/icons/github.svg").as_slice(),
            ),
            (
                "Instagram",
                "https://instagram.com/pxrth.bat",
                include_bytes!("../../../assets/icons/instagram.svg").as_slice(),
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let social = rect(
                social_right - 148.0 + index as f32 * 44.0,
                social_y,
                36.0,
                36.0,
            );
            let response = nav_ui
                .interact(social, nav_ui.scope_id().with(label), egui::Sense::click())
                .on_hover_text(match label {
                    "GitHub" => "GitHub · parthkalumali-1",
                    _ => "Instagram · @pxrth.bat",
                });
            let painter = nav_ui.painter();
            if response.hovered() {
                painter.rect_filled(
                    social.expand(5.0),
                    13.0,
                    Color32::from_rgba_unmultiplied(182, 75, 255, 24),
                );
            }
            painter.rect_filled(
                social,
                9.0,
                if response.hovered() {
                    Color32::from_rgb(62, 40, 104)
                } else {
                    Color32::from_rgb(38, 27, 62)
                },
            );
            if response.hovered() {
                painter.rect_stroke(
                    social,
                    9.0,
                    Stroke::new(1.0, style::ACCENT),
                    StrokeKind::Inside,
                );
            }
            nav_ui.put(
                rect(
                    social.center().x - 11.0,
                    social.center().y - 11.0,
                    22.0,
                    22.0,
                ),
                Image::from_bytes(format!("bytes://{label}.svg"), icon)
                    .fit_to_exact_size(vec2(22.0, 22.0)),
            );
            if response.clicked()
                && let Err(error) = open_social(url)
            {
                self.external_error(error.to_string());
            }
        }
        nav_ui.put(
            rect(social_right - 396.0, social_y + 8.0, 78.0, 20.0),
            egui::Label::new(egui::RichText::new("Made by Parth").size(12.0).color(MUTED))
                .selectable(false),
        );
        let center = content.shrink2(vec2(18.0, 16.0));
        self.content(&mut child(ui, center, self.page.title()), center);
        if let Some(live) = &mut self.live {
            live.finish_frame();
        }
        let right = inspector.shrink2(vec2(14.0, 15.0));
        self.inspector(&mut child(ui, right, "inspector"), right);
        self.winter.snowbank(ui.painter(), root);
        self.winter.near_snow(ui.painter(), root);
        self.draw_dialog(ui.ctx());
        self.draw_update_overlay(ui.ctx());
        self.notifications(ui, content);
        self.winter.schedule(ui.ctx());
        if cover > 0.0 {
            splash(ui, root, cover);
        }
    }
}

/// The startup screen: the original logo, uncropped, on its own near-black.
fn splash(ui: &mut Ui, root: Rect, opacity: f32) {
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(root));
    ui.set_opacity(opacity);
    ui.painter()
        .rect_filled(root, 0.0, Color32::from_rgb(3, 2, 9));
    let side = (root.size().min_elem() * 0.62).round();
    art::paint(
        &ui,
        art::Art::Logo,
        Rect::from_center_size(root.center(), Vec2::splat(side))
            .round_to_pixels(ui.pixels_per_point()),
        24,
    );
}

fn connection(
    commands: mpsc::Receiver<Command>,
    replies: mpsc::Sender<(bool, anyhow::Result<Reply>)>,
    ctx: Context,
    fast_status: &AtomicBool,
) {
    let mut first = true;
    let mut replaced = false;
    let mut poll_at = Instant::now();
    let mut restart_at = Instant::now();
    loop {
        let command = match commands.recv_timeout(poll_at.saturating_duration_since(Instant::now()))
        {
            Ok(command) => command,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let interval = if fast_status.load(Ordering::Relaxed) {
                    120
                } else {
                    2000
                };
                poll_at = Instant::now() + Duration::from_millis(interval);
                Command::Status
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };
        let importing = matches!(command, Command::Import(_));
        let mut reply = send(&command);
        // An engine still running from before an update ignores newer commands,
        // so Studio brings its own. Tried once, so two copies cannot take turns.
        if !replaced
            && let Ok(found) = &reply
            && found.snapshot.engine_is_older()
        {
            replaced = true;
            append_log(
                "studio.log",
                "INFO",
                &format!("Replacing an older engine ({:?})", found.snapshot.engine),
            );
            if stop_engine() {
                restart_at = Instant::now();
                reply = start_and_send(&command);
            }
        }
        // Restart the daemon whenever it is unreachable, not just once, so a
        // crashed wallpaper engine comes back on its own. Cooldown prevents
        // process-spawn spam while it is starting up.
        if reply.is_err() && (first || restart_at.elapsed() >= Duration::from_secs(5)) {
            restart_at = Instant::now();
            reply = start_and_send(&command);
        }
        first = false;
        if replies.send((importing, reply)).is_err() {
            break;
        }
        ctx.request_repaint();
    }
}

/// Start the engine beside Studio and send the command once it answers.
fn start_and_send(command: &Command) -> anyhow::Result<Reply> {
    let mut child = start_daemon()?;
    let until = Instant::now() + Duration::from_secs(8);
    loop {
        match send(&Command::Status) {
            Ok(status) => {
                if matches!(command, Command::Status) {
                    return Ok(status);
                }
                return send(command);
            }
            Err(_) => {
                if let Ok(Some(exit)) = child.try_wait() {
                    let detail = last_daemon_log()
                        .map(|line| format!(": {line}"))
                        .unwrap_or_default();
                    anyhow::bail!("Wallpaper daemon exited ({exit}){detail}");
                }
                if Instant::now() >= until {
                    anyhow::bail!("Timed out waiting for the wallpaper daemon.");
                }
                thread::sleep(Duration::from_millis(150));
            }
        }
    }
}

/// Ask the running engine to close, and wait until its lock is free.
fn stop_engine() -> bool {
    let Ok(lock) = lock_name("Daemon").map(HSTRING::from) else {
        return false;
    };
    let started = Instant::now();
    let mut asked: Option<Instant> = None;
    while started.elapsed() < Duration::from_secs(8) {
        // A busy engine can miss the request, so repeat it.
        if asked.is_none_or(|at| at.elapsed() >= Duration::from_secs(1)) {
            let _ = send(&Command::Exit);
            asked = Some(Instant::now());
        }
        // SAFETY: Only checks that the lock exists; the handle is closed at once.
        match unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, &lock) } {
            Ok(handle) => {
                let _ = unsafe { CloseHandle(handle) };
            }
            Err(_) => return true,
        }
        thread::sleep(Duration::from_millis(100));
    }
    false
}

fn start_daemon() -> anyhow::Result<Child> {
    let exe = std::env::current_exe()?.with_file_name("deskbloom-daemon.exe");
    let child = Process::new(exe)
        .creation_flags(0x08000000)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    Ok(child)
}

fn last_daemon_log() -> Option<String> {
    let path: PathBuf = config_dir().ok()?.join("deskbloom.log");
    let contents = fs::read_to_string(path).ok()?;
    contents
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .map(|line| line.trim().to_owned())
}

fn update_worker(
    commands: mpsc::Receiver<(bool, bool)>,
    events: mpsc::Sender<UpdateEvent>,
    ctx: Context,
) {
    while let Ok((mut manual, mut auto_update)) = commands.recv() {
        while let Ok((next_manual, next_auto)) = commands.try_recv() {
            manual |= next_manual;
            auto_update |= next_auto;
        }
        if !manual && !auto_update {
            continue;
        }
        let _ = events.send(UpdateEvent::Checking);
        ctx.request_repaint();

        match updater::check_latest() {
            Ok(None) => {
                let _ = events.send(UpdateEvent::UpToDate { manual });
            }
            Ok(Some(info)) => {
                append_log(
                    "studio.log",
                    "INFO",
                    &format!("Found GitHub release update v{}", info.version),
                );
                if !updater::is_installed_copy() {
                    let _ = events.send(UpdateEvent::PortableAvailable {
                        version: info.version,
                    });
                    ctx.request_repaint();
                    continue;
                }
                if !manual && updater::recently_failed(&info.version) {
                    append_log(
                        "studio.log",
                        "WARN",
                        &format!(
                            "Skipping auto-update to v{} due to recent failed attempt",
                            info.version
                        ),
                    );
                    let _ = events.send(UpdateEvent::UpToDate { manual: false });
                    ctx.request_repaint();
                    continue;
                }

                updater::record_attempt(&info.version);
                let _ = events.send(UpdateEvent::Downloading {
                    version: info.version.clone(),
                    downloaded: 0,
                    total: info.installer_size,
                });
                ctx.request_repaint();

                let mut last_report = Instant::now();
                let mut last_bytes = 0u64;
                let download_result = updater::download_and_verify(&info, |downloaded, total| {
                    if downloaded.saturating_sub(last_bytes) >= 128 * 1024
                        || last_report.elapsed() >= Duration::from_millis(120)
                        || (total > 0 && downloaded >= total)
                    {
                        last_bytes = downloaded;
                        last_report = Instant::now();
                        let _ = events.send(UpdateEvent::Downloading {
                            version: info.version.clone(),
                            downloaded,
                            total,
                        });
                        ctx.request_repaint();
                    }
                });

                match download_result {
                    Ok(installer_path) => {
                        append_log(
                            "studio.log",
                            "INFO",
                            &format!(
                                "Downloaded and verified installer for v{} at {}",
                                info.version,
                                installer_path.display()
                            ),
                        );
                        let _ = events.send(UpdateEvent::ReadyToInstall {
                            version: info.version,
                            installer_path,
                        });
                    }
                    Err(error) => {
                        append_log(
                            "studio.log",
                            "ERROR",
                            &format!("Update download/verification failed: {error:#}"),
                        );
                        let _ = events.send(UpdateEvent::Failed {
                            manual,
                            message: error.to_string(),
                        });
                    }
                }
            }
            Err(error) => {
                append_log(
                    "studio.log",
                    "WARN",
                    &format!("Update check failed: {error:#}"),
                );
                let _ = events.send(UpdateEvent::Failed {
                    manual,
                    message: error.to_string(),
                });
            }
        }
        ctx.request_repaint();
    }
}
