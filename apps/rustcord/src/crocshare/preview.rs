//! Adaptive previews for verified local files: classification, cached bounded
//! code text, and a single streaming native video preview shared by cards.

use crate::audio::AudioPlayer;
use crate::video_player::VideoPlayer;
use eframe::egui;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::UNIX_EPOCH;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviewKind {
    Image,
    Audio,
    Video,
    Code,
    File,
}

fn extension(name: &str) -> String {
    Path::new(name).extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase()
}

/// Extension-based first pass. Decoding itself still validates the bytes, so a
/// renamed file degrades to the ordinary card instead of being trusted.
pub fn classify(name: &str, path: Option<&Path>) -> PreviewKind {
    if path.is_some_and(|p| p.is_dir()) {
        return PreviewKind::File;
    }
    match extension(name).as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" => PreviewKind::Image,
        "mp3" | "wav" | "ogg" | "flac" | "m4a" | "aac" | "opus" => PreviewKind::Audio,
        "mp4" | "m4v" | "mov" | "webm" | "mkv" | "avi" | "wmv" => PreviewKind::Video,
        "rs" | "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "json" | "toml" | "yaml" | "yml" | "xml" | "html" | "htm" | "css" | "scss" | "py" | "pyw" | "go" | "c" | "h" | "cc" | "cpp" | "hpp" | "cs" | "java" | "kt" | "kts" | "swift" | "rb" | "php" | "sh" | "bash" | "zsh" | "fish" | "ps1" | "cmd" | "bat" | "sql" | "md"
        | "markdown" | "txt" | "log" | "ini" | "cfg" | "conf" | "dockerfile" | "makefile" | "cmake" | "gradle" | "groovy" | "lua" | "dart" | "ex" | "exs" | "scala" | "r" | "vue" | "svelte" | "graphql" | "gql" | "proto" | "csv" | "tsv" => PreviewKind::Code,
        _ => match name.to_ascii_lowercase().as_str() {
            "dockerfile" | "makefile" | "cmakelists.txt" | ".gitignore" | ".editorconfig" | "cargo.lock" => PreviewKind::Code,
            _ => PreviewKind::File,
        },
    }
}

#[derive(Clone)]
pub struct CodePreview {
    pub text: String,
    pub total_bytes: u64,
    pub truncated: bool,
}

const MAX_CODE_BYTES: usize = 256 * 1024;
type CodeCache = Mutex<HashMap<PathBuf, (u64, u64, Option<CodePreview>)>>;

/// Reads at most 256 KiB of UTF-8 text, cached by path, size and mtime.
/// Binary data, invalid encodings and oversized files degrade safely.
pub fn code_preview(path: &Path) -> Option<CodePreview> {
    static CACHE: OnceLock<CodeCache> = OnceLock::new();
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let mtime = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_nanos() as u64;
    let key = (meta.len(), mtime);
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some((len, modified, value)) = cache.lock().ok()?.get(path) {
        if (*len, *modified) == key {
            return value.clone();
        }
    }
    let mut bytes = Vec::new();
    use std::io::Read;
    std::fs::File::open(path).ok()?.take((MAX_CODE_BYTES + 1) as u64).read_to_end(&mut bytes).ok()?;
    if bytes.iter().take(8192).any(|b| *b == 0) {
        cache.lock().ok()?.insert(path.to_path_buf(), (key.0, key.1, None));
        return None;
    }
    let truncated = bytes.len() > MAX_CODE_BYTES;
    if truncated {
        bytes.truncate(MAX_CODE_BYTES);
    }
    // A cut in the middle of a multi-byte codepoint is expected when truncated.
    let text = if truncated { String::from_utf8_lossy(&bytes).into_owned() } else { String::from_utf8(bytes).ok()? };
    let value = Some(CodePreview { text, total_bytes: meta.len(), truncated });
    cache.lock().ok()?.insert(path.to_path_buf(), (key.0, key.1, value.clone()));
    value
}

/// One native streaming video belonging to one transfer/message (`tx_id`).
/// Duplicate messages for the same file each get their own instance here, so
/// playing one card never changes another card's poster or controls.
#[derive(Default)]
pub struct LocalVideoPreview {
    pub path: Option<PathBuf>,
    pub player: Option<VideoPlayer>,
    pub audio: AudioPlayer,
}

impl LocalVideoPreview {
    fn reset(&mut self, path: &Path) {
        self.audio = AudioPlayer::default();
        self.path = Some(path.to_path_buf());
    }

    /// Opens a completed video paused so its first frame can be the poster.
    pub fn prepare_paused(&mut self, ctx: &egui::Context, path: &Path) {
        self.reset(path);
        let mut player = VideoPlayer::start(ctx, path.to_string_lossy().into_owned(), false, 0.8);
        player.toggle();
        self.player = Some(player);
    }

    pub fn toggle(&mut self, ctx: &egui::Context, path: &Path) {
        if self.path.as_deref() == Some(path) {
            if let Some(p) = &mut self.player {
                p.toggle();
                return;
            }
        }
        self.reset(path);
        self.player = Some(VideoPlayer::start(ctx, path.to_string_lossy().into_owned(), false, 0.8));
    }
}

pub type SharedVideoPreviews = Arc<Mutex<HashMap<String, LocalVideoPreview>>>;
/// One independent audio player per completed audio card (`tx_id`).
pub type SharedAudioPreviews = Arc<Mutex<HashMap<String, AudioPlayer>>>;

/// URI form expected by egui_extras' FileLoader: it strips `file://` and a
/// leading Windows slash, but does NOT percent-decode. `url::Url` turned
/// spaces into `%20`, so the native viewer tried to open a literal `%20` path
/// and failed. Build the raw slash-separated path this loader actually reads.
pub fn local_file_uri(path: &Path) -> Option<String> {
    let canonical = std::fs::canonicalize(path).ok()?;
    let raw = canonical.to_string_lossy();
    let stripped = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
    let slashed = stripped.replace('\\', "/");
    Some(if slashed.starts_with('/') {
        format!("file://{slashed}")
    } else {
        format!("file:///{slashed}")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_without_trusting_directories_as_media() {
        assert_eq!(classify("clip.MP4", None), PreviewKind::Video);
        assert_eq!(classify("song.mp3", None), PreviewKind::Audio);
        assert_eq!(classify("photo.webp", None), PreviewKind::Image);
        assert_eq!(classify("main.rs", None), PreviewKind::Code);
        assert_eq!(classify("Dockerfile", None), PreviewKind::Code);
        assert_eq!(classify("archive.zip", None), PreviewKind::File);
    }

    #[test]
    fn local_file_uri_keeps_spaces_for_the_file_loader() {
        let dir = std::env::temp_dir().join(format!("hyv-share uri {}", std::process::id()));
        let file = dir.join("photo with space.png");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&file, b"png").unwrap();
        let uri = local_file_uri(&file).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(uri.starts_with("file:///"), "{uri}");
        assert!(uri.ends_with("/photo with space.png"), "{uri}");
        assert!(!uri.contains("%20"), "{uri}");
    }
}
