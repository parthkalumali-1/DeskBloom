use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, Read, Write},
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Component, Path, PathBuf},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use crate::builtins::{BUILTINS, Builtin, Inputs, RETIRED, RETIRED_FILES};
use crate::reactive::Effects;
use anyhow::{Context, Result, bail};
use interprocess::local_socket::{
    GenericNamespaced, ListenerOptions, Stream, ToNsName, prelude::*,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

mod desktop;
pub use desktop::{Display, displays, dpi_awareness, is_packaged, set_startup, startup_enabled};
pub mod builtins;
pub mod playback_cache;
pub mod reactive;
pub mod shaders;
pub mod updater;

pub const PIPE_NAME: &str = "deskbloom_ipc";
pub const ALL_DISPLAYS: &str = "";
pub const RESUME_MESSAGE: &str = "Wallpaper playing";
const MAX_MESSAGE: u64 = 2 * 1024 * 1024;
/// Videos shipped with 0.1.21 only, without confirmed redistribution rights.
const REMOVED_BUNDLED_VIDEOS: [&str; 5] = [
    "dark-crusader-lords-of-the-fallen-ii.1920x1080.mp4",
    "gta-6-vice-city-sunset.3840x2160.mp4",
    "saber-and-subaru-brz.3840x2160.mp4",
    "saber-summer-drive.3840x2160.mp4",
    "subaru-awa-garage.3840x2160.mp4",
];
const STORE_PACKAGE_PREFIX: &str = "parthkalumali.deskbloom_";
const REMOVED_STARTER_WALLPAPERS: [&str; 8] = [
    "cyber_grid",
    "aurora_borealis",
    "rain_on_glass",
    "synthwave_drive",
    "starfield",
    "pixel-cat-neighbourhood",
    "painted-little-things",
    "windowlight",
];

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub enum Fps {
    #[default]
    Auto,
    Thirty,
    Sixty,
}

impl Fps {
    pub const ALL: [Self; 3] = [Self::Auto, Self::Thirty, Self::Sixty];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Thirty => "30 FPS",
            Self::Sixty => "60 FPS",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub enum Scaling {
    #[default]
    Fill,
    Fit,
    Stretch,
    Span,
}

impl Scaling {
    pub const ALL: [Self; 4] = [Self::Fill, Self::Fit, Self::Stretch, Self::Span];

    pub fn label(self) -> &'static str {
        match self {
            Self::Fill => "Fill",
            Self::Fit => "Fit",
            Self::Stretch => "Stretch",
            Self::Span => "Span",
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum Kind {
    Builtin,
    Wgsl,
    Hlsl,
    Mp4,
    Webm,
    Mkv,
}

impl Kind {
    pub fn from_path(path: &Path) -> Result<Self> {
        Ok(
            match path
                .extension()
                .and_then(|value| value.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase()
                .as_str()
            {
                "wgsl" => Self::Wgsl,
                "hlsl" => Self::Hlsl,
                "mp4" => Self::Mp4,
                "webm" => Self::Webm,
                "mkv" => Self::Mkv,
                _ => bail!("Choose an MP4, WebM, MKV, WGSL, or HLSL file."),
            },
        )
    }

    pub fn shader(self) -> bool {
        matches!(self, Self::Builtin | Self::Wgsl | Self::Hlsl)
    }

    pub fn video(self) -> bool {
        matches!(self, Self::Mp4 | Self::Webm | Self::Mkv)
    }

    pub fn builtin(self) -> bool {
        matches!(self, Self::Builtin)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Builtin => "Built-in",
            Self::Wgsl => "WGSL",
            Self::Hlsl => "HLSL",
            Self::Mp4 => "MP4",
            Self::Webm => "WebM",
            Self::Mkv => "MKV",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Wallpaper {
    pub id: String,
    pub title: String,
    pub kind: Kind,
    pub path: Option<PathBuf>,
    pub favorite: bool,
    pub width: u32,
    pub height: u32,
    pub fps: Option<f32>,
    pub thumbnail: Option<PathBuf>,
    /// Reactive settings, once the user has changed any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effects: Option<Effects>,
}

impl Wallpaper {
    pub fn resolution(&self) -> String {
        format!("{} × {}", self.width, self.height)
    }

    pub fn frame_rate(&self) -> String {
        self.fps
            .map_or_else(|| "Auto".into(), |fps| format!("{fps:.0} FPS"))
    }

    pub fn effects(&self) -> Effects {
        self.effects.unwrap_or_default()
    }

    /// What this wallpaper can react to. An imported shader is offered both
    /// inputs, since every shader receives them.
    pub fn inputs(&self) -> Inputs {
        match self.kind {
            Kind::Builtin => Builtin::find(&self.id).map_or_else(Inputs::default, |b| b.inputs),
            Kind::Wgsl | Kind::Hlsl => Inputs {
                mouse: true,
                audio: true,
                ..Inputs::default()
            },
            _ => Inputs::default(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct Config {
    pub library: Vec<Wallpaper>,
    pub current: String,
    pub assignments: BTreeMap<String, String>,
    pub paused: bool,
    pub muted: bool,
    pub volume: u8,
    pub fps: Fps,
    pub scaling: Scaling,
    /// Master switch for mouse and audio reactions on every wallpaper.
    pub interactive: bool,
    pub audio_reactive: bool,
    pub audio_gain: f32,
    pub shader_speed: f32,
    pub shader_color: [u8; 3],
    pub hotkey: bool,
    /// Hold the wallpaper while a fullscreen app is in the foreground.
    pub pause_fullscreen: bool,
    /// Hold the wallpaper while the device runs on battery.
    pub pause_battery: bool,
    /// Whether a release before 0.1.22 added its example shaders to the library.
    pub seeded_examples: bool,
    /// Built-in shaders already offered to this library, so that one the user
    /// removes is not added again.
    pub registered_builtins: Vec<String>,
    /// One-time message for the next Studio session.
    pub notice: Option<String>,
    /// Automatically check, download, and install verified GitHub updates on Studio launch.
    #[serde(default = "default_true")]
    pub auto_update: bool,
    /// Show snow in Studio. Windows' own animation setting still applies.
    pub winter_effects: bool,
}

fn default_true() -> bool {
    true
}

impl Default for Config {
    fn default() -> Self {
        Self {
            library: Vec::new(),
            current: String::new(),
            assignments: BTreeMap::new(),
            paused: false,
            muted: false,
            volume: 80,
            fps: Fps::Auto,
            scaling: Scaling::Fill,
            interactive: true,
            audio_reactive: false,
            audio_gain: 1.0,
            shader_speed: 1.0,
            shader_color: [255; 3],
            hotkey: true,
            pause_fullscreen: true,
            pause_battery: false,
            seeded_examples: false,
            registered_builtins: Vec::new(),
            notice: None,
            auto_update: true,
            winter_effects: true,
        }
    }
}

impl Config {
    pub fn wallpaper(&self, id: &str) -> Option<&Wallpaper> {
        self.library.iter().find(|item| item.id == id)
    }

    pub fn assigned(&self, monitor: &str) -> &str {
        if self.scaling != Scaling::Span {
            return self
                .assignments
                .get(monitor)
                .map_or(&self.current, String::as_str);
        }
        &self.current
    }

    /// Whether any connected display shows this wallpaper. With every display
    /// set on its own, `current` may be showing nowhere.
    pub fn showing(&self, id: &str, displays: &[Display]) -> bool {
        displays.iter().any(|d| self.assigned(&d.id) == id)
    }

    /// Whether this wallpaper may respond to the mouse and to system audio now.
    pub fn reactions(&self, item: &Wallpaper) -> (bool, bool) {
        let (inputs, effects) = (item.inputs(), item.effects());
        (
            self.interactive && inputs.mouse && effects.mouse,
            self.interactive && self.audio_reactive && inputs.audio && effects.audio,
        )
    }

    pub fn has_selection(&self, displays: &[Display]) -> bool {
        displays.iter().any(|d| !self.assigned(&d.id).is_empty())
    }

    /// Library items in the order "Next" should try them, ending with the current one.
    pub fn next_candidates(&self) -> impl Iterator<Item = &Wallpaper> {
        let start = self
            .library
            .iter()
            .position(|item| item.id == self.current)
            .map_or(0, |index| index + 1);
        self.library[start..].iter().chain(&self.library[..start])
    }

    pub fn load() -> Result<Self> {
        let path = config_path()?;
        let mut config = match File::open(&path) {
            Ok(file) => {
                let over_limit = file
                    .metadata()
                    .is_ok_and(|meta| meta.len() > 16 * 1024 * 1024);
                if over_limit {
                    let _ = fs::copy(&path, path.with_extension("json.corrupt"));
                    Self::default()
                } else {
                    match serde_json::from_reader(file) {
                        Ok(config) => config,
                        Err(_) => {
                            // A damaged settings file must never keep the daemon from
                            // starting; back it up and continue with defaults.
                            let _ = fs::copy(&path, path.with_extension("json.corrupt"));
                            Self::default()
                        }
                    }
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(error) => return Err(error).with_context(|| format!("Open {}", path.display())),
        };
        let sanitized = config.sanitize();
        let removed_starters = config.remove_starter_wallpapers();
        let removed_legacy_shaders = config.remove_legacy_seed_shaders();
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_path_buf));
        let migration = config.migrate_bundled(exe_dir.as_deref());
        let changed = sanitized || removed_starters || removed_legacy_shaders || migration.changed;
        if changed {
            config.save()?;
        }
        migration.delete_generated_files();
        Ok(config)
    }

    /// Normalize and validate persisted settings to guard against tampered or
    /// non-finite values without discarding offline external-drive items.
    fn sanitize(&mut self) -> bool {
        let mut changed = false;
        let clamped_volume = self.volume.min(100);
        if clamped_volume != self.volume {
            self.volume = clamped_volume;
            changed = true;
        }
        let clean_gain = if self.audio_gain.is_finite() {
            self.audio_gain.clamp(0.0, 3.0)
        } else {
            1.0
        };
        if (clean_gain - self.audio_gain).abs() > f32::EPSILON || !self.audio_gain.is_finite() {
            self.audio_gain = clean_gain;
            changed = true;
        }
        let clean_speed = if self.shader_speed.is_finite() {
            self.shader_speed.clamp(0.1, 3.0)
        } else {
            1.0
        };
        if (clean_speed - self.shader_speed).abs() > f32::EPSILON || !self.shader_speed.is_finite()
        {
            self.shader_speed = clean_speed;
            changed = true;
        }
        let before_lib = self.library.len();
        self.library.retain_mut(|item| {
            if !validate_safe_id(&item.id) {
                return false;
            }
            let trimmed: String = item.title.trim().chars().take(100).collect();
            if trimmed.is_empty() {
                return false;
            }
            if trimmed != item.title {
                item.title = trimmed;
                changed = true;
            }
            let valid_fps = item
                .fps
                .filter(|fps| fps.is_finite() && *fps > 0.0 && *fps <= 240.0);
            if valid_fps != item.fps {
                item.fps = valid_fps;
                changed = true;
            }
            if item.kind == Kind::Builtin {
                if item.path.is_some() {
                    item.path = None;
                    changed = true;
                }
            } else {
                let Some(path) = item.path.as_deref() else {
                    return false;
                };
                if !is_safe_syntactic_local_path(path)
                    || Kind::from_path(path).ok() != Some(item.kind)
                {
                    return false;
                }
            }
            let clean_effects = item.effects.map(Effects::sanitized);
            if clean_effects != item.effects {
                item.effects = clean_effects;
                changed = true;
            }
            if let Some(thumb) = item.thumbnail.as_deref()
                && validate_thumbnail_path(thumb).is_none()
            {
                item.thumbnail = None;
                changed = true;
            }
            true
        });
        if self.library.len() != before_lib {
            changed = true;
        }
        let before_assign = self.assignments.len();
        self.assignments.retain(|display, id| {
            !display.is_empty()
                && display.len() <= 128
                && !display.contains('\0')
                && validate_safe_id(id)
                && self.library.iter().any(|item| item.id == *id)
        });
        if self.assignments.len() != before_assign {
            changed = true;
        }
        if !self.current.is_empty()
            && (!validate_safe_id(&self.current)
                || !self.library.iter().any(|item| item.id == self.current))
        {
            self.current.clear();
            changed = true;
        }
        changed
    }

    fn remove_starter_wallpapers(&mut self) -> bool {
        let old_len = self.library.len();
        let old_current = self.current.clone();
        let old_assignments = self.assignments.len();
        self.library.retain(|item| {
            !(item.path.is_none() && REMOVED_STARTER_WALLPAPERS.contains(&item.id.as_str()))
        });
        self.assignments
            .retain(|_, id| self.library.iter().any(|item| item.id == *id));
        if !self.current.is_empty()
            && !self.library.iter().any(|item| item.id == self.current)
            && REMOVED_STARTER_WALLPAPERS.contains(&self.current.as_str())
        {
            self.current.clear();
        }
        old_len != self.library.len()
            || old_current != self.current
            || old_assignments != self.assignments.len()
    }

    fn remove_legacy_seed_shaders(&mut self) -> bool {
        const OLD_SHADERS: [&str; 3] = [
            "anime_multiverse.hlsl",
            "nebula_drift.hlsl",
            "synthwave_grid.hlsl",
        ];
        let Some(exe_dir) = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_path_buf))
        else {
            return false;
        };
        let examples = exe_dir.join("shaders").join("examples");
        let path_is_legacy = |path: &Path| {
            OLD_SHADERS.iter().any(|name| {
                path.to_string_lossy()
                    .eq_ignore_ascii_case(&examples.join(name).to_string_lossy())
            })
        };
        let before = self.library.len();
        self.library
            .retain(|item| !item.path.as_deref().is_some_and(path_is_legacy));
        let removed = before != self.library.len();
        if removed {
            self.assignments
                .retain(|_, id| self.library.iter().any(|item| item.id == *id));
            if !self.library.iter().any(|item| item.id == self.current) {
                self.current.clear();
            }
            self.seeded_examples = false;
        }
        removed
    }

    /// Drop the videos and shaders that earlier releases came with and this one
    /// does not, and register built-in shaders this library has not seen yet.
    fn migrate_bundled(&mut self, exe_dir: Option<&Path>) -> Migration {
        let mut migration = Migration::default();
        let gone = |item: &Wallpaper| match item.path.as_deref() {
            None => RETIRED.contains(&item.id.as_str()),
            Some(path) => {
                let listed = |folder: &str, names: &[&str]| {
                    bundled_name(path, folder, exe_dir)
                        .is_some_and(|name| names.contains(&name.as_str()))
                };
                listed("wallpapers", &REMOVED_BUNDLED_VIDEOS)
                    || listed("shaders\\examples", &RETIRED_FILES)
            }
        };
        (migration.removed, self.library) = std::mem::take(&mut self.library)
            .into_iter()
            .partition(gone);

        let existing_library = !self.library.is_empty() || !migration.removed.is_empty();
        let mut added = Vec::new();
        for builtin in &BUILTINS {
            if !self.registered_builtins.iter().any(|id| id == builtin.id) {
                self.registered_builtins.push(builtin.id.into());
                if self.wallpaper(builtin.id).is_none() {
                    added.push(builtin.wallpaper());
                }
                migration.changed = true;
            }
        }
        // New wallpapers go first, so a long library does not hide them.
        let new = added.len();
        self.library.splice(0..0, added);

        if !migration.removed.is_empty() {
            migration.changed = true;
            let removed = |id: &str| migration.removed.iter().any(|item| item.id == id);
            if removed(&self.current) || self.assignments.values().any(|id| removed(id)) {
                let fallback = BUILTINS
                    .iter()
                    .find(|b| self.wallpaper(b.id).is_some())
                    .unwrap_or(&BUILTINS[0]);
                if self.wallpaper(fallback.id).is_none() {
                    self.library.push(fallback.wallpaper());
                }
                for id in std::iter::once(&mut self.current).chain(self.assignments.values_mut()) {
                    if removed(id) {
                        fallback.id.clone_into(id);
                    }
                }
                self.notice = Some(format!(
                    "The wallpapers that came with earlier versions were removed in this update. {} is showing instead.",
                    fallback.title
                ));
            } else {
                self.notice = Some(
                    "The wallpapers that came with earlier versions were removed in this update."
                        .into(),
                );
            }
        }
        if existing_library && new > 0 {
            let news = format!("{new} new wallpapers that react to your mouse and music are here.");
            self.notice = Some(match self.notice.take() {
                Some(notice) => format!("{notice} {news}"),
                None => news,
            });
        }
        migration
    }

    pub fn save(&self) -> Result<()> {
        let directory = config_dir()?;
        fs::create_dir_all(&directory)?;
        let mut file = tempfile::NamedTempFile::new_in(&directory)?;
        serde_json::to_writer_pretty(&mut file, self)?;
        file.as_file().sync_all()?;
        file.persist(directory.join("config.json"))?;
        Ok(())
    }
}

#[derive(Default)]
struct Migration {
    changed: bool,
    removed: Vec<Wallpaper>,
}

impl Migration {
    /// Delete thumbnails and converted copies of what was removed. A copy's
    /// name cannot be traced back once its source is gone, so the whole cache
    /// is cleared; the daemon rebuilds copies of other videos when they play.
    fn delete_generated_files(&self) {
        for item in &self.removed {
            if let Some(path) = item.thumbnail.as_deref().and_then(validate_thumbnail_path) {
                let _ = fs::remove_file(path);
            }
        }
        if self.removed.iter().any(|item| item.kind.video()) {
            playback_cache::prune(Duration::ZERO);
        }
    }
}

/// Lowercase file name of `path` if it sits in `folder` of this install or of
/// any DeskBloom Store package version.
fn bundled_name(path: &Path, folder: &str, exe_dir: Option<&Path>) -> Option<String> {
    let path = regular_path(path).to_string_lossy().to_lowercase();
    let (directory, name) = path.rsplit_once('\\')?;
    let root = directory.strip_suffix(folder)?.strip_suffix('\\')?;
    let installed =
        exe_dir.is_some_and(|dir| regular_path(dir).to_string_lossy().to_lowercase() == root);
    let packaged = root
        .rsplit('\\')
        .next()
        .is_some_and(|package| package.starts_with(STORE_PACKAGE_PREFIX));
    (installed || packaged).then(|| name.to_owned())
}

pub fn config_dir() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("DESKBLOOM_CONFIG_DIR") {
        anyhow::ensure!(
            !path.is_empty() && !has_control_or_nul(&path),
            "Invalid DESKBLOOM_CONFIG_DIR"
        );
        return Ok(path.into());
    }
    Ok(
        PathBuf::from(std::env::var_os("APPDATA").context("APPDATA is unavailable")?)
            .join("DeskBloom"),
    )
}

pub fn config_path() -> Result<PathBuf> {
    Ok(config_dir()?.join("config.json"))
}

pub fn logs_dir() -> Result<PathBuf> {
    Ok(config_dir()?.join("logs"))
}

/// Append a bounded diagnostic log line (`<= 1 MiB` before `.old` rotation).
pub fn append_log(file_name: &str, level: &str, message: &str) {
    if file_name.is_empty() || file_name.contains(['\\', '/', ':', '\0']) {
        return;
    }
    let Ok(dir) = logs_dir() else {
        return;
    };
    if fs::create_dir_all(&dir).is_err() {
        return;
    }
    let path = dir.join(file_name);
    if fs::metadata(&path).is_ok_and(|meta| meta.len() > 1_000_000) {
        let _ = fs::rename(&path, dir.join(format!("{file_name}.old")));
    }
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let clean: String = message
        .chars()
        .map(|ch| if ch == '\r' || ch == '\n' { ' ' } else { ch })
        .take(2000)
        .collect();
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(file, "[{secs}] [{level}] {clean}");
    }
}

/// Redact Windows account names and `%USERPROFILE%` paths before sharing logs.
pub fn redact_user_paths(text: &str) -> String {
    let mut out = text.to_owned();
    if let Ok(profile) = std::env::var("USERPROFILE")
        && !profile.is_empty()
    {
        out = replace_ascii_case_insensitive(&out, &profile, "%USERPROFILE%");
    }
    if let Ok(username) = std::env::var("USERNAME")
        && username.len() >= 2
    {
        out = replace_ascii_case_insensitive(&out, &username, "<user>");
    }
    out
}

fn replace_ascii_case_insensitive(haystack: &str, needle: &str, replacement: &str) -> String {
    if needle.is_empty() || !needle.is_ascii() {
        return haystack.replace(needle, replacement);
    }
    let hay_bytes = haystack.as_bytes();
    let needle_bytes = needle.as_bytes();
    if hay_bytes.len() < needle_bytes.len() {
        return haystack.to_owned();
    }
    let mut result = String::with_capacity(haystack.len());
    let mut i = 0;
    while i <= hay_bytes.len() - needle_bytes.len() {
        if haystack.is_char_boundary(i)
            && haystack.is_char_boundary(i + needle_bytes.len())
            && hay_bytes[i..i + needle_bytes.len()].eq_ignore_ascii_case(needle_bytes)
        {
            result.push_str(replacement);
            i += needle_bytes.len();
        } else {
            let ch = haystack[i..].chars().next().unwrap();
            result.push(ch);
            i += ch.len_utf8();
        }
    }
    result.push_str(&haystack[i..]);
    result
}

fn read_windows_reg_string(subkey: &[u16], value_name: &[u16]) -> Option<String> {
    use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    use windows::core::PCWSTR;

    let mut size = 0u32;
    // SAFETY: Querying registry buffer size with null output pointer.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(subkey.as_ptr()),
            PCWSTR(value_name.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut size),
        )
    };
    if status.is_err() || size < 2 {
        return None;
    }
    let mut buf = vec![0u16; (size as usize).div_ceil(2)];
    // SAFETY: Buffer is sized to `size` bytes returned by RegGetValueW.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(subkey.as_ptr()),
            PCWSTR(value_name.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if status.is_err() {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let val = String::from_utf16_lossy(&buf[..len]).trim().to_owned();
    (!val.is_empty()).then_some(val)
}

fn read_windows_reg_dword(subkey: &[u16], value_name: &[u16]) -> Option<u32> {
    use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RegGetValueW};
    use windows::core::PCWSTR;

    let mut value = 0u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    // SAFETY: `value` is a valid 4-byte stack buffer matching RRF_RT_REG_DWORD.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(subkey.as_ptr()),
            PCWSTR(value_name.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut value as *mut u32).cast()),
            Some(&mut size),
        )
    };
    status.is_ok().then_some(value)
}

fn windows_version_summary() -> String {
    let subkey: Vec<u16> = "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\0"
        .encode_utf16()
        .collect();
    let product_name =
        read_windows_reg_string(&subkey, &"ProductName\0".encode_utf16().collect::<Vec<_>>())
            .unwrap_or_else(|| "Windows".to_owned());
    let display_ver = read_windows_reg_string(
        &subkey,
        &"DisplayVersion\0".encode_utf16().collect::<Vec<_>>(),
    );
    let build = read_windows_reg_string(
        &subkey,
        &"CurrentBuildNumber\0".encode_utf16().collect::<Vec<_>>(),
    )
    .or_else(|| {
        read_windows_reg_string(
            &subkey,
            &"CurrentBuild\0".encode_utf16().collect::<Vec<_>>(),
        )
    });
    let ubr = read_windows_reg_dword(&subkey, &"UBR\0".encode_utf16().collect::<Vec<_>>());
    let build_str = match (build, ubr) {
        (Some(b), Some(u)) => format!("build {b}.{u}"),
        (Some(b), None) => format!("build {b}"),
        _ => "unknown build".to_owned(),
    };
    match display_ver {
        Some(ver) => format!(
            "{product_name} {ver} ({build_str}, {})",
            std::env::consts::ARCH
        ),
        None => format!("{product_name} ({build_str}, {})", std::env::consts::ARCH),
    }
}

fn tail_log_lines(path: &Path, limit: usize) -> Vec<String> {
    let Ok(bytes) = fs::read(path) else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&bytes);
    let mut lines: Vec<String> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(redact_user_paths)
        .collect();
    if lines.len() > limit {
        lines.drain(0..lines.len() - limit);
    }
    lines
}

fn latest_setup_log() -> Option<(String, Vec<String>)> {
    let temp_dir = std::env::temp_dir();
    let entries = fs::read_dir(&temp_dir).ok()?;
    let newest = entries
        .filter_map(|entry| entry.ok())
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            name.starts_with("Setup Log ") && name.ends_with(".txt")
        })
        .filter_map(|entry| {
            let modified = entry.metadata().ok()?.modified().ok()?;
            Some((modified, entry.path()))
        })
        .max_by_key(|(modified, _)| *modified)?;
    let name = newest.1.file_name()?.to_string_lossy().into_owned();
    let lines = tail_log_lines(&newest.1, 15);
    (!lines.is_empty()).then_some((name, lines))
}

