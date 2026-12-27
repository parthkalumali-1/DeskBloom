#![windows_subsystem = "windows"]

mod audio;
mod governor;
mod proxy;
mod shader;
mod shell;
mod spectrum;
mod telemetry;
mod video;

use std::{
    cell::OnceCell,
    collections::{HashMap, HashSet},
    fs::{self, OpenOptions},
    io::{Cursor, Write},
    path::{Path, PathBuf},
    process::{Command as Process, Stdio},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use deskbloom_shared::{
    ALL_DISPLAYS, Command, Config, Display, Fps, Kind, RESUME_MESSAGE, Reply, Scaling, Snapshot,
    Wallpaper, append_log, config_dir, displays, dpi_awareness, listen, playback_cache,
    reactive::{Effects, Quality},
    read_message, send, set_startup,
    shaders::MAX_SHADER_BYTES,
    startup_enabled, validate_local_file, validate_safe_id, validate_thumbnail_path, write_message,
};
use tray_icon::{
    Icon, TrayIcon, TrayIconBuilder,
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};
use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
use windows::Win32::System::Threading::{
    BELOW_NORMAL_PRIORITY_CLASS, CreateMutexW, GetCurrentProcess, GetCurrentThread,
    PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
    PROCESS_POWER_THROTTLING_STATE, ProcessPowerThrottling, ReleaseMutex, SetPriorityClass,
    SetProcessInformation, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN,
    THREAD_MODE_BACKGROUND_END,
};
use windows::Win32::{
    Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, WPARAM},
    UI::{
        Input::KeyboardAndMouse::{
            MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey, VK_RIGHT,
        },
        WindowsAndMessaging::*,
    },
};
use windows::core::HSTRING;

const HOTKEY: i32 = 1;

fn main() {
    // This GUI-subsystem process normally has no console. Attach on demand for
    // the two commands that return JSON, while keeping normal tray startup silent.
    if std::env::args_os()
        .skip(1)
        .any(|arg| arg == "--status" || arg == "--command-file")
    {
        // SAFETY: ATTACH_PARENT_PROCESS asks Windows to attach only to our launcher.
        let _ = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
    }
    std::panic::set_hook(Box::new(|info| {
        append_log("daemon.log", "PANIC", &info.to_string());
    }));
    dpi_awareness();
    if let Err(error) = run() {
        let _ = writeln!(std::io::stderr(), "{error:#}");
        log_error(&format!("{error:#}"));
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    match args.next().as_deref().and_then(|arg| arg.to_str()) {
        Some("--enable-startup") => {
            set_startup(Some(std::env::current_exe()?.as_path()))?;
            return Ok(());
        }
        Some("--disable-startup") => {
            set_startup(None)?;
            return Ok(());
        }
        Some("--status") => {
            let json = serde_json::to_string_pretty(&send(&Command::Status)?)?;
            let _ = writeln!(std::io::stdout(), "{json}");
            return Ok(());
        }
        Some("--command-file") => {
            let path = args.next().context("A JSON command file is required")?;
            let validated = validate_local_file(Path::new(&path), Some(2 * 1024 * 1024))?;
            let cmd = serde_json::from_slice(&fs::read(validated)?)?;
            let json = serde_json::to_string_pretty(&send(&cmd)?)?;
            let _ = writeln!(std::io::stdout(), "{json}");
            return Ok(());
        }
        Some("--exit") => {
            let _ = send(&Command::Exit);
            return Ok(());
        }
        Some(proxy::WORKER_ARGUMENT) => return proxy::build(&proxy::Job::from_args(args)?),
        Some(_) => bail!("Unknown DeskBloom command"),
        None => {}
    }
    // Enforce a single daemon instance cleanly so logon + Studio launches never race on the pipe.
    // SAFETY: Creates or opens a per-session named mutex for the daemon lifetime.
    let lock = HSTRING::from(deskbloom_shared::lock_name("Daemon")?);
    let mutex =
        unsafe { CreateMutexW(None, true, &lock) }.context("Create DeskBloom daemon singleton")?;
    struct MutexGuard(windows::Win32::Foundation::HANDLE);
    impl Drop for MutexGuard {
        fn drop(&mut self) {
            // SAFETY: Releases and closes the mutex acquired above.
            unsafe {
                let _ = ReleaseMutex(self.0);
                let _ = CloseHandle(self.0);
            }
        }
    }
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        let _ = unsafe { CloseHandle(mutex) };
        let wait_until = Instant::now() + Duration::from_secs(2);
        while Instant::now() < wait_until {
            if send(&Command::Status).is_ok() {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(100));
        }
        return Ok(());
    }
    let _mutex_guard = MutexGuard(mutex);
    let listener = match listen() {
        Ok(listener) => listener,
        Err(_) if send(&Command::Status).is_ok() => return Ok(()),
        Err(error) => return Err(error).context("Start DeskBloom named pipe"),
    };
    let _media = video::MediaRuntime::start()
        .map_err(|error| log_error(&format!("Video startup: {error:#}")))
        .ok();
    // Run the whole daemon below normal priority so wallpaper decode and
    // rendering always yield to whatever the user is actually doing.
    // SAFETY: Lowers this process's own scheduling priority.
    let _ = unsafe { SetPriorityClass(GetCurrentProcess(), BELOW_NORMAL_PRIORITY_CLASS) };
    // EcoQoS: tell Windows this is background work so it schedules the daemon
    // on efficiency cores and keeps thermal headroom for the foreground.
    let throttling = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
    };
    // SAFETY: Opts this process in to Windows' background QoS level.
    let _ = unsafe {
        SetProcessInformation(
            GetCurrentProcess(),
            ProcessPowerThrottling,
            &throttling as *const PROCESS_POWER_THROTTLING_STATE as *const core::ffi::c_void,
            std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        )
    };
    let config = Config::load()?;
    // Re-write the logon task when it already exists so upgraded installs
    // pick up new task settings without reinstalling.
    if startup_enabled()
        && let Err(error) = set_startup(Some(std::env::current_exe()?.as_path()))
    {
        log_error(&format!("Could not refresh the logon task: {error:#}"));
    }
    let events = shell::Events::new()?;
    let hwnd = events.window.0;
    let (tx, rx) = mpsc::channel();
    let endpoint = Endpoint {
        target: hwnd.0 as isize,
        tx,
    };
    let tray = Tray::new(endpoint.clone(), !config.library.is_empty())?;
    let proxy_endpoint = endpoint.clone();
    let startup_endpoint = endpoint.clone();
    let thumbnail_endpoint = endpoint.clone();
    thread::spawn(move || pipe_loop(listener, endpoint));
    let (proxy_tx, proxy_rx) = mpsc::channel();
    thread::Builder::new()
        .name("DeskBloom proxy".into())
        .spawn(move || {
            while let Ok(job) = proxy_rx.recv() {
                // Debounce a burst of jobs once, then build the whole batch
                // back to back instead of waiting again for every job.
                let mut batch = vec![job];
                let deadline = Instant::now() + Duration::from_secs(10);
                loop {
                    match proxy_rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    {
                        Ok(job) => batch.push(job),
                        Err(mpsc::RecvTimeoutError::Timeout) => break,
                        Err(mpsc::RecvTimeoutError::Disconnected) => return,
                    }
                }
                for job in batch {
                    // SAFETY: This worker changes only its own scheduling priority.
                    let background = unsafe {
                        SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN).is_ok()
                    };
                    let result =
                        proxy::build_in_background(&job).map_err(|error| format!("{error:#}"));
                    if background {
                        // SAFETY: Ends the background mode started above on this thread.
                        let _ = unsafe {
                            SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_END)
                        };
                    }
                    proxy_endpoint.post(Request::ProxyReady(job, result));
                }
            }
        })?;
    let missing_thumbnails: Vec<Wallpaper> = config
        .library
        .iter()
        .filter(|item| item.kind.builtin() && item.thumbnail.is_none())
        .cloned()
        .collect();
    let mut daemon = Daemon::new(config, hwnd, proxy_tx);
    daemon.update_hotkey();
    daemon.refresh();
    // After the first refresh, which marks the copies that are playing now.
    let unused = if daemon.config.library.iter().any(|item| item.kind.video()) {
        playback_cache::KEEP_UNUSED
    } else {
        Duration::ZERO
    };
    thread::spawn(move || playback_cache::prune(unused));
    thread::spawn(move || startup_endpoint.post(Request::Startup(startup_enabled())));
    if !missing_thumbnails.is_empty() {
        let _ = thread::Builder::new()
            .name("DeskBloom thumbnails".into())
            .spawn(move || {
                thumbnail_endpoint
                    .post(Request::Thumbnails(builtin_thumbnails(&missing_thumbnails)));
            });
    }
    let mut running = true;
    let mut tray_paused = false;
    let mut tray_has_wallpapers = !daemon.config.library.is_empty();
    // Logon storms Explorer with setting/display changes; coalesce the burst
    // into a single engine refresh instead of rebuilding over and over.
    let mut refresh_at: Option<Instant> = None;
    while running {
        let mut message = MSG::default();
        // SAFETY: This process owns the message queue and its windows.
        unsafe {
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                match message.message {
                    WM_QUIT => running = false,
                    shell::REFRESH => {
                        refresh_at
                            .get_or_insert_with(|| Instant::now() + Duration::from_millis(800));
                    }
                    WM_HOTKEY if message.wParam.0 == HOTKEY as usize => {
                        let _ = daemon.run_command(Command::Next);
                    }
                    _ => {
                        let _ = TranslateMessage(&message);
                        DispatchMessageW(&message);
                    }
                }
            }
        }
        if let Some(at) = refresh_at
            && Instant::now() >= at
        {
            refresh_at = None;
            daemon.refresh();
        }
        for request in rx.try_iter() {
            match request {
                Request::Pipe(command, reply) => {
                    let result = daemon.run_command(command);
                    let _ = reply.send(daemon.reply(result));
                }
                Request::Stop => running = false,
                Request::Import(result, reply) => {
                    let result =
                        result.and_then(|(items, errors)| daemon.save_import(items, errors));
                    let _ = reply.send(daemon.reply(result));
                }
                Request::Thumbnails(items) => daemon.set_thumbnails(items),
                Request::ProxyReady(job, result) => daemon.proxy_finished(job, result),
                Request::Startup(enabled) => daemon.startup = enabled,
                Request::Tray(action) => {
                    let result = match action {
                        TrayAction::Open => open_studio(),
                        TrayAction::Toggle => daemon
                            .run_command(Command::Pause(!daemon.config.paused))
                            .map(|_| ()),
                        TrayAction::Next => daemon.run_command(Command::Next).map(|_| ()),
                        TrayAction::Exit => {
                            running = false;
                            Ok(())
                        }
                    };
                    if let Err(error) = result {
                        log_error(&format!("{error:#}"));
                    }
                }
            }
        }
        let has_wallpapers = !daemon.config.library.is_empty();
        if tray_has_wallpapers != has_wallpapers {
            tray_has_wallpapers = has_wallpapers;
            tray.toggle.set_enabled(has_wallpapers);
            tray.next.set_enabled(has_wallpapers);
        }
        daemon.draw();
        if tray_paused != daemon.config.paused {
            tray_paused = daemon.config.paused;
            tray.toggle
                .set_text(if tray_paused { "Resume" } else { "Pause" });
        }
        if running {
            let mut timeout = daemon.wait();
            if let Some(at) = refresh_at {
                let until_refresh =
                    u32::try_from(at.saturating_duration_since(Instant::now()).as_millis())
                        .unwrap_or(u32::MAX);
                timeout = timeout.min(until_refresh);
            }
            // SAFETY: No handles are passed; the call wakes on input or timeout.
            unsafe {
                MsgWaitForMultipleObjectsEx(None, timeout, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            }
        }
    }
    drop(daemon);
    drop(tray);
    tray_icon::TrayIconEvent::set_event_handler(None::<fn(tray_icon::TrayIconEvent)>);
    MenuEvent::set_event_handler(None::<fn(MenuEvent)>);
    Ok(())
}

