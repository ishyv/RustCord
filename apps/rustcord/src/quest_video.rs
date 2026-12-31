<<<<<<< HEAD
//! Watching a video quest inside RustCord. The quest's MP4 is downloaded,
//! decoded frame by frame with Windows' Media Foundation at real speed and
//! shown in a player window. While it plays, the watched time is reported to
//! Discord the way its own client does (`POST /quests/{id}/video-progress`
//! with `{"timestamp": seconds}`), so the quest completes when you've watched
//! enough. (No sound yet: RustCord's player is picture-only.)

use discord::model::Id;
use eframe::egui::{self, ColorImage};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// What the decode thread shares with the UI.
#[derive(Default)]
pub struct Shared {
    /// Newest frame not yet shown.
    pub frame: Option<ColorImage>,
    /// Playback position in seconds (where the video is).
    pub position: f64,
    pub loading: bool,
    pub finished: bool,
    pub error: Option<String>,
}
=======
//! Watching a quest's video in RustCord's own player (`video_player.rs`), by
//! the rules of Discord web's: the seconds told to Discord are the ones that
//! really played, going forward stops at the furthest second watched, and
//! the video waits while the window isn't in front.

use discord::model::Id;
>>>>>>> d19fef1c2e29cf4d0dc094a271236ab4177f07b4

pub struct QuestVideo {
    pub quest: Id,
    pub title: String,
<<<<<<< HEAD
    /// Seconds Discord wants watched.
    pub target: f64,
    pub shared: Arc<Mutex<Shared>>,
    pub stop: Arc<AtomicBool>,
    pub texture: Option<egui::TextureHandle>,
    /// Last position sent to Discord.
    pub reported: f64,
    pub completed: bool,
    pub size: (u32, u32),
    /// Send watch time to Discord (off only for RustCord's own testing).
    pub report: bool,
    /// Not a quest: any clip shown in this pop-up (Discord's "How Boosting
    /// Works" on the Server Boosts page). No quest wording, nothing reported.
    pub plain: bool,
}

impl Drop for QuestVideo {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Largest frame kept (the window is at most this big).
#[cfg(windows)]
const MAX_W: usize = 960;
#[cfg(windows)]
const MAX_H: usize = 540;

#[cfg(windows)]
fn fit(frame: &crate::video::FrameRows) -> ColorImage {
    crate::video::fit_within(frame, MAX_W, MAX_H)
}

impl QuestVideo {
    /// Start downloading and playing `url` (from `start_at` seconds).
    pub fn start(ctx: &egui::Context, quest: Id, title: String, url: String, target: f64, start_at: f64, size: (u32, u32)) -> Self {
        let shared = Arc::new(Mutex::new(Shared { loading: true, position: start_at, ..Default::default() }));
        let stop = Arc::new(AtomicBool::new(false));
        let (sh, st, ctx2) = (shared.clone(), stop.clone(), ctx.clone());
        let _ = std::thread::Builder::new().name("rustcord-quest-video".into()).spawn(move || {
            let fail = |e: String| {
                if let Ok(mut s) = sh.lock() {
                    s.error = Some(e);
                    s.loading = false;
                }
                ctx2.request_repaint();
            };
            // Download (the clips are a few tens of MB).
            let bytes = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                Ok(rt) => rt.block_on(async {
                    let r = reqwest::get(&url).await.and_then(|r| r.error_for_status());
                    match r {
                        Ok(r) => r.bytes().await.map_err(|e| e.to_string()),
                        Err(e) => Err(e.to_string()),
                    }
                }),
                Err(e) => Err(e.to_string()),
            };
            let bytes = match bytes {
                Ok(b) => b,
                Err(e) => return fail(crate::i18n::trf("Couldn't download the video: {e}", &[("e", &e)])),
            };
            if st.load(Ordering::Relaxed) {
                return;
            }
            play(&bytes, start_at, &sh, &st, &ctx2).unwrap_or_else(fail);
        });
        Self { quest, title, target, shared, stop, texture: None, reported: start_at, completed: false, size, report: true, plain: false }
    }
}