/// Build a privacy-safe diagnostic report (redacting usernames/paths and omitting library files)
/// ready to paste into a support message or GitHub issue.
pub fn build_support_report(version: &str, snapshot: Option<&Snapshot>) -> String {
    let mut out = String::new();
    out.push_str("DeskBloom Diagnostic Report\n");
    out.push_str("===========================\n");
    out.push_str(&format!(
        "App Version : v{version} (installed: {})\n",
        updater::is_installed_copy()
    ));
    out.push_str(&format!("OS          : {}\n", windows_version_summary()));

    if let Some(snap) = snapshot {
        let err = snap
            .telemetry
            .error
            .as_deref()
            .map(redact_user_paths)
            .unwrap_or_else(|| "none".to_owned());
        out.push_str(&format!(
            "Daemon      : {} (error: {err})\n",
            snap.telemetry.status
        ));
        out.push_str(&format!(
            "Settings    : fps={:?}, scaling={:?}, paused={}, audio_reactive={}, auto_update={}, startup={}, library_items={}\n",
            snap.config.fps,
            snap.config.scaling,
            snap.config.paused,
            snap.config.audio_reactive,
            snap.config.auto_update,
            snap.startup,
            snap.config.library.len()
        ));
        if snap.displays.is_empty() {
            out.push_str("Displays    : none reported\n");
        } else {
            let summary: Vec<String> = snap
                .displays
                .iter()
                .map(|d| {
                    format!(
                        "{}x{} @ {} DPI{}",
                        d.width,
                        d.height,
                        d.dpi,
                        if d.primary { " (primary)" } else { "" }
                    )
                })
                .collect();
            out.push_str(&format!("Displays    : {}\n", summary.join(", ")));
        }
    } else {
        out.push_str("Daemon      : not connected\n");
    }

    if let Ok(dir) = logs_dir() {
        for file_name in ["studio.log", "daemon.log"] {
            let lines = tail_log_lines(&dir.join(file_name), 25);
            out.push_str(&format!(
                "\n--- {file_name} (last {} lines) ---\n",
                lines.len()
            ));
            if lines.is_empty() {
                out.push_str("(empty)\n");
            } else {
                for line in lines {
                    out.push_str(&line);
                    out.push('\n');
                }
            }
        }
    }

    if let Some((name, lines)) = latest_setup_log() {
        out.push_str(&format!("\n--- {name} (last {} lines) ---\n", lines.len()));
        for line in lines {
            out.push_str(&line);
            out.push('\n');
        }
    }

    redact_user_paths(&out)
}