fn log_error(error: &str) {
    append_log("daemon.log", "ERROR", error);
    if let Ok(dir) = config_dir() {
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("deskbloom.log");
        // Keep the log bounded so it can never grow without limit.
        if fs::metadata(&path).is_ok_and(|meta| meta.len() > 1_000_000) {
            let _ = fs::rename(&path, dir.join("deskbloom.log.old"));
        }
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) {
            let _ = writeln!(file, "{error}");
        }
    }
}

type PipeReply = mpsc::SyncSender<Reply>;

enum Request {
    Pipe(Command, PipeReply),
    Import(Result<(Vec<Wallpaper>, Vec<String>)>, PipeReply),
    Thumbnails(Vec<(String, PathBuf)>),
    ProxyReady(proxy::Job, std::result::Result<(), String>),
    Startup(bool),
    Tray(TrayAction),
    Stop,
}

#[derive(Clone)]
struct Endpoint {
    target: isize,
    tx: mpsc::Sender<Request>,
}

impl Endpoint {
    fn post(&self, request: Request) {
        if self.tx.send(request).is_ok() {
            // SAFETY: This is the daemon event window; a stale HWND fails at shutdown.
            let _ = unsafe {
                PostMessageW(
                    Some(HWND(self.target as *mut _)),
                    shell::WAKE,
                    WPARAM(0),
                    LPARAM(0),
                )
            };
        }
    }
}