/// Decode at real speed, skipping what was already watched.
#[cfg(windows)]
fn play(bytes: &[u8], start_at: f64, shared: &Arc<Mutex<Shared>>, stop: &Arc<AtomicBool>, ctx: &egui::Context) -> Result<(), String> {
    let mut clock: Option<(std::time::Instant, f64)> = None;
    crate::video::mp4_frames(bytes, &fit, &mut |ts, img| {
        if stop.load(Ordering::Relaxed) {
            return false;
        }
        let secs = ts as f64 / 10_000_000.0;
        if secs + 0.05 < start_at {
            return true;
        }
        // Pace to the frame's timestamp.
        let (t0, s0) = *clock.get_or_insert((std::time::Instant::now(), secs));
        let due = std::time::Duration::from_secs_f64((secs - s0).max(0.0));
        let elapsed = t0.elapsed();
        if due > elapsed {
            std::thread::sleep(due - elapsed);
        }
        if let Ok(mut s) = shared.lock() {
            s.loading = false;
            s.frame = Some(img);
            s.position = secs;
        }
        ctx.request_repaint();
        true
    })?;
    if let Ok(mut s) = shared.lock() {
        s.finished = true;
        s.loading = false;
    }
    ctx.request_repaint();
    Ok(())
}

#[cfg(not(windows))]
fn play(_: &[u8], _: f64, _: &Arc<Mutex<Shared>>, _: &Arc<AtomicBool>, _: &egui::Context) -> Result<(), String> {
    Err(crate::i18n::tr("Video quests play on Windows only for now.").into())
=======
    pub url: String,
    pub size: (u32, u32),
    /// The furthest second watched.
    pub furthest: f64,
    /// The second at which Discord hears of the progress again.
    next: f64,
    /// Its end was told.
    ended: bool,
    /// Stopped because the window isn't in front: it goes on by itself.
    pub waiting: bool,
    /// Not a quest: any clip shown in this window (Discord's "How Boosting
    /// Works" on the Server Boosts page). Nothing is told to Discord.
    pub plain: bool,
}

impl QuestVideo {
    /// The video of `quest`, of which `watched` seconds count already.
    pub fn new(quest: Id, title: String, url: String, size: (u32, u32), watched: f64) -> Self {
        Self { quest, title, url, size, furthest: watched, next: 0.0, ended: false, waiting: false, plain: false }
    }

    /// Any clip, in the same window.
    pub fn clip(title: String, url: String, size: (u32, u32)) -> Self {
        Self { plain: true, ..Self::new(Id(0), title, url, size, 0.0) }
    }

    /// The video plays at second `at`. What Discord is to be told now, if
    /// anything: web tells it at the start and then every six to eight
    /// seconds of video (`spread`: 0 to 1).
    pub fn playing(&mut self, at: f64, spread: f64) -> Option<f64> {
        self.furthest = self.furthest.max(at);
        self.ended = false;
        if at < self.next {
            return None;
        }
        self.next = at + 6.0 + 2.0 * spread;
        Some(at)
    }

    /// The video played to its end: that is told once, as a second past it.
    pub fn finished(&mut self, length: f64) -> Option<f64> {
        self.furthest = self.furthest.max(length);
        if std::mem::replace(&mut self.ended, true) {
            return None;
        }
        self.next = 0.0;
        Some(length + 1.0)
    }

    /// Where a jump to `fraction` of a video of `length` seconds ends up: no
    /// further than it was watched.
    pub fn allowed(&self, fraction: f32, length: f64) -> f32 {
        if self.plain || length <= 0.0 {
            return fraction;
        }
        fraction.min((self.furthest / length) as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn video(watched: f64) -> QuestVideo {
        QuestVideo::new(Id(1), "Quest".into(), "https://cdn.example/v.mp4".into(), (1280, 720), watched)
    }

    #[test]
    fn progress_is_told_as_the_video_plays() {
        let mut v = video(0.0);
        let told: Vec<f64> = (0..200).filter_map(|n| v.playing(n as f64 / 10.0, 0.5)).collect();
        assert_eq!(told, [0.0, 7.0, 14.0]);
        // Going back tells nothing twice.
        assert_eq!(v.playing(3.0, 0.5), None);
        assert!((v.furthest - 19.9).abs() < 1e-9);
        // The end, once; from the start again it begins anew.
        assert_eq!(v.finished(30.0), Some(31.0));
        assert_eq!(v.finished(30.0), None);
        assert_eq!(v.playing(0.1, 0.0), Some(0.1));
        assert_eq!(v.finished(30.0), Some(31.0));
    }

    #[test]
    fn it_never_jumps_past_what_was_watched() {
        let mut v = video(12.0);
        assert_eq!(v.allowed(0.9, 60.0), 0.2);
        assert_eq!(v.allowed(0.1, 60.0), 0.1);
        v.playing(30.0, 0.0);
        assert_eq!(v.allowed(0.9, 60.0), 0.5);
        assert_eq!(QuestVideo::clip("Clip".into(), "x".into(), (16, 9)).allowed(0.9, 60.0), 0.9);
    }
>>>>>>> d19fef1c2e29cf4d0dc094a271236ab4177f07b4
}