/// Strip Windows verbatim (`\\?\`) and verbatim UNC prefixes for clean paths.
pub fn regular_path(path: &Path) -> PathBuf {
    let units: Vec<_> = path.as_os_str().encode_wide().collect();
    const UNC: &[u16] = &[92, 92, 63, 92, 85, 78, 67, 92];
    const VERBATIM: &[u16] = &[92, 92, 63, 92];
    if let Some(rest) = units.strip_prefix(UNC) {
        let name: Vec<_> = [92, 92].into_iter().chain(rest.iter().copied()).collect();
        PathBuf::from(std::ffi::OsString::from_wide(&name))
    } else if let Some(rest) = units.strip_prefix(VERBATIM)
        && rest.get(1) == Some(&(b':' as u16))
    {
        PathBuf::from(std::ffi::OsString::from_wide(rest))
    } else {
        path.to_owned()
    }
}

pub fn validate_safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn has_control_or_nul(value: &std::ffi::OsStr) -> bool {
    value.encode_wide().any(|unit| unit < 0x20 || unit == 0x7F)
}

fn has_ads_colon(path: &Path) -> bool {
    let units: Vec<_> = path.as_os_str().encode_wide().collect();
    let skip = if units.len() >= 2
        && units[0] < 128
        && (units[0] as u8).is_ascii_alphabetic()
        && units[1] == u16::from(b':')
    {
        2
    } else {
        0
    };
    units[skip..].contains(&u16::from(b':'))
}