fn pipe_loop(listener: interprocess::local_socket::Listener, endpoint: Endpoint) {
    use interprocess::local_socket::prelude::*;
    const MAX_CONCURRENT_CLIENTS: usize = 16;
    let active = Arc::new(AtomicUsize::new(0));
    struct ActiveGuard(Arc<AtomicUsize>);
    impl Drop for ActiveGuard {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::AcqRel);
        }
    }
    for stream in listener.incoming() {
        // A failed accept must never end IPC; keep serving the next client.
        let Ok(stream) = stream else {
            thread::sleep(Duration::from_millis(50));
            continue;
        };
        if active.load(Ordering::Acquire) >= MAX_CONCURRENT_CLIENTS {
            drop(stream);
            thread::sleep(Duration::from_millis(20));
            continue;
        }
        active.fetch_add(1, Ordering::AcqRel);
        let active_clone = active.clone();
        let endpoint = endpoint.clone();
        thread::spawn(move || {
            let _guard = ActiveGuard(active_clone);
            let Ok(command) = read_message(&stream) else {
                return;
            };
            let exit = matches!(command, Command::Exit);
            let is_import = matches!(command, Command::Import(_));
            let (tx, rx) = mpsc::sync_channel(1);
            match command {
                Command::Import(paths) => {
                    // Importing scans media and decodes thumbnails; run off-thread.
                    let import_endpoint = endpoint.clone();
                    thread::spawn(move || {
                        import_endpoint.post(Request::Import(import_files(paths), tx));
                    });
                }
                command => endpoint.post(Request::Pipe(command, tx)),
            }
            let wait = if is_import {
                Duration::from_secs(120)
            } else {
                Duration::from_secs(30)
            };
            if let Ok(reply) = rx.recv_timeout(wait) {
                let _ = write_message(&stream, &reply);
            }
            if exit {
                endpoint.post(Request::Stop);
            }
        });
    }
}

#[derive(Clone, Copy)]
enum TrayAction {
    Open,
    Toggle,
    Next,
    Exit,
}

struct Tray {
    _icon: TrayIcon,
    toggle: MenuItem,
    next: MenuItem,
}

impl Tray {
    fn new(endpoint: Endpoint, has_wallpapers: bool) -> Result<Self> {
        let menu = Menu::new();
        let open = MenuItem::new("Open DeskBloom", true, None);
        let toggle = MenuItem::new("Pause", has_wallpapers, None);
        let next = MenuItem::new("Next Wallpaper", has_wallpapers, None);
        let exit = MenuItem::new("Exit", true, None);
        menu.append_items(&[
            &open,
            &toggle,
            &next,
            &PredefinedMenuItem::separator(),
            &exit,
        ])?;
        let actions = [
            (open.id().clone(), TrayAction::Open),
            (toggle.id().clone(), TrayAction::Toggle),
            (next.id().clone(), TrayAction::Next),
            (exit.id().clone(), TrayAction::Exit),
        ];
        let menu_target = endpoint.clone();
        MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
            if let Some((_, action)) = actions.iter().find(|(id, _)| id == &event.id) {
                menu_target.post(Request::Tray(*action));
            }
        }));
        tray_icon::TrayIconEvent::set_event_handler(Some(move |event| {
            if matches!(
                event,
                tray_icon::TrayIconEvent::DoubleClick {
                    button: tray_icon::MouseButton::Left,
                    ..
                }
            ) {
                endpoint.post(Request::Tray(TrayAction::Open));
            }
        }));
        let mut reader = png::Decoder::new(Cursor::new(include_bytes!(
            "../../../assets/brand/icons/32.png"
        )))
        .read_info()?;
        let mut bytes = vec![0; reader.output_buffer_size().context("Invalid tray icon")?];
        let info = reader.next_frame(&mut bytes)?;
        // The supplied icon has no transparency.
        if info.color_type == png::ColorType::Rgb {
            bytes = bytes
                .chunks_exact(3)
                .flat_map(|pixel| [pixel[0], pixel[1], pixel[2], 255])
                .collect();
        }
        let icon = Icon::from_rgba(bytes, info.width, info.height)?;
        let icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip("DeskBloom")
            .with_icon(icon)
            .build()?;
        Ok(Self {
            _icon: icon,
            toggle,
            next,
        })
    }
}

