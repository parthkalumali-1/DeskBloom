use crate::config_dir;
use std::{
    collections::hash_map::DefaultHasher,
    fs,
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
    time::{Duration, UNIX_EPOCH},
};

/// How long a converted copy that no wallpaper plays any more is kept.
pub const KEEP_UNUSED: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// A conversion never takes this long, so an older partial file was cut off.
const KEEP_PARTIAL: Duration = Duration::from_secs(24 * 60 * 60);

/// Record that a copy is in use, so that `prune` keeps it.
pub fn touch(copy: &Path) {
    if let Ok(file) = fs::OpenOptions::new().write(true).open(copy) {
        let _ = file.set_modified(std::time::SystemTime::now());
    }
}

/// Delete converted copies that were last used longer than `unused` ago. The
/// daemon converts a video again if it is played after that.
pub fn prune(unused: Duration) {
    if let Ok(directory) = config_dir() {
        prune_in(&directory.join("playback-cache"), unused);
    }
}

fn prune_in(directory: &Path, unused: Duration) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for path in entries.flatten().map(|entry| entry.path()) {
        if path.extension().is_none_or(|ext| ext != "mp4") {
            continue;
        }
        let partial = path
            .file_name()
            .is_some_and(|name| name.to_string_lossy().contains(".partial-"));
        let keep = if partial {
            unused.min(KEEP_PARTIAL)
        } else {
            unused
        };
        let age = fs::metadata(&path)
            .and_then(|metadata| metadata.modified())
            .map(|modified| modified.elapsed().unwrap_or_default());
        if age.is_ok_and(|age| age >= keep) {
            let _ = fs::remove_file(path);
        }
    }
}

pub fn proxy_path(
    source: &Path,
    [source_width, source_height]: [u32; 2],
    [target_width, target_height]: [u32; 2],
) -> Option<(PathBuf, u32, u32)> {
    if source_width == 0
        || source_height == 0
        || target_width == 0
        || target_height == 0
        || (source_width <= target_width && source_height <= target_height)
    {
        return None;
    }

    let metadata = fs::metadata(source).ok()?;
    if !metadata.is_file() {
        return None;
    }
    let modified = metadata
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_nanos();
    let (width, height) = fit_dimensions(source_width, source_height, target_width, target_height);
    if width < 2 || height < 2 {
        return None;
    }

    let mut hasher = DefaultHasher::new();
    source.hash(&mut hasher);
    metadata.len().hash(&mut hasher);
    modified.hash(&mut hasher);
    width.hash(&mut hasher);
    height.hash(&mut hasher);
    let key = hasher.finish();
    let directory = config_dir().ok()?.join("playback-cache");
    let cache = directory.join(format!("{key:016x}-{width}x{height}.mp4"));
    Some((cache, width, height))
}

fn fit_dimensions(
    source_width: u32,
    source_height: u32,
    target_width: u32,
    target_height: u32,
) -> (u32, u32) {
    let scale = (target_width as f64 / source_width as f64)
        .min(target_height as f64 / source_height as f64)
        .min(1.0);
    let width = ((source_width as f64 * scale).floor() as u32) & !1;
    let height = ((source_height as f64 * scale).floor() as u32) & !1;
    (width, height)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::SystemTime;

    #[test]
    fn prune_deletes_only_old_copies() {
        let folder = tempfile::tempdir().unwrap();
        let day = Duration::from_secs(24 * 60 * 60);
        let add = |name: &str, age: Duration| {
            let path = folder.path().join(name);
            fs::write(&path, "copy").unwrap();
            let file = fs::OpenOptions::new().write(true).open(&path).unwrap();
            file.set_modified(SystemTime::now() - age).unwrap();
            path
        };
        let recent = add("0a-2x2.mp4", day);
        let old = add("0b-2x2.mp4", day * 31);
        let played = add("0c-2x2.mp4", day * 31);
        let running = add("0d-2x2.partial-1-1.mp4", Duration::ZERO);
        let cut_off = add("0e-2x2.partial-1-1.mp4", day * 2);
        let other = add("notes.txt", day * 99);
        touch(&played);

        prune_in(folder.path(), KEEP_UNUSED);
        assert!(recent.exists() && played.exists() && running.exists() && other.exists());
        assert!(!old.exists() && !cut_off.exists());

        prune_in(folder.path(), Duration::ZERO);
        assert!(!recent.exists() && !played.exists() && other.exists());
    }
}