fn is_drive_rooted(path: &Path) -> bool {
    let units: Vec<_> = path.as_os_str().encode_wide().collect();
    units.len() >= 3
        && units[0] < 128
        && (units[0] as u8).is_ascii_alphabetic()
        && units[1] == u16::from(b':')
        && (units[2] == u16::from(b'\\') || units[2] == u16::from(b'/'))
}

fn is_safe_syntactic_local_path(path: &Path) -> bool {
    if path.as_os_str().is_empty() || has_control_or_nul(path.as_os_str()) {
        return false;
    }
    let clean = regular_path(path);
    if !is_drive_rooted(&clean) || has_ads_colon(&clean) {
        return false;
    }
    !clean
        .components()
        .any(|component| matches!(component, Component::ParentDir))
}

/// Canonicalize and validate that `path` points to a non-empty local regular
/// file (no UNC shares, Windows device namespaces, or Alternate Data Streams).
pub fn validate_local_file(path: &Path, max_bytes: Option<u64>) -> Result<PathBuf> {
    if path.as_os_str().is_empty() {
        bail!("File path is empty");
    }
    if has_control_or_nul(path.as_os_str()) {
        bail!("File path contains invalid control characters");
    }
    let units: Vec<_> = path.as_os_str().encode_wide().collect();
    const DEVICE: &[u16] = &[92, 92, 46, 92];
    const VERBATIM_UNC: &[u16] = &[92, 92, 63, 92, 85, 78, 67, 92];
    const DOUBLE_SLASH: &[u16] = &[92, 92];
    if units.starts_with(DEVICE)
        || units.starts_with(VERBATIM_UNC)
        || units.starts_with(DOUBLE_SLASH) && !units.starts_with(&[92, 92, 63, 92])
    {
        bail!("Network and device paths are not supported");
    }
    let stripped_input = regular_path(path);
    if has_ads_colon(&stripped_input) {
        bail!("Alternate data streams are not allowed");
    }
    let canonical = fs::canonicalize(path)
        .with_context(|| format!("The file is unavailable: {}", path.display()))?;
    let canon_units: Vec<_> = canonical.as_os_str().encode_wide().collect();
    if canon_units.starts_with(VERBATIM_UNC) {
        bail!("Network (UNC) paths are not supported");
    }
    let clean = regular_path(&canonical);
    if !is_drive_rooted(&clean) || has_ads_colon(&clean) {
        bail!("Only local drive file paths are supported");
    }
    let meta = fs::metadata(&clean)?;
    if !meta.is_file() {
        bail!("The selected path is not a regular file");
    }
    if meta.len() == 0 {
        bail!("The file is empty");
    }
    if let Some(limit) = max_bytes
        && meta.len() > limit
    {
        bail!("File exceeds the maximum allowed size of {limit} bytes");
    }
    Ok(clean)
}