fn open_studio() -> Result<()> {
    Process::new(std::env::current_exe()?.with_file_name("deskbloom-studio.exe"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("Launch DeskBloom Studio")?;
    Ok(())
}

struct Daemon {
    config: Config,
    display_list: Vec<Display>,
    engine: Option<Engine>,
    /// Kept while shaders play, so a new wallpaper needs no second device.
    gpu: Option<Arc<shader::Gpu>>,
    audio: Option<audio::Audio>,
    audio_wanted_at: Instant,
    sampler: telemetry::Sampler,
    governor: governor::Governor,
    error: Option<String>,
    status: &'static str,
    retry: Option<Instant>,
    retry_failures: u32,
    last_watchdog: Instant,
    shell_request: Option<Instant>,
    legacy_shell_request: bool,
    hwnd: HWND,
    hotkey_registered: bool,
    startup: bool,
    proxy_tx: mpsc::Sender<proxy::Job>,
    proxy_pending: HashSet<PathBuf>,
    proxy_failed: HashMap<PathBuf, Instant>,
}

impl Daemon {
    fn new(config: Config, hwnd: HWND, proxy_tx: mpsc::Sender<proxy::Job>) -> Self {
        Self {
            config,
            display_list: Vec::new(),
            engine: None,
            gpu: None,
            audio: None,
            audio_wanted_at: Instant::now(),
            sampler: telemetry::Sampler::new(),
            governor: governor::Governor::new(),
            error: None,
            status: "Starting",
            retry: None,
            retry_failures: 0,
            last_watchdog: Instant::now(),
            shell_request: None,
            legacy_shell_request: false,
            hwnd,
            hotkey_registered: false,
            startup: false,
            proxy_tx,
            proxy_pending: HashSet::new(),
            proxy_failed: HashMap::new(),
        }
    }

    fn refresh(&mut self) {
        let current = displays();
        let layout_changed = current != self.display_list;
        self.display_list = current;
        let status = if self.config.paused {
            "Paused"
        } else {
            RESUME_MESSAGE
        };
        let changed = self.status != status;
        self.status = status;
        if status != RESUME_MESSAGE || !self.config.has_selection(&self.display_list) {
            self.engine.take();
            self.gpu.take();
            self.audio.take();
            self.retry = None;
            self.retry_failures = 0;
            self.error = None;
            return;
        }
        if layout_changed {
            self.retry_failures = 0;
        }
        // Watchdog: re-attach when a wallpaper window ends up outside the
        // desktop slot, hidden, or out of Z-order (Explorer restarts, sleep/resume, DPI changes).
        let unhealthy = self.engine.as_ref().is_some_and(|e| !e.healthy());
        if layout_changed || unhealthy {
            self.engine.take();
        }
        if self.engine.is_none()
            && (changed || layout_changed || self.retry.is_none_or(|at| Instant::now() >= at))
        {
            match self.build_engine(&self.config.clone()) {
                Ok(engine) => {
                    self.retry_failures = 0;
                    self.adopt(engine);
                }
                Err(error) => {
                    let detail = format!("{error:#}");
                    if self.error.as_ref() != Some(&detail) {
                        log_error(&detail);
                    }
                    self.error = Some(detail.clone());
                    let now = Instant::now();
                    let delay = if detail.contains("Explorer") && !detail.contains("elevated") {
                        if self
                            .shell_request
                            .is_none_or(|at| now - at >= Duration::from_secs(2))
                        {
                            shell::request_desktop(self.legacy_shell_request);
                            self.legacy_shell_request = !self.legacy_shell_request;
                            self.shell_request = Some(now);
                        }
                        Duration::from_millis(350)
                    } else {
                        self.retry_failures = self.retry_failures.saturating_add(1);
                        let secs = match self.retry_failures {
                            1 => 3,
                            2 => 8,
                            3 => 20,
                            _ => 60,
                        };
                        Duration::from_secs(secs)
                    };
                    self.retry = Some(Instant::now() + delay);
                }
            }
        }
        let wanted = self.audio_wanted();
        self.update_audio(wanted);
    }

    /// Open the wallpapers `config` asks for, on the graphics device in use.
    fn build_engine(&mut self, config: &Config) -> Result<Engine> {
        let mut gpu = self.gpu.take().filter(|gpu| !gpu.lost() && !gpu.outdated());
        let engine = Engine::new(config, &self.display_list, self.hwnd, &mut gpu)?;
        // Keep the device only while something draws with it.
        self.gpu = gpu.filter(|_| engine.shaders(config).next().is_some());
        Ok(engine)
    }

    /// Whether any visible wallpaper would use system audio right now.
    fn audio_wanted(&self) -> bool {
        self.config.interactive
            && self.config.audio_reactive
            && self
                .engine
                .as_ref()
                .is_some_and(|engine| engine.wants_audio(&self.config))
    }

    /// Capture only while it is used. A short delay before stopping avoids
    /// restarting the stream when windows are moved around.
    fn update_audio(&mut self, wanted: bool) {
        let now = Instant::now();
        if wanted {
            self.audio_wanted_at = now;
            self.audio.get_or_insert_with(audio::Audio::start);
        } else if self.audio.is_some()
            && (self.engine.is_none()
                || !self.config.audio_reactive
                || now - self.audio_wanted_at >= Duration::from_secs(3))
        {
            self.audio.take();
        }
    }

    fn adopt(&mut self, mut engine: Engine) {
        self.queue_proxy_jobs(engine.take_proxy_jobs());
        self.retry = None;
        self.error = engine.failure_summary();
        if let Some(error) = &self.error {
            log_error(error);
        }
        self.engine = Some(engine);
    }

    /// Try again to fill displays whose wallpaper could not be opened, without
    /// disturbing the displays that are playing.
    fn retry_failed_layers(&mut self) {
        if !self.engine.as_mut().is_some_and(Engine::failure_retry_due) {
            return;
        }
        let Ok(engine) = self.build_engine(&self.config.clone()) else {
            return;
        };
        if self
            .engine
            .as_ref()
            .is_none_or(|current| engine.failures.len() < current.failures.len())
        {
            self.adopt(engine);
        }
    }

    fn queue_proxy_jobs(&mut self, jobs: Vec<proxy::Job>) {
        for job in jobs {
            let cache = job.cache.clone();
            if let Some(retry_at) = self.proxy_failed.get(&cache) {
                if Instant::now() < *retry_at {
                    continue;
                }
                self.proxy_failed.remove(&cache);
            }
            if !self.proxy_pending.insert(cache.clone()) {
                continue;
            }
            if self.proxy_tx.send(job).is_err() {
                self.proxy_pending.remove(&cache);
                let retry_at = Instant::now() + Duration::from_secs(600);
                self.proxy_failed.insert(cache.clone(), retry_at);
                log_error(&format!(
                    "Could not queue playback proxy {}.",
                    cache.display()
                ));
            }
        }
    }

    fn proxy_finished(&mut self, job: proxy::Job, result: std::result::Result<(), String>) {
        self.proxy_pending.remove(&job.cache);
        if let Err(error) = result {
            // Retry the same proxy after a cooldown instead of giving up forever.
            self.proxy_failed
                .insert(job.cache.clone(), Instant::now() + Duration::from_secs(600));
            log_error(&format!(
                "Playback proxy for {} failed; original video remains active: {error}",
                job.source.display()
            ));
            return;
        }
        if !self.proxy_active(&job.wallpaper_id) || self.status != RESUME_MESSAGE {
            return;
        }

        match self.build_engine(&self.config.clone()) {
            Ok(engine) => self.adopt(engine),
            Err(error) => {
                self.proxy_failed
                    .insert(job.cache, Instant::now() + Duration::from_secs(600));
                log_error(&format!(
                    "Verified playback proxy could not be opened; keeping the current wallpaper: {error:#}"
                ));
            }
        }
    }

    fn proxy_active(&self, wallpaper_id: &str) -> bool {
        if self.config.scaling == Scaling::Span {
            return self.config.current == wallpaper_id;
        }
        self.display_list.iter().any(|display| {
            self.config
                .wallpaper(self.config.assigned(&display.id))
                .is_some_and(|item| item.id == wallpaper_id)
        })
    }

    fn draw(&mut self) {
        let now = Instant::now();
        if self.retry.is_some_and(|at| now >= at) {
            self.refresh();
        } else if now.duration_since(self.last_watchdog) >= Duration::from_secs(2) {
            self.last_watchdog = now;
            if self.gpu.as_ref().is_some_and(|gpu| gpu.outdated()) {
                append_log(
                    "daemon.log",
                    "INFO",
                    "Displays or graphics changed; opening the graphics device again",
                );
                self.engine.take();
                self.gpu.take();
                self.refresh();
            } else if self.engine.as_ref().is_some_and(|e| !e.healthy()) {
                self.refresh();
            } else {
                self.retry_failed_layers();
            }
        }
        let Some(engine) = &mut self.engine else {
            return;
        };
        // Hold the last frame while a fullscreen app owns the screen or the
        // battery policy says so — media engines park, GPU work drops to zero.
        let hold = self
            .governor
            .should_hold(self.config.pause_fullscreen, self.config.pause_battery);
        if hold {
            engine.hold_until(now + Duration::from_millis(500));
            for layer in &mut engine.layers {
                if let LayerKind::Video(video, _) = &mut layer.kind {
                    video.set_paused(true);
                }
            }
            self.update_audio(false);
            return;
        }
        for layer in &mut engine.layers {
            if let LayerKind::Video(video, _) = &mut layer.kind {
                video.set_paused(false);
            }
        }
        if now < engine.next_frame() {
            return;
        }
        let audio = self
            .audio
            .as_ref()
            .map(|audio| audio.analysis(self.config.audio_gain));
        let started = Instant::now();
        let draw_result = engine.draw(now, &self.config, audio, &self.governor);
        let frame_period = engine.frame_period(&self.config, self.governor.scale());
        let adjustable = engine.adjustable(&self.config);
        let gpu = self.sampler.update().gpu;
        match draw_result {
            Ok(true) => self
                .governor
                .feed(gpu, started.elapsed(), frame_period, adjustable),
            Ok(false) => {}
            Err(error) => {
                let detail = format!("{error:#}");
                log_error(&detail);
                self.error = Some(detail);
                self.engine.take();
                self.gpu.take();
                self.retry = Some(now + Duration::from_secs(3));
            }
        }
        let wanted = self.audio_wanted();
        self.update_audio(wanted);
    }

    fn wait(&self) -> u32 {
        let at = self.engine.as_ref().map(Engine::next_frame).or(self.retry);
        at.map_or(u32::MAX, |at| {
            (at.saturating_duration_since(Instant::now())
                .as_micros()
                .div_ceil(1000))
            .min(u128::from(u32::MAX - 1)) as u32
        })
    }

    fn update_hotkey(&mut self) {
        // SAFETY: Hotkey changes run on this window's owning thread.
        unsafe {
            if self.config.hotkey && !self.hotkey_registered {
                self.hotkey_registered = RegisterHotKey(
                    Some(self.hwnd),
                    HOTKEY,
                    MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
                    u32::from(VK_RIGHT.0),
                )
                .is_ok();
                if !self.hotkey_registered {
                    log_error("Could not register Ctrl+Alt+Right; another application may own it.");
                }
            } else if !self.config.hotkey && self.hotkey_registered {
                let _ = UnregisterHotKey(Some(self.hwnd), HOTKEY);
                self.hotkey_registered = false;
            }
        }
    }

    fn reply(&mut self, result: Result<Option<String>>) -> Reply {
        let mut telemetry = self.sampler.update().clone();
        telemetry.status = if !self.config.has_selection(&self.display_list) {
            "No wallpaper selected"
        } else if self.governor.fullscreen {
            "Paused for fullscreen app"
        } else if self.governor.battery {
            "Paused on battery"
        } else if self.error.is_some() && self.engine.is_none() {
            "Playback unavailable"
        } else {
            self.status
        }
        .into();
        telemetry.error = self
            .error
            .clone()
            .or_else(|| self.audio.as_ref().and_then(audio::Audio::error));
        telemetry.audio = self.audio.as_ref().map_or([0.0; 4], |audio| {
            audio.analysis(self.config.audio_gain).levels
        });
        let (message, error) = match result {
            Ok(message) => (message, None),
            Err(error) => (None, Some(format!("{error:#}"))),
        };
        Reply {
            snapshot: Snapshot {
                config: self.config.clone(),
                displays: self.display_list.clone(),
                telemetry,
                startup: self.startup,
                engine: deskbloom_shared::updater::CURRENT_VERSION.to_owned(),
            },
            message,
            error,
        }
    }

    fn run_command(&mut self, command: Command) -> Result<Option<String>> {
        let mut config = self.config.clone();
        let mut rebuild = false;
        let mut hotkey_added = false;
        let mut deleted_thumbnail = None;
        let mut deleted_copies = Vec::new();
        let mut applied = None;
        let notice = match command {
            Command::Status | Command::Exit => return Ok(None),
            Command::Import(_) => bail!("Import must be prepared by the media worker"),
            Command::Apply { id, display } => {
                if !validate_safe_id(&id) {
                    bail!("Invalid wallpaper identifier");
                }
                let item = config
                    .wallpaper(&id)
                    .context("Wallpaper no longer exists")?;
                let notice = if item.inputs().reactive
                    && item.inputs().audio
                    && item.effects().audio
                    && !config.audio_reactive
                {
                    "Wallpaper applied. Turn on React to system audio to make it move with music."
                } else {
                    "Wallpaper applied"
                };
                let applied_id = id.clone();
                if display == ALL_DISPLAYS {
                    config.current = id;
                    config.assignments.clear();
                } else {
                    if !self.display_list.iter().any(|item| item.id == display) {
                        bail!("Display is disconnected");
                    }
                    if config.scaling == Scaling::Span {
                        config.scaling = Scaling::Fill;
                    }
                    config.assignments.insert(display, id);
                }
                config.paused = false;
                rebuild = true;
                applied = Some(applied_id);
                Some(notice.into())
            }
            Command::Rename { id, title } => {
                if !validate_safe_id(&id) {
                    bail!("Invalid wallpaper identifier");
                }
                let title = title.trim();
                if title.is_empty() || title.chars().count() > 100 {
                    bail!("Enter a name between 1 and 100 characters.");
                }
                item_mut(&mut config, &id)?.title = title.into();
                None
            }
            Command::Favorite(id) => {
                if !validate_safe_id(&id) {
                    bail!("Invalid wallpaper identifier");
                }
                let wallpaper = item_mut(&mut config, &id)?;
                wallpaper.favorite = !wallpaper.favorite;
                None
            }
            Command::Remove(id) => {
                if !validate_safe_id(&id) {
                    bail!("Invalid wallpaper identifier");
                }
                let index = config
                    .library
                    .iter()
                    .position(|item| item.id == id)
                    .context("Wallpaper no longer exists")?;
                let removed = config.library.remove(index);
                if removed.kind.video()
                    && let Some(source) = removed.path.as_deref()
                    && !config.library.iter().any(|item| item.path == removed.path)
                {
                    let size = [removed.width, removed.height];
                    deleted_copies = self
                        .display_list
                        .iter()
                        .filter_map(|d| {
                            playback_cache::proxy_path(source, size, [d.width, d.height])
                        })
                        .map(|(copy, _, _)| copy)
                        .collect();
                }
                deleted_thumbnail = removed.thumbnail;
                rebuild =
                    config.current == id || config.assignments.values().any(|item| item == &id);
                config.assignments.retain(|_, selected| selected != &id);
                if config.current == id {
                    config.current = config
                        .library
                        .first()
                        .map(|item| item.id.clone())
                        .unwrap_or_default();
                }
                Some("Wallpaper removed from library".into())
            }
            Command::Pause(paused) => {
                config.paused = paused;
                None
            }
            Command::Next => {
                return self.apply_next();
            }
            Command::DismissNotice => {
                config.notice = None;
                None
            }
            Command::SetVolume(value) => {
                config.volume = value.min(100);
                None
            }
            Command::SetMuted(value) => {
                config.muted = value;
                None
            }
            Command::SetFps(value) => {
                config.fps = value;
                None
            }
            Command::SetScaling(value) => {
                rebuild = (config.scaling == Scaling::Span) != (value == Scaling::Span);
                if value == Scaling::Span
                    && config.current.is_empty()
                    && let Some(id) = self
                        .display_list
                        .iter()
                        .find_map(|d| config.assignments.get(&d.id))
                {
                    config.current.clone_from(id);
                }
                config.scaling = value;
                None
            }
            Command::SetEffects { id, effects } => {
                if !validate_safe_id(&id) {
                    bail!("Invalid wallpaper identifier");
                }
                let effects = effects.sanitized();
                item_mut(&mut config, &id)?.effects =
                    (effects != Effects::default()).then_some(effects);
                None
            }
            Command::SetInteractive(value) => {
                config.interactive = value;
                None
            }
            Command::SetAudio(value) => {
                if value {
                    self.audio.take();
                }
                config.audio_reactive = value;
                None
            }
            Command::SetAudioGain(value) => {
                if !value.is_finite() {
                    bail!("Audio reactivity gain must be a finite number.");
                }
                config.audio_gain = value.clamp(0.0, 3.0);
                None
            }
            Command::SetShaderSpeed(value) => {
                if !value.is_finite() {
                    bail!("Shader speed must be a finite number.");
                }
                config.shader_speed = value.clamp(0.1, 3.0);
                None
            }
            Command::SetShaderColor(value) => {
                config.shader_color = value;
                None
            }
            Command::SetFullscreenPause(value) => {
                config.pause_fullscreen = value;
                None
            }
            Command::SetBatteryPause(value) => {
                config.pause_battery = value;
                None
            }
            Command::SetAutoUpdate(value) => {
                config.auto_update = value;
                None
            }
            Command::SetWinterEffects(value) => {
                config.winter_effects = value;
                None
            }
            Command::SetStartup(value) => {
                set_startup(value.then(std::env::current_exe).transpose()?.as_deref())?;
                self.startup = value;
                return Ok(None);
            }
            Command::SetHotkey(value) => {
                if value && !self.hotkey_registered {
                    // SAFETY: This daemon owns and dispatches the window.
                    unsafe {
                        RegisterHotKey(
                            Some(self.hwnd),
                            HOTKEY,
                            MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
                            u32::from(VK_RIGHT.0),
                        )
                    }
                    .context("Ctrl+Alt+Right is unavailable")?;
                    hotkey_added = true;
                }
                config.hotkey = value;
                None
            }
            Command::ClearAssignment(value) => {
                rebuild = config.assignments.remove(&value).is_some();
                None
            }
        };
        let mut replacement_jobs = Vec::new();
        let replacement = if rebuild && !config.paused && config.has_selection(&self.display_list) {
            match self.build_engine(&config) {
                Ok(mut engine) => {
                    if let Some(failure) = applied
                        .as_ref()
                        .and_then(|id| engine.failures.iter().find(|f| f.id == *id))
                    {
                        bail!("{}", failure.error);
                    }
                    replacement_jobs = engine.take_proxy_jobs();
                    Some(engine)
                }
                // Only choosing a wallpaper requires it to play. Removing one or
                // changing a setting must work even if the rest are unavailable.
                Err(error) if applied.is_none() && error.is::<Unplayable>() => None,
                Err(error) => return Err(error),
            }
        } else {
            None
        };
        if let Err(error) = config.save() {
            if hotkey_added {
                // SAFETY: Rolls back this command's hotkey on the owning thread.
                let _ = unsafe { UnregisterHotKey(Some(self.hwnd), HOTKEY) };
            }
            return Err(error);
        }
        self.hotkey_registered |= hotkey_added;
        self.config = config;
        if rebuild {
            self.error = replacement.as_ref().and_then(Engine::failure_summary);
            self.engine = replacement;
            if self.engine.is_none() {
                self.gpu.take();
            }
            self.retry = None;
            self.retry_failures = 0;
        }
        self.queue_proxy_jobs(replacement_jobs);
        for copy in deleted_copies {
            // A copy that is still open goes at a later start of the daemon.
            let _ = fs::remove_file(copy);
        }
        if let Some(path) = deleted_thumbnail
            && let Some(safe) = validate_thumbnail_path(&path)
        {
            let _ = fs::remove_file(safe);
        }
        self.update_hotkey();
        self.refresh();
        Ok(notice)
    }

    /// Apply the next wallpaper that works, so one missing file cannot trap "Next".
    fn apply_next(&mut self) -> Result<Option<String>> {
        // Opening a damaged file can take seconds, so give up after a few.
        const MAX_ATTEMPTS: usize = 3;
        let candidates: Vec<_> = self
            .config
            .next_candidates()
            .filter(|item| {
                item.kind.builtin()
                    || item
                        .path
                        .as_deref()
                        .is_some_and(|path| validate_local_file(path, None).is_ok())
            })
            .map(|item| item.id.clone())
            .take(MAX_ATTEMPTS)
            .collect();
        let mut last_error = None;
        for id in candidates {
            match self.run_command(Command::Apply {
                id,
                display: ALL_DISPLAYS.into(),
            }) {
                Err(error) if error.is::<Unplayable>() => last_error = Some(error),
                result => return result,
            }
        }
        Err(last_error.unwrap_or_else(|| anyhow::anyhow!("No other wallpaper is available")))
    }

    fn save_import(
        &mut self,
        items: Vec<Wallpaper>,
        errors: Vec<String>,
    ) -> Result<Option<String>> {
        let mut config = self.config.clone();
        let mut accepted = Vec::new();
        for item in items {
            if library_contains_path(&config.library, item.path.as_deref()) {
                if let Some(path) = item.thumbnail {
                    let _ = fs::remove_file(path);
                }
            } else {
                accepted.push(item.clone());
                config.library.push(item);
            }
        }
        if let Err(error) = config.save() {
            clear_thumbnails(&accepted);
            return Err(error);
        }
        self.config = config;
        if accepted.is_empty() && !errors.is_empty() {
            bail!("{}", errors.join("\n"));
        }
        Ok(Some(if accepted.is_empty() {
            "Already in your library".into()
        } else if errors.is_empty() {
            format!("Added {} wallpaper(s)", accepted.len())
        } else {
            format!(
                "Added {} wallpaper(s); {} failed: {}",
                accepted.len(),
                errors.len(),
                errors.join("; ")
            )
        }))
    }

    fn set_thumbnails(&mut self, thumbnails: Vec<(String, PathBuf)>) {
        let mut config = self.config.clone();
        let mut unused = Vec::new();
        for (id, path) in thumbnails {
            match config.library.iter_mut().find(|item| item.id == id) {
                Some(item) if item.thumbnail.is_none() => item.thumbnail = Some(path),
                _ => unused.push(path),
            }
        }
        for path in unused {
            let _ = fs::remove_file(path);
        }
        match config.save() {
            Ok(()) => self.config = config,
            Err(error) => log_error(&format!("Could not save shader thumbnails: {error:#}")),
        }
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        if self.hotkey_registered {
            // SAFETY: This process registered this window's hotkey.
            let _ = unsafe { UnregisterHotKey(Some(self.hwnd), HOTKEY) };
        }
    }
}

fn item_mut<'a>(config: &'a mut Config, id: &str) -> Result<&'a mut Wallpaper> {
    config
        .library
        .iter_mut()
        .find(|item| item.id == id)
        .context("Wallpaper no longer exists")
}

