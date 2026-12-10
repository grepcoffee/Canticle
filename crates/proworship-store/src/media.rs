//! Task #15: the Media drawer tab's data - a filesystem scan, not a JSON catalog (unlike
//! Shows/Overlays/Templates). The real app has no single canonical media file either; it
//! scans whatever folders the user has configured (`settings.json`'s `mediaFolders`) plus
//! defaults, classifying by extension. Extension lists ported verbatim from the real
//! `src/frontend/values/extensions.ts`.

use std::path::{Path, PathBuf};

pub const VIDEO_EXTENSIONS: &[&str] = &[
    "mp4", "webm", "ogv", "mov", "m4v", "3gp", "3g2", "avi", "mkv", "flv", "mpeg", "mpg", "wmv",
];
pub const IMAGE_EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "png", "gif", "bmp", "svg", "webp", "tiff", "tif", "jfif", "avif", "heic",
];
pub const AUDIO_EXTENSIONS: &[&str] = &[
    "mp3", "wav", "ogg", "aac", "m4a", "flac", "wma", "opus", "aiff", "aif", "weba", "mid",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    Image,
    Video,
    Audio,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MediaEntry {
    pub name: String,
    pub path: PathBuf,
    pub kind: MediaKind,
}

fn classify(extension: &str) -> Option<MediaKind> {
    let ext = extension.to_ascii_lowercase();
    if VIDEO_EXTENSIONS.contains(&ext.as_str()) {
        Some(MediaKind::Video)
    } else if IMAGE_EXTENSIONS.contains(&ext.as_str()) {
        Some(MediaKind::Image)
    } else if AUDIO_EXTENSIONS.contains(&ext.as_str()) {
        Some(MediaKind::Audio)
    } else {
        None
    }
}

/// Scans `dir` for real media files, descending up to `max_depth` levels (the real app's
/// own folders tend to be shallow; this also keeps a misconfigured path - e.g. pointed at
/// a huge unrelated tree - from turning into an unbounded filesystem walk). Hidden
/// files/directories (leading `.`) are skipped. Returns entries sorted by name.
pub fn scan_media_folder(dir: &Path, max_depth: u32) -> Vec<MediaEntry> {
    let mut out = Vec::new();
    scan_recursive(dir, 0, max_depth, &mut out);
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

fn scan_recursive(dir: &Path, depth: u32, max_depth: u32, out: &mut Vec<MediaEntry>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }

        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            if depth < max_depth {
                scan_recursive(&path, depth + 1, max_depth, out);
            }
            continue;
        }

        if let Some(kind) = path.extension().and_then(|e| e.to_str()).and_then(classify) {
            out.push(MediaEntry { name, path, kind });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(dir: &Path, name: &str) {
        std::fs::write(dir.join(name), b"x").unwrap();
    }

    #[test]
    fn classifies_by_extension_and_skips_unknown_files() {
        let dir = std::env::temp_dir().join("proworship-store-media-test-flat");
        std::fs::create_dir_all(&dir).unwrap();
        touch(&dir, "photo.jpg");
        touch(&dir, "clip.mp4");
        touch(&dir, "song.mp3");
        touch(&dir, "notes.txt");
        touch(&dir, ".hidden.jpg");

        let found = scan_media_folder(&dir, 0);
        assert_eq!(
            found.len(),
            3,
            "txt and hidden files must be excluded: {found:?}"
        );
        assert!(found
            .iter()
            .any(|e| e.name == "photo.jpg" && e.kind == MediaKind::Image));
        assert!(found
            .iter()
            .any(|e| e.name == "clip.mp4" && e.kind == MediaKind::Video));
        assert!(found
            .iter()
            .any(|e| e.name == "song.mp3" && e.kind == MediaKind::Audio));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn depth_limit_stops_descending_into_subfolders() {
        let dir = std::env::temp_dir().join("proworship-store-media-test-nested");
        let nested = dir.join("sub").join("deeper");
        std::fs::create_dir_all(&nested).unwrap();
        touch(&dir, "top.png");
        touch(&dir.join("sub"), "one_level.png");
        touch(&nested, "two_levels.png");

        assert_eq!(scan_media_folder(&dir, 0).len(), 1);
        assert_eq!(scan_media_folder(&dir, 1).len(), 2);
        assert_eq!(scan_media_folder(&dir, 2).len(), 3);

        std::fs::remove_dir_all(&dir).ok();
    }
}