/// Validate that a thumbnail path stays strictly inside `<config_dir>/thumbnails`.
pub fn validate_thumbnail_path(path: &Path) -> Option<PathBuf> {
    if path.as_os_str().is_empty() || has_control_or_nul(path.as_os_str()) {
        return None;
    }
    let thumb_dir = config_dir().ok()?.join("thumbnails");
    let file_name = path.file_name()?;
    let ext = path.extension().and_then(|e| e.to_str())?;
    if !ext.eq_ignore_ascii_case("png") {
        return None;
    }
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return None;
    }
    let candidate = thumb_dir.join(file_name);
    if path != candidate {
        return None;
    }
    if candidate.exists() {
        let canon_dir = fs::canonicalize(&thumb_dir).ok()?;
        let canon_file = fs::canonicalize(&candidate).ok()?;
        if canon_file.parent()? != canon_dir.as_path() || !fs::metadata(&canon_file).ok()?.is_file()
        {
            return None;
        }
    }
    Some(candidate)
}

/// Resolve a trusted Windows executable inside `%SystemRoot%\System32` or `%SystemRoot%`.
pub fn system_executable(name: &str) -> Result<PathBuf> {
    if name.is_empty() || name.contains(['\\', '/', ':', '\0']) || name == "." || name == ".." {
        bail!("Invalid system executable name");
    }
    let root = std::env::var_os("SystemRoot").context("SystemRoot is unavailable")?;
    let root_path = PathBuf::from(&root);
    if !root_path.is_dir() {
        bail!("SystemRoot directory is invalid");
    }
    for candidate in [root_path.join("System32").join(name), root_path.join(name)] {
        if let Ok(validated) = validate_local_file(&candidate, None) {
            return Ok(validated);
        }
    }
    bail!("Windows system executable {name} is unavailable")
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Telemetry {
    pub cpu: Option<f64>,
    pub gpu: Option<f64>,
    pub vram_mb: Option<f64>,
    pub ram_mb: Option<f64>,
    pub audio: [f32; 4],
    pub status: String,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Snapshot {
    pub config: Config,
    pub displays: Vec<Display>,
    pub telemetry: Telemetry,
    pub startup: bool,
    /// Version of the engine that answered; empty before 0.1.25.
    #[serde(default)]
    pub engine: String,
}

impl Snapshot {
    /// An engine left running from an older version drops commands it does not
    /// know, so newer settings such as the winter effects would do nothing.
    pub fn engine_is_older(&self) -> bool {
        updater::is_older(&self.engine)
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub enum Command {
    Status,
    Apply { id: String, display: String },
    Import(Vec<PathBuf>),
    Rename { id: String, title: String },
    Favorite(String),
    Remove(String),
    Pause(bool),
    Next,
    SetVolume(u8),
    SetMuted(bool),
    SetFps(Fps),
    SetScaling(Scaling),
    SetEffects { id: String, effects: Effects },
    SetInteractive(bool),
    SetAudio(bool),
    SetAudioGain(f32),
    SetShaderSpeed(f32),
    SetShaderColor([u8; 3]),
    SetStartup(bool),
    SetHotkey(bool),
    SetFullscreenPause(bool),
    SetBatteryPause(bool),
    SetAutoUpdate(bool),
    SetWinterEffects(bool),
    DismissNotice,
    ClearAssignment(String),
    Exit,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Reply {
    pub snapshot: Snapshot,
    pub message: Option<String>,
    pub error: Option<String>,
}

fn pipe_name() -> Result<String> {
    let name = std::env::var("DESKBLOOM_PIPE_NAME").unwrap_or_else(|_| PIPE_NAME.to_string());
    if name.is_empty()
        || name.len() > 64
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.')
        || name.contains("..")
    {
        bail!("Invalid DESKBLOOM_PIPE_NAME");
    }
    Ok(name)
}

/// Name of the lock that keeps one engine ("Daemon") or one Studio running for
/// each pipe, so a test copy with its own pipe can run beside the installed app.
pub fn lock_name(app: &str) -> Result<String> {
    let pipe = pipe_name()?;
    Ok(if pipe == PIPE_NAME {
        format!("Local\\DeskBloom{app}")
    } else {
        format!("Local\\DeskBloom{app}-{pipe}")
    })
}

pub fn listen() -> Result<interprocess::local_socket::Listener> {
    Ok(ListenerOptions::new()
        .name(pipe_name()?.to_ns_name::<GenericNamespaced>()?)
        .create_sync()?)
}

pub fn send(command: &Command) -> Result<Reply> {
    let name = pipe_name()?.to_ns_name::<GenericNamespaced>()?;
    let deadline = Instant::now() + Duration::from_millis(1500);
    let stream = loop {
        match Stream::connect(name.clone()) {
            Ok(stream) => break stream,
            Err(error)
                if (error.raw_os_error() == Some(231)
                    || error.kind() == std::io::ErrorKind::WouldBlock)
                    && Instant::now() < deadline =>
            {
                thread::sleep(Duration::from_millis(50));
            }
            Err(error) => return Err(error.into()),
        }
    };
    write_message(&stream, command)?;
    read_message(&stream)
}

pub fn read_message<T: DeserializeOwned>(stream: &Stream) -> Result<T> {
    let mut line = Vec::new();
    BufReader::new(stream.take(MAX_MESSAGE)).read_until(b'\n', &mut line)?;
    if line.last() != Some(&b'\n') {
        bail!("Incomplete or oversized IPC message");
    }
    Ok(serde_json::from_slice(&line)?)
}

pub fn write_message<T: Serialize>(mut stream: &Stream, message: &T) -> Result<()> {
    let mut data = serde_json::to_vec(message)?;
    if data.len() as u64 >= MAX_MESSAGE {
        bail!("IPC message exceeds the size limit");
    }
    data.push(b'\n');
    stream.write_all(&data)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn safe_id_and_regular_path() {
        assert!(validate_safe_id("wall-123_abc"));
        assert!(!validate_safe_id(""));
        assert!(!validate_safe_id("../evil"));
        assert!(!validate_safe_id("a/b"));
        assert!(!validate_safe_id("a\\b"));
        assert_eq!(
            regular_path(Path::new(r"\\?\C:\Wallpapers\a.mp4")),
            PathBuf::from(r"C:\Wallpapers\a.mp4")
        );
    }

    #[test]
    fn validate_local_file_rejects_device_unc_and_ads() {
        assert!(validate_local_file(Path::new(""), None).is_err());
        assert!(validate_local_file(Path::new(r"\\.\NUL"), None).is_err());
        assert!(validate_local_file(Path::new(r"\\server\share\a.mp4"), None).is_err());
        assert!(validate_local_file(Path::new(r"C:\test.mp4:stream"), None).is_err());

        let mut tmp = tempfile::NamedTempFile::new().unwrap();
        writeln!(tmp, "hello").unwrap();
        let ok = validate_local_file(tmp.path(), Some(1024)).unwrap();
        assert!(ok.is_file());
        assert!(validate_local_file(tmp.path(), Some(1)).is_err());
    }

    #[test]
    fn replies_from_older_engines_are_recognised() {
        let mut reply = serde_json::to_value(Snapshot::default()).unwrap();
        reply.as_object_mut().unwrap().remove("engine");
        let mut snapshot: Snapshot = serde_json::from_value(reply).unwrap();
        assert!(snapshot.engine_is_older());
        for (engine, older) in [("0.1.9", true), ("99.0.0", false), ("newer?", false)] {
            snapshot.engine = engine.to_owned();
            assert_eq!(snapshot.engine_is_older(), older, "{engine}");
        }
        snapshot.engine = updater::CURRENT_VERSION.to_owned();
        assert!(!snapshot.engine_is_older());
    }

    #[test]
    fn winter_effects_are_on_for_older_settings_and_stay_off_once_chosen() {
        let mut config: Config = serde_json::from_str(r#"{"volume":35}"#).unwrap();
        assert!(config.winter_effects && config.volume == 35);
        config.winter_effects = false;
        let saved = serde_json::to_string(&config).unwrap();
        assert!(
            !serde_json::from_str::<Config>(&saved)
                .unwrap()
                .winter_effects
        );
    }

    #[test]
    fn config_sanitize_clamps_nan_and_drops_bad_items() {
        let mut config = Config {
            volume: 250,
            audio_gain: f32::NAN,
            shader_speed: f32::INFINITY,
            current: "../bad".into(),
            library: vec![
                Wallpaper {
                    id: "../bad".into(),
                    title: "bad".into(),
                    kind: Kind::Wgsl,
                    path: Some(PathBuf::from(r"C:\good.wgsl")),
                    favorite: false,
                    width: 1920,
                    height: 1080,
                    fps: None,
                    thumbnail: None,
                    effects: None,
                },
                Wallpaper {
                    id: "good-1".into(),
                    title: "  Valid  ".into(),
                    kind: Kind::Wgsl,
                    path: Some(PathBuf::from(r"C:\good.wgsl")),
                    favorite: true,
                    width: 1920,
                    height: 1080,
                    fps: Some(f32::NAN),
                    thumbnail: Some(PathBuf::from(r"C:\Windows\System32\evil.png")),
                    effects: None,
                },
            ],
            ..Default::default()
        };
        assert!(config.sanitize());
        assert_eq!(config.volume, 100);
        assert_eq!(config.audio_gain, 1.0);
        assert_eq!(config.shader_speed, 1.0);
        assert!(config.current.is_empty());
        assert_eq!(config.library.len(), 1);
        assert_eq!(config.library[0].title, "Valid");
        assert_eq!(config.library[0].fps, None);
        assert_eq!(config.library[0].thumbnail, None);
    }

    fn library_item(id: &str, kind: Kind, path: &str) -> Wallpaper {
        Wallpaper {
            id: id.into(),
            title: format!("Title {id}"),
            kind,
            path: Some(PathBuf::from(path)),
            favorite: true,
            width: 3840,
            height: 2160,
            fps: None,
            thumbnail: None,
            effects: None,
        }
    }

    #[test]
    fn migration_moves_bundled_items_out_of_the_install_folder() {
        const EXE_DIR: &str = r"C:\Users\p\AppData\Local\Programs\DeskBloom";
        const OLD_STORE: &str =
            r"C:\Program Files\WindowsApps\ParthKalumali.DeskBloom_0.1.21.0_x64__abc";
        for root in [EXE_DIR, OLD_STORE] {
            let mut config = Config {
                seeded_examples: true,
                current: "gta".into(),
                library: vec![
                    library_item(
                        "gta",
                        Kind::Mp4,
                        &format!(r"{root}\wallpapers\GTA-6-vice-city-sunset.3840x2160.mp4"),
                    ),
                    library_item(
                        "orbit",
                        Kind::Hlsl,
                        &format!(r"{root}\shaders\examples\orbit_garden.hlsl"),
                    ),
                    library_item(
                        "own-copy",
                        Kind::Mp4,
                        r"D:\wallpapers\gta-6-vice-city-sunset.3840x2160.mp4",
                    ),
                    library_item(
                        "own-file",
                        Kind::Mp4,
                        &format!(r"{root}\wallpapers\mine.mp4"),
                    ),
                ],
                ..Default::default()
            };
            for (display, id) in [("a", "gta"), ("b", "orbit"), ("c", "own-copy")] {
                config.assignments.insert(display.into(), id.into());
            }
            let migration = config.migrate_bundled(Some(Path::new(EXE_DIR)));
            assert!(migration.changed);
            assert_eq!(migration.removed.len(), 2);

            let ids: Vec<_> = config.library.iter().map(|item| item.id.as_str()).collect();
            assert_eq!(
                ids,
                [
                    "deskbloom-quiet-valley",
                    "deskbloom-resonance",
                    "deskbloom-emberfield",
                    "deskbloom-polar-veil",
                    "deskbloom-neon-current",
                    "deskbloom-block-grid",
                    "deskbloom-glass-circle",
                    "own-copy",
                    "own-file"
                ]
            );
            assert_eq!(config.current, "deskbloom-quiet-valley");
            assert_eq!(config.assignments["a"], "deskbloom-quiet-valley");
            assert_eq!(config.assignments["b"], "deskbloom-quiet-valley");
            assert_eq!(config.assignments["c"], "own-copy");
            assert!(config.notice.is_some());

            assert!(!config.sanitize());
            assert!(!config.migrate_bundled(Some(Path::new(EXE_DIR))).changed);
        }
    }

    #[test]
    fn migration_shows_a_new_builtin_when_a_removed_video_was_showing() {
        let mut config = Config {
            seeded_examples: true,
            current: "video".into(),
            library: vec![library_item(
                "video",
                Kind::Mp4,
                r"C:\App\wallpapers\subaru-awa-garage.3840x2160.mp4",
            )],
            ..Default::default()
        };
        config.migrate_bundled(Some(Path::new(r"C:\App")));
        assert_eq!(config.current, "deskbloom-quiet-valley");
        assert_eq!(config.library.len(), BUILTINS.len());
    }

    #[test]
    fn builtins_register_once_and_stay_removed() {
        let mut config = Config::default();
        assert!(config.migrate_bundled(None).changed);
        assert_eq!(config.library.len(), BUILTINS.len());
        assert!(config.notice.is_none() && config.current.is_empty());
        config.library.remove(0);
        assert!(!config.sanitize());
        assert!(!config.migrate_bundled(None).changed);
        assert_eq!(config.library.len(), BUILTINS.len() - 1);
        for builtin in &BUILTINS {
            assert!(validate_safe_id(builtin.id));
            assert!(!REMOVED_STARTER_WALLPAPERS.contains(&builtin.id));
            assert!(!RETIRED.contains(&builtin.id));
        }
    }

    #[test]
    fn retired_builtins_leave_a_library_that_had_them() {
        let mut config = Config {
            library: vec![
                Wallpaper {
                    id: "deskbloom-velvet-aurora".into(),
                    ..BUILTINS[0].wallpaper()
                },
                BUILTINS[1].wallpaper(),
            ],
            registered_builtins: ["deskbloom-velvet-aurora", BUILTINS[0].id, BUILTINS[1].id]
                .map(String::from)
                .to_vec(),
            current: "deskbloom-velvet-aurora".into(),
            ..Default::default()
        };
        assert!(config.migrate_bundled(None).changed);
        // The user removed the first one, so another of theirs takes over.
        assert_eq!(config.current, BUILTINS[1].id);
        assert!(config.wallpaper(BUILTINS[0].id).is_none());
        assert_eq!(config.library.len(), BUILTINS.len() - 1);
        assert!(config.notice.is_some());
    }

    #[test]
    fn reactions_need_the_wallpaper_and_the_global_switch() {
        let mut config = Config::default();
        let mut item = Builtin::find("deskbloom-resonance").unwrap().wallpaper();
        assert_eq!(config.reactions(&item), (true, false));
        config.audio_reactive = true;
        assert_eq!(config.reactions(&item), (true, true));
        item.effects = Some(Effects {
            mouse: false,
            ..Effects::default()
        });
        assert_eq!(config.reactions(&item), (false, true));
        config.interactive = false;
        assert_eq!(config.reactions(&item), (false, false));
        // Settings saved before these options existed still load.
        let old: Wallpaper = serde_json::from_str(
            r#"{"id":"a","title":"A","kind":"Wgsl","path":null,"favorite":false,"width":1,"height":1,"fps":null,"thumbnail":null}"#,
        )
        .unwrap();
        assert!(old.effects.is_none() && old.effects().mouse);
    }

    #[test]
    fn next_visits_every_other_wallpaper_first() {
        let order = |config: &Config| -> Vec<String> {
            config
                .next_candidates()
                .map(|item| item.id.clone())
                .collect()
        };
        let mut config = Config::default();
        assert!(order(&config).is_empty());
        config.library = ["a", "b", "c"]
            .map(|id| library_item(id, Kind::Mp4, r"C:\a.mp4"))
            .into();
        assert_eq!(order(&config), ["a", "b", "c"]);
        config.current = "b".into();
        assert_eq!(order(&config), ["c", "a", "b"]);
        config.current = "c".into();
        assert_eq!(order(&config), ["a", "b", "c"]);
    }

    #[test]
    fn hlsl_validation_blocks_includes_and_nulls() {
        assert!(
            shaders::validate_hlsl_source("float4 fs_main() : SV_Target { return 0; }").is_ok()
        );
        assert!(shaders::validate_hlsl_source("  #include \"C:/secret.txt\"").is_err());
        assert!(shaders::validate_hlsl_source("float4 x;\0").is_err());
        assert!(shaders::validate_hlsl_source("   ").is_err());
    }

    #[test]
    fn config_defaults_and_config_path() {
        let cfg = Config::default();
        assert!(!cfg.seeded_examples);
        let parsed: Config = serde_json::from_str("{}").unwrap();
        assert!(!parsed.seeded_examples);
        let path = config_path().unwrap();
        assert_eq!(
            path.file_name().and_then(|n| n.to_str()),
            Some("config.json")
        );
    }

    #[test]
    fn find_precompiled_spirv_validates_sibling_spv() {
        let dir = tempfile::tempdir().unwrap();
        let hlsl = dir.path().join("example.hlsl");
        fs::write(&hlsl, "float4 fs_main() : SV_Target { return 0; }").unwrap();
        assert!(shaders::find_precompiled_spirv(&hlsl).is_none());

        let spv = dir.path().join("example.spv");
        // Too short (< 20 bytes)
        fs::write(&spv, &0x0723_0203u32.to_le_bytes()).unwrap();
        assert!(shaders::find_precompiled_spirv(&hlsl).is_none());

        // Wrong magic
        let mut bad_magic = vec![0u8; 20];
        bad_magic[..4].copy_from_slice(&0x1234_5678u32.to_le_bytes());
        fs::write(&spv, &bad_magic).unwrap();
        assert!(shaders::find_precompiled_spirv(&hlsl).is_none());

        // Unaligned length
        let mut unaligned = vec![0u8; 21];
        unaligned[..4].copy_from_slice(&0x0723_0203u32.to_le_bytes());
        fs::write(&spv, &unaligned).unwrap();
        assert!(shaders::find_precompiled_spirv(&hlsl).is_none());

        // Valid 20-byte SPIR-V header
        let mut valid = vec![0u8; 20];
        valid[..4].copy_from_slice(&0x0723_0203u32.to_le_bytes());
        valid[4..8].copy_from_slice(&0x0001_0000u32.to_le_bytes());
        fs::write(&spv, &valid).unwrap();
        let words = shaders::find_precompiled_spirv(&hlsl).unwrap();
        assert_eq!(words.len(), 5);
        assert_eq!(words[0], 0x0723_0203);
        assert_eq!(words[1], 0x0001_0000);
    }

    #[test]
    fn support_report_redacts_username_and_userprofile() {
        let mut snap = Snapshot::default();
        snap.config.library.push(Wallpaper {
            id: "secret-id".into(),
            title: "MyPrivateVideoTitle".into(),
            kind: Kind::Mp4,
            path: Some(PathBuf::from("C:\\SecretFolder\\PrivateMovie.mp4")),
            favorite: false,
            width: 1920,
            height: 1080,
            fps: Some(60.0),
            thumbnail: None,
            effects: None,
        });
        snap.telemetry.status = "Wallpaper playing".into();
        let report = build_support_report("0.1.3", Some(&snap));
        assert!(report.contains("App Version : v0.1.3"));
        assert!(!report.contains("MyPrivateVideoTitle"));
        assert!(!report.contains("PrivateMovie.mp4"));
        if let Ok(user) = std::env::var("USERNAME")
            && user.len() >= 2
        {
            assert!(!report.to_lowercase().contains(&user.to_lowercase()));
        }
    }
}