fn library_contains_path(library: &[Wallpaper], candidate: Option<&Path>) -> bool {
    let Some(candidate) = candidate else {
        return false;
    };
    let candidate = candidate.to_string_lossy();
    library.iter().any(|existing| {
        existing
            .path
            .as_ref()
            .is_some_and(|path| path.to_string_lossy().eq_ignore_ascii_case(&candidate))
    })
}

fn clear_thumbnails(items: &[Wallpaper]) {
    for path in items.iter().filter_map(|item| item.thumbnail.as_deref()) {
        let _ = fs::remove_file(path);
    }
}

fn import_files(paths: Vec<PathBuf>) -> Result<(Vec<Wallpaper>, Vec<String>)> {
    if paths.is_empty() || paths.len() > 30 {
        bail!("Add between 1 and 30 wallpapers at a time.");
    }
    let directory = config_dir()?.join("thumbnails");
    fs::create_dir_all(&directory)?;
    let mut media: Option<std::result::Result<video::MediaRuntime, String>> = None;
    let mut items = Vec::new();
    let mut errors = Vec::new();
    for path in paths {
        if Kind::from_path(&path).is_ok_and(Kind::video) {
            let state = media.get_or_insert_with(|| {
                video::MediaRuntime::start()
                    .context(
                        "Windows Media Foundation is unavailable. Install the Windows Media Feature Pack to use video wallpapers.",
                    )
                    .map_err(|error| format!("{error:#}"))
            });
            if let Err(msg) = state {
                errors.push(format!("Import {}: {msg}", path.display()));
                continue;
            }
        }
        match prepare_item(&path, &directory).with_context(|| format!("Import {}", path.display()))
        {
            Ok(item) => items.push(item),
            Err(error) => errors.push(format!("{error:#}")),
        }
    }
    if items.is_empty() {
        bail!("{}", errors.join("\n"));
    }
    Ok((items, errors))
}

fn builtin_thumbnails(items: &[Wallpaper]) -> Vec<(String, PathBuf)> {
    if items.is_empty() {
        return Vec::new();
    }
    let gpu = match shader::Gpu::offscreen() {
        Ok(gpu) => gpu,
        Err(error) => {
            log_error(&format!("Thumbnails: {error:#}"));
            return Vec::new();
        }
    };
    let render = |item: &Wallpaper| -> Result<PathBuf> {
        let directory = config_dir()?.join("thumbnails");
        fs::create_dir_all(&directory)?;
        let thumbnail = thumbnail_file(&directory)?;
        shader::thumbnail(&gpu, item, &thumbnail)?;
        Ok(thumbnail.keep()?)
    };
    items
        .iter()
        .filter_map(|item| match render(item) {
            Ok(path) => Some((item.id.clone(), path)),
            Err(error) => {
                log_error(&format!("Thumbnail for {}: {error:#}", item.title));
                None
            }
        })
        .collect()
}

fn thumbnail_file(directory: &Path) -> Result<tempfile::TempPath> {
    Ok(tempfile::Builder::new()
        .prefix("wall-")
        .suffix(".png")
        .tempfile_in(directory)?
        .into_temp_path())
}

fn prepare_item(path: &Path, directory: &Path) -> Result<Wallpaper> {
    const MAX_VIDEO_BYTES: u64 = 4 * 1024 * 1024 * 1024;
    let kind = Kind::from_path(path)?;
    let max_bytes = if kind.shader() {
        MAX_SHADER_BYTES
    } else {
        MAX_VIDEO_BYTES
    };
    let path = validate_local_file(path, Some(max_bytes))?;
    let title: String = path
        .file_stem()
        .context("The wallpaper needs a filename")?
        .to_string_lossy()
        .trim()
        .chars()
        .take(100)
        .collect();
    if title.is_empty() {
        bail!("The wallpaper needs a filename");
    }
    let thumbnail = thumbnail_file(directory)?;
    let id = thumbnail
        .file_stem()
        .context("Missing generated ID")?
        .to_string_lossy()
        .into_owned();
    let mut item = Wallpaper {
        id,
        title,
        kind,
        path: Some(path.clone()),
        favorite: false,
        width: 3840,
        height: 2160,
        fps: None,
        thumbnail: None,
        effects: None,
    };
    if item.kind.shader() {
        shader::thumbnail(&shader::Gpu::offscreen()?, &item, &thumbnail)?;
    } else {
        (item.width, item.height, item.fps) = video::thumbnail(&path, &thumbnail)?;
    }
    item.thumbnail = Some(thumbnail.keep()?);
    Ok(item)
}

enum LayerKind {
    Shader(Box<shader::DesktopShader>),
    Video(Box<video::DesktopVideo>, Option<f32>),
}

struct Layer {
    kind: LayerKind,
    window: shell::Window,
    next_frame: Instant,
    bounds: shell::Bounds,
}

/// Marks an error as caused by one wallpaper rather than the desktop itself.
#[derive(Debug)]
struct Unplayable(String);

impl std::fmt::Display for Unplayable {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{} could not be played", self.0)
    }
}

struct LayerFailure {
    id: String,
    error: String,
    /// Set while the source file is absent, so its return can be noticed.
    missing: Option<PathBuf>,
}

struct Engine {
    slot: shell::DesktopSlot,
    layers: Vec<Layer>,
    proxy_jobs: Vec<proxy::Job>,
    /// Weak-GPU profile: lower proxy ceiling and a 30 FPS cap.
    lite: bool,
    /// Displays left without a wallpaper because theirs could not be opened.
    failures: Vec<LayerFailure>,
    failure_retries: u8,
    failure_retry_at: Instant,
}

impl Engine {
    fn new(
        config: &Config,
        displays: &[Display],
        host: HWND,
        shared_gpu: &mut Option<Arc<shader::Gpu>>,
    ) -> Result<Self> {
        let slot = shell::ensure_desktop_slot()?;
        let slot_desc = match slot {
            shell::DesktopSlot::WorkerW(_) => "WorkerW",
            shell::DesktopSlot::Raised {
                expect_worker: true,
                ..
            } => "Raised(WorkerW)",
            shell::DesktopSlot::Raised {
                expect_worker: false,
                ..
            } => "Raised(Fallback)",
        };
        append_log(
            "daemon.log",
            "INFO",
            &format!(
                "Attaching engine using desktop slot {slot_desc} across {} display(s)",
                displays.len()
            ),
        );
        let lite = video::dedicated_vram_mb().is_some_and(|mb| mb < 2048);
        let mut layers = Vec::new();
        let mut proxy_jobs = Vec::new();
        let mut failures = Vec::new();
        let mut first_error = None;
        if config.scaling == Scaling::Span {
            let bounds = shell::span(displays).context("No connected display")?;
            let item = config
                .wallpaper(&config.current)
                .context("No wallpaper selected")?;
            let (layer, job) =
                Self::layer(host, slot, bounds, config, item, true, lite, shared_gpu)?;
            layers.push(layer);
            proxy_jobs.extend(job);
        } else {
            let mut sound = false;
            for display in displays {
                if let Some(item) = config.wallpaper(config.assigned(&display.id)) {
                    let audio = item.kind.video() && !sound;
                    let (layer, job) = match Self::layer(
                        host,
                        slot,
                        display.into(),
                        config,
                        item,
                        audio,
                        lite,
                        shared_gpu,
                    ) {
                        Ok(layer) => layer,
                        Err(error) if error.is::<Unplayable>() => {
                            failures.push(LayerFailure {
                                id: item.id.clone(),
                                error: format!("{error:#}"),
                                missing: item.path.clone().filter(|path| !path.is_file()),
                            });
                            first_error.get_or_insert(error);
                            continue;
                        }
                        Err(error) => return Err(error),
                    };
                    layers.push(layer);
                    proxy_jobs.extend(job);
                    sound |= audio;
                }
            }
        }
        if layers.is_empty() {
            if let Some(error) = first_error {
                return Err(error);
            }
            bail!("No wallpaper or display is available");
        }
        for layer in &layers {
            // SAFETY: All layers are attached, rendered, and own their child windows.
            let _ = unsafe { ShowWindow(layer.window.0, SW_SHOWNOACTIVATE) };
        }
        Ok(Self {
            slot,
            layers,
            proxy_jobs,
            lite,
            failures,
            failure_retries: 0,
            failure_retry_at: Instant::now() + Duration::from_secs(3),
        })
    }

    fn failure_summary(&self) -> Option<String> {
        let errors: Vec<_> = self.failures.iter().map(|f| f.error.as_str()).collect();
        (!errors.is_empty()).then(|| errors.join("; "))
    }

    /// Whether to try the failed displays again: when a missing file is back,
    /// and otherwise three times in case the failure was temporary.
    fn failure_retry_due(&mut self) -> bool {
        let mut due = false;
        for failure in &mut self.failures {
            if failure.missing.as_ref().is_some_and(|path| path.is_file()) {
                failure.missing = None;
                due = true;
            }
        }
        if self.failures.iter().any(|f| f.missing.is_none())
            && self.failure_retries < 3
            && Instant::now() >= self.failure_retry_at
        {
            self.failure_retries += 1;
            let delay = [8, 20, 60][usize::from(self.failure_retries) - 1];
            self.failure_retry_at = Instant::now() + Duration::from_secs(delay);
            due = true;
        }
        due
    }

    fn healthy(&self) -> bool {
        self.layers
            .iter()
            .all(|layer| shell::slot_healthy(self.slot, &layer.window, layer.bounds))
    }

    #[allow(clippy::too_many_arguments)]
    fn layer(
        host: HWND,
        slot: shell::DesktopSlot,
        bounds: shell::Bounds,
        config: &Config,
        item: &Wallpaper,
        audio: bool,
        lite: bool,
        shared_gpu: &mut Option<Arc<shader::Gpu>>,
    ) -> Result<(Layer, Option<proxy::Job>)> {
        let unplayable = || Unplayable(item.title.clone());
        let source = if item.kind.builtin() {
            PathBuf::new()
        } else {
            let max_bytes = item.kind.shader().then_some(MAX_SHADER_BYTES);
            item.path
                .as_deref()
                .context("Wallpaper has no source file")
                .and_then(|path| validate_local_file(path, max_bytes))
                .with_context(unplayable)?
        };

        // Create and attach the hidden child window before constructing the
        // DXGI/wgpu swapchain so DWM/DPI bounds are settled prior to surface init.
        let window = shell::wallpaper_window(host, bounds)?;
        shell::attach(&window, slot, bounds)?;

        let (kind, proxy_job) = if item.kind.shader() {
            let (desktop_shader, gpu) =
                shader::DesktopShader::new(shared_gpu.as_ref(), window.0, bounds, item, lite)
                    .with_context(unplayable)?;
            *shared_gpu = Some(gpu);
            (LayerKind::Shader(Box::new(desktop_shader)), None)
        } else {
            // Weak GPUs get a lower proxy ceiling so decode stays cheap.
            let (plan_w, plan_h) = if lite {
                proxy::fit_bounds(bounds.width, bounds.height, 1280, 720)
            } else {
                (bounds.width, bounds.height)
            };
            let plan = proxy::plan(
                &item.id,
                &source,
                item.width,
                item.height,
                plan_w,
                plan_h,
                item.fps,
            );
            let (playback_path, proxy_job) = plan.map_or_else(
                || (source.clone(), None),
                |plan| (plan.playback_path, plan.job),
            );
            let open = |path: &Path| {
                video::DesktopVideo::new(
                    window.0,
                    bounds.width,
                    bounds.height,
                    item,
                    path,
                    config,
                    audio,
                )
            };
            let video = match open(&playback_path) {
                Err(_) if playback_path != source => {
                    // The cached proxy is unreadable; remove it so it is rebuilt
                    // from the source instead of stalling every retry.
                    let _ = fs::remove_file(&playback_path);
                    open(&source)
                }
                result => result,
            }
            .with_context(unplayable)?;
            (LayerKind::Video(Box::new(video), item.fps), proxy_job)
        };
        Ok((
            Layer {
                kind,
                window,
                next_frame: Instant::now(),
                bounds,
            },
            proxy_job,
        ))
    }

    fn take_proxy_jobs(&mut self) -> Vec<proxy::Job> {
        std::mem::take(&mut self.proxy_jobs)
    }

    fn next_frame(&self) -> Instant {
        self.layers
            .iter()
            .map(|layer| layer.next_frame)
            .min()
            .unwrap_or_else(Instant::now)
    }

    /// Push the next due frame out while the wallpaper is held, so the
    /// message loop sleeps instead of spinning.
    fn hold_until(&mut self, at: Instant) {
        for layer in &mut self.layers {
            layer.next_frame = at.max(layer.next_frame);
        }
    }

    /// Shader layers with the library entry each one shows.
    fn shaders<'a>(
        &'a self,
        config: &'a Config,
    ) -> impl Iterator<Item = (&'a shader::DesktopShader, &'a Wallpaper)> {
        self.layers.iter().filter_map(|layer| match &layer.kind {
            LayerKind::Shader(shader) => Some((&**shader, config.wallpaper(shader.id())?)),
            LayerKind::Video(..) => None,
        })
    }

    fn wants_audio(&self, config: &Config) -> bool {
        self.shaders(config)
            .any(|(shader, item)| config.reactions(item).1 && !shader.is_occluded())
    }

    fn adjustable(&self, config: &Config) -> bool {
        self.shaders(config)
            .any(|(_, item)| shader::adjustable(item))
    }

    fn layer_period(&self, layer: &Layer, config: &Config, scale: f32) -> Duration {
        let fps = match config.fps {
            Fps::Thirty => 30.0,
            Fps::Sixty => 60.0,
            Fps::Auto => match &layer.kind {
                LayerKind::Shader(shader) => {
                    let quality = config
                        .wallpaper(shader.id())
                        .map_or(Quality::Auto, |item| item.effects().quality);
                    // Pointer movement is where a low frame rate shows most.
                    if matches!(quality, Quality::Auto | Quality::High) && shader.pointer_moving() {
                        60.0
                    } else {
                        30.0
                    }
                }
                LayerKind::Video(_, fps) => f64::from(fps.unwrap_or(30.0).clamp(1.0, 60.0)),
            },
        }
        .min(if self.lite { 30.0 } else { f64::INFINITY })
            * f64::from(scale.max(1.0 / 6.0));
        Duration::from_secs_f64(fps.clamp(1.0, 60.0).recip())
    }

    fn frame_period(&self, config: &Config, scale: f32) -> Duration {
        self.layers
            .iter()
            .map(|layer| self.layer_period(layer, config, scale))
            .min()
            .unwrap_or_else(|| Duration::from_secs_f64(1.0 / 30.0))
    }

    fn draw(
        &mut self,
        now: Instant,
        config: &Config,
        audio: Option<spectrum::Analysis>,
        governor: &governor::Governor,
    ) -> Result<bool> {
        let mut drew = false;
        // Read at most once per round, and only if a wallpaper uses it.
        let pointer = OnceCell::new();
        for index in 0..self.layers.len() {
            let layer = &self.layers[index];
            if now < layer.next_frame {
                continue;
            }
            let period = self.layer_period(layer, config, governor.scale());
            let next = layer.next_frame + period;
            let layer = &mut self.layers[index];
            layer.next_frame = if next > now { next } else { now + period };
            match &mut layer.kind {
                LayerKind::Shader(shader) => {
                    let mouse = config
                        .wallpaper(shader.id())
                        .is_some_and(|item| config.reactions(item).0);
                    let inputs = shader::Inputs {
                        pointer: mouse
                            .then(|| *pointer.get_or_init(shader::Pointer::read))
                            .flatten(),
                        audio,
                    };
                    if shader.draw(config, &inputs, governor.detail())? {
                        drew = true;
                    } else {
                        // Hidden behind windows; look again a few times a second.
                        layer.next_frame = now + Duration::from_millis(300);
                    }
                }
                LayerKind::Video(video, _) => {
                    drew = true;
                    video.draw(config)?;
                }
            }
        }
        Ok(drew)
    }
}
