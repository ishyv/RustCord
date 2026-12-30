//! UI widgets for hyv-share: modern Discord-native cards, painted vector icons,
//! sleek pill progress bars with animated shimmer & live ETA, header bar popout,
//! immediate sender file actions, cached local image thumbnails, keyboard-friendly
//! unpaired modal, sidebar transfer popup, and live settings status panel.

use crate::crocshare::store::{human_size, JobDirection, JobStatus, PendingInvite, TransferJob};
use crate::crocshare::preview::{LocalVideoPreview, PreviewKind, SharedAudioPreviews, SharedVideoPreviews};
use crate::crocshare::{CrocShareState, QueuedAfterPair};
use crate::style::{bold_font, Theme};
use eframe::egui::{self, Align2, Color32, CursorIcon, FontId, Rect, RichText, Rounding, Sense, Stroke, TextureHandle, Ui, pos2, vec2};
use std::path::{Path, PathBuf};

pub(crate) fn regular_font(size: f32) -> FontId {
    FontId::proportional(size)
}

const EMERALD: Color32 = Color32::from_rgb(0x23, 0xa5, 0x5a);
const EMERALD_SOFT: Color32 = Color32::from_rgba_premultiplied(0x0b, 0x2a, 0x18, 0xbb);
const EMERALD_BRIGHT: Color32 = Color32::from_rgb(0x57, 0xf2, 0x87);
const AMBER: Color32 = Color32::from_rgb(0xf0, 0xb2, 0x32);
const AMBER_SOFT: Color32 = Color32::from_rgba_premultiplied(0x3a, 0x2c, 0x0d, 0xbb);
const ACCENT_SOFT: Color32 = Color32::from_rgba_premultiplied(0x1e, 0x22, 0x42, 0xd0);

pub enum CrocUiEvent {
    AcceptInvite(String),
    DenyInvite(String),
    CancelJob(String),
    CancelQueued(u64),
    RevealFile(PathBuf),
    OpenFile(PathBuf),
    ViewImage(PathBuf),
    RequestRetransfer(String),
    OpenFolder,
    SendInvite { dm_id: u64, peer_user_id: u64 },
    RevokeDm(u64),
    AcceptDownload(String),
    DeclineDownload(String),
    SetAutoDownload { dm_id: u64, enabled: bool },
}

fn file_ext_badge(name: &str) -> String {
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_uppercase())
        .filter(|s| !s.is_empty() && s.len() <= 5)
        .unwrap_or_else(|| "FILE".into())
}

fn is_image_ext(path: &Path) -> bool {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif")
}

fn is_media_ext(path: &Path) -> bool {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    matches!(ext.as_str(), "mp4" | "m4v" | "mov" | "webm" | "mkv" | "avi" | "mp3" | "wav" | "ogg" | "flac" | "m4a")
}

fn format_eta(bytes_done: u64, total: u64, bps: u64) -> Option<String> {
    if bps == 0 || total <= bytes_done {
        return None;
    }
    let secs = (total - bytes_done) / bps;
    if secs < 60 {
        Some(format!("{}s left", secs.max(1)))
    } else if secs < 3600 {
        Some(format!("{}m {:02}s left", secs / 60, secs % 60))
    } else {
        Some(format!("{}h {}m left", secs / 3600, (secs % 3600) / 60))
    }
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    Color32::from_rgba_unmultiplied(
        (a.r() as f32 + (b.r() as f32 - a.r() as f32) * t) as u8,
        (a.g() as f32 + (b.g() as f32 - a.g() as f32) * t) as u8,
        (a.b() as f32 + (b.b() as f32 - a.b() as f32) * t) as u8,
        (a.a() as f32 + (b.a() as f32 - a.a() as f32) * t) as u8,
    )
}

fn pill_button(ui: &mut Ui, label: &str, fill: Color32, fg: Color32, border: Option<Stroke>, min_w: f32, height: f32) -> egui::Response {
    let mut btn = egui::Button::new(RichText::new(label).font(bold_font(12.5)).color(fg))
        .fill(fill)
        .min_size(vec2(min_w, height))
        .rounding(Rounding::same(6.0));
    if let Some(s) = border {
        btn = btn.stroke(s);
    }
    ui.add(btn).on_hover_cursor(CursorIcon::PointingHand)
}

fn pill_chip(ui: &mut Ui, text: &str, bg: Color32, fg: Color32) {
    egui::Frame::none()
        .fill(bg)
        .rounding(Rounding::same(10.0))
        .inner_margin(egui::Margin::symmetric(7.0, 2.0))
        .show(ui, |ui| {
            ui.label(RichText::new(text).font(bold_font(10.0)).color(fg));
        });
}

/// Paints a crisp minimalist bidirectional transfer / link glyph inside `rect`.
fn paint_share_glyph(p: &egui::Painter, rect: Rect, color: Color32, stroke_w: f32) {
    let c = rect.center();
    let s = rect.width().min(rect.height()) * 0.34;
    let stroke = Stroke::new(stroke_w, color);
    // Top right arrow
    let y1 = c.y - s * 0.42;
    p.line_segment([pos2(c.x - s, y1), pos2(c.x + s * 0.9, y1)], stroke);
    p.line_segment([pos2(c.x + s * 0.35, y1 - s * 0.45), pos2(c.x + s * 0.95, y1)], stroke);
    p.line_segment([pos2(c.x + s * 0.35, y1 + s * 0.45), pos2(c.x + s * 0.95, y1)], stroke);
    // Bottom left arrow
    let y2 = c.y + s * 0.42;
    p.line_segment([pos2(c.x + s, y2), pos2(c.x - s * 0.9, y2)], stroke);
    p.line_segment([pos2(c.x - s * 0.35, y2 - s * 0.45), pos2(c.x - s * 0.95, y2)], stroke);
    p.line_segment([pos2(c.x - s * 0.35, y2 + s * 0.45), pos2(c.x - s * 0.95, y2)], stroke);
}

#[derive(Clone, Copy)]
enum TileGlyph {
    Upload,
    Download,
    Check,
    Clock,
    Share,
    Stopped,
    Warning,
}

/// Paints a modern 40×40 rounded icon square with a crisp vector glyph.
fn paint_icon_tile(ui: &mut Ui, size: f32, bg: Color32, fg: Color32, glyph: TileGlyph) {
    let (r, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    let p = ui.painter();
    p.rect_filled(r, Rounding::same(9.0), bg);
    p.rect_stroke(r, Rounding::same(9.0), Stroke::new(1.0_f32, fg.gamma_multiply(0.22)));
    let c = r.center();
    let s = size * 0.24;
    let st = Stroke::new(2.0_f32, fg);
    match glyph {
        TileGlyph::Upload => {
            p.line_segment([pos2(c.x, c.y + s * 0.85), pos2(c.x, c.y - s * 0.7)], st);
            p.line_segment([pos2(c.x - s * 0.6, c.y - s * 0.15), pos2(c.x, c.y - s * 0.78)], st);
            p.line_segment([pos2(c.x + s * 0.6, c.y - s * 0.15), pos2(c.x, c.y - s * 0.78)], st);
            p.line_segment([pos2(c.x - s * 0.72, c.y + s * 0.95), pos2(c.x + s * 0.72, c.y + s * 0.95)], st);
        }
        TileGlyph::Download => {
            p.line_segment([pos2(c.x, c.y - s * 0.85), pos2(c.x, c.y + s * 0.65)], st);
            p.line_segment([pos2(c.x - s * 0.6, c.y + s * 0.1), pos2(c.x, c.y + s * 0.72)], st);
            p.line_segment([pos2(c.x + s * 0.6, c.y + s * 0.1), pos2(c.x, c.y + s * 0.72)], st);
            p.line_segment([pos2(c.x - s * 0.72, c.y + s * 0.95), pos2(c.x + s * 0.72, c.y + s * 0.95)], st);
        }
        TileGlyph::Check => {
            p.line_segment([pos2(c.x - s * 0.75, c.y + s * 0.05), pos2(c.x - s * 0.2, c.y + s * 0.6)], Stroke::new(2.3_f32, fg));
            p.line_segment([pos2(c.x - s * 0.2, c.y + s * 0.6), pos2(c.x + s * 0.8, c.y - s * 0.55)], Stroke::new(2.3_f32, fg));
        }
        TileGlyph::Clock => {
            p.circle_stroke(c, s * 0.85, st);
            p.line_segment([c, pos2(c.x, c.y - s * 0.48)], st);
            p.line_segment([c, pos2(c.x + s * 0.4, c.y + s * 0.18)], st);
        }
        TileGlyph::Share => paint_share_glyph(p, Rect::from_center_size(c, vec2(size * 0.72, size * 0.72)), fg, 1.9),
        TileGlyph::Stopped => {
            p.line_segment([pos2(c.x - s * 0.55, c.y - s * 0.55), pos2(c.x + s * 0.55, c.y + s * 0.55)], st);
            p.line_segment([pos2(c.x + s * 0.55, c.y - s * 0.55), pos2(c.x - s * 0.55, c.y + s * 0.55)], st);
        }
        TileGlyph::Warning => {
            p.line_segment([pos2(c.x, c.y - s * 0.9), pos2(c.x + s * 0.95, c.y + s * 0.8)], st);
            p.line_segment([pos2(c.x + s * 0.95, c.y + s * 0.8), pos2(c.x - s * 0.95, c.y + s * 0.8)], st);
            p.line_segment([pos2(c.x - s * 0.95, c.y + s * 0.8), pos2(c.x, c.y - s * 0.9)], st);
            p.line_segment([pos2(c.x, c.y - s * 0.28), pos2(c.x, c.y + s * 0.28)], st);
            p.circle_filled(pos2(c.x, c.y + s * 0.58), 1.5, fg);
        }
    }
}

/// Custom painted sleek rounded progress bar with smooth shimmer sweep.
fn paint_progress_bar(ui: &mut Ui, t: &Theme, frac: f32, fill_color: Color32, animate: bool, indeterminate: bool) {
    let desired_w = ui.available_width().max(60.0);
    let (track, _) = ui.allocate_exact_size(vec2(desired_w, 6.0), Sense::hover());
    let p = ui.painter();
    let rnd = Rounding::same(3.0);
    p.rect_filled(track, rnd, t.bg_tertiary);

    let time = ui.input(|i| i.time) as f32;
    if indeterminate {
        let seg_w = (track.width() * 0.34).max(36.0);
        let cycle = (time * 0.85).fract();
        let x0 = track.left() + (track.width() + seg_w) * cycle - seg_w;
        let seg = Rect::from_min_max(pos2(x0.max(track.left()), track.top()), pos2((x0 + seg_w).min(track.right()), track.bottom()));
        if seg.width() > 2.0 {
            p.rect_filled(seg, rnd, fill_color.gamma_multiply(0.88));
        }
        ui.ctx().request_repaint();
    } else {
        let clamped = frac.clamp(0.0, 1.0);
        if clamped > 0.0 {
            let fill_w = (track.width() * clamped).max(6.0);
            let fill_r = Rect::from_min_size(track.min, vec2(fill_w, track.height()));
            p.rect_filled(fill_r, rnd, fill_color);
            if animate {
                let glow_w = (fill_w * 0.38).clamp(18.0, 72.0);
                let phase = (time * 0.95).fract();
                let gx0 = fill_r.left() + (fill_w + glow_w) * phase - glow_w;
                let glow_r = Rect::from_min_max(
                    pos2(gx0.max(fill_r.left()), fill_r.top()),
                    pos2((gx0 + glow_w).min(fill_r.right()), fill_r.bottom()),
                );
                if glow_r.width() > 2.0 {
                    p.rect_filled(glow_r, rnd, Color32::WHITE.gamma_multiply(0.24));
                }
                ui.ctx().request_repaint();
            }
        }
    }
}

/// Elevated dark card frame with subtle hover border lift and 3.5 px left accent bar.
fn modern_card(ui: &mut Ui, t: &Theme, stripe: Color32, max_w: f32, add_contents: impl FnOnce(&mut Ui)) {
    let hover_id = ui.id().with(("hyv_card_hov", ui.next_auto_id()));
    let was_hov = ui.ctx().data(|d| d.get_temp::<bool>(hover_id)).unwrap_or(false);
    let border_col = if was_hov {
        lerp_color(t.border_subtle, t.header_primary, 0.16)
    } else {
        t.border_subtle
    };
    let inner = egui::Frame::none()
        .fill(t.bg_secondary)
        .stroke(Stroke::new(1.0_f32, border_col))
        .rounding(Rounding::same(10.0))
        .inner_margin(egui::Margin { left: 16.0, right: 14.0, top: 12.0, bottom: 12.0 })
        .show(ui, |ui| {
            ui.set_max_width(max_w);
            ui.set_min_width(300.0_f32.min(max_w));
            add_contents(ui);
        });
    let r = inner.response.rect;
    let is_hov = ui.rect_contains_pointer(r);
    ui.ctx().data_mut(|d| d.insert_temp(hover_id, is_hov));
    let bar = Rect::from_min_max(pos2(r.left() + 0.5, r.top() + 0.5), pos2(r.left() + 4.0, r.bottom() - 0.5));
    ui.painter().rect_filled(bar, Rounding { nw: 10.0, sw: 10.0, ne: 0.0, se: 0.0 }, stripe);
}

/// A small unboxed media control, like Discord's player chrome: white glyph
/// on hover-darkened chrome, never a magenta call-to-action button.
fn media_icon_button(ui: &mut Ui, glyph: &str, tip: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    if resp.hovered() {
        ui.painter().rect_filled(rect, Rounding::same(5.0), Color32::from_white_alpha(22));
    }
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, glyph, FontId::proportional(15.0), Color32::from_rgb(0xf2, 0xf3, 0xf5));
    resp.on_hover_text(tip)
}

fn media_slider(ui: &mut Ui, t: &Theme, value: &mut f32, width: f32) -> egui::Response {
    ui.scope(|ui| {
        let v = ui.visuals_mut();
        // egui's dark defaults leave the rail and grip nearly invisible on our
        // charcoal media chrome. Give handles and track clearly lighter tones;
        // only the played portion / selection keeps the Discord accent.
        v.widgets.inactive.bg_fill = Color32::from_rgb(0xa9, 0xad, 0xb7);
        v.widgets.hovered.bg_fill = Color32::from_rgb(0xd4, 0xd7, 0xde);
        v.widgets.active.bg_fill = Color32::from_rgb(0xff, 0xff, 0xff);
        v.widgets.inactive.fg_stroke = Stroke::new(1.5_f32, Color32::from_rgb(0xc8, 0xcc, 0xd4));
        v.widgets.hovered.fg_stroke = Stroke::new(1.5_f32, Color32::WHITE);
        v.widgets.active.fg_stroke = Stroke::new(1.5_f32, Color32::WHITE);
        v.selection.bg_fill = t.accent;
        v.selection.stroke = Stroke::new(1.0_f32, Color32::WHITE);
        ui.add_sized([width, 20.0], egui::Slider::new(value, 0.0..=1.0).show_value(false))
    })
    .inner
}

pub(crate) fn media_text_action(ui: &mut Ui, label: &str, t: &Theme) -> bool {
    let resp = ui.add(egui::Label::new(RichText::new(label).font(regular_font(12.0)).color(t.text_muted)).sense(Sense::click()));
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(label);
    if resp.hovered() {
        ui.painter().line_segment([resp.rect.left_bottom(), resp.rect.right_bottom()], Stroke::new(1.0_f32, t.text_muted));
    }
    resp.clicked()
}

/// Native-style audio attachment: dark rounded player, circular play control,
/// filename, waveform-like progress strip, elapsed time and quiet volume.
fn draw_native_audio(
    ui: &mut Ui,
    t: &Theme,
    tx_id: &str,
    path: &Path,
    file_name: &str,
    audio: &SharedAudioPreviews,
) -> Option<CrocUiEvent> {
    let Ok(mut players) = audio.lock() else { return None };
    let player = players.entry(tx_id.to_string()).or_default();
    let mut ev = None;
    let url = format!("hyv-local:{tx_id}");
    let state = player.state(&url);
    let duration = state.duration.unwrap_or_default().as_secs_f32();
    let position = state.position.as_secs_f32().min(duration.max(0.0));
    egui::Frame::none()
        .fill(Color32::from_rgb(0x1e, 0x1f, 0x22))
        .stroke(Stroke::new(1.0_f32, t.border_subtle))
        .rounding(Rounding::same(10.0))
        .inner_margin(egui::Margin { left: 12.0, right: 12.0, top: 9.0, bottom: 9.0 })
        .show(ui, |ui| {
            ui.set_width(ui.available_width().min(448.0));
            ui.horizontal(|ui| {
                let (r, resp) = ui.allocate_exact_size(vec2(36.0, 36.0), Sense::click());
                let resp = resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(if state.playing { "Pause" } else { "Play" });
                ui.painter().circle_filled(r.center(), 17.0, Color32::from_white_alpha(28));
                ui.painter().text(r.center(), Align2::CENTER_CENTER, if state.playing { "Ⅱ" } else { "▶" }, FontId::proportional(15.0), Color32::WHITE);
                if resp.clicked() {
                    if let Err(e) = player.toggle_file(&url, path) {
                        log::warn!("hyv-share audio preview: {e}");
                    }
                }
                ui.add_space(7.0);
                ui.vertical(|ui| {
                    ui.add(egui::Label::new(RichText::new(file_name).font(bold_font(13.5)).color(t.header_primary)).truncate());
                    ui.add_space(2.0);
                    ui.horizontal(|ui| {
                        let mut fraction = if duration > 0.0 { (position / duration).clamp(0.0, 1.0) } else { 0.0 };
                        let seek = media_slider(ui, t, &mut fraction, 190.0);
                        if seek.changed() {
                            player.seek(&url, fraction);
                        }
                        let total = state.duration.map(crate::audio::fmt_time).unwrap_or_else(|| "--:--".into());
                        ui.label(RichText::new(format!("{} / {total}", crate::audio::fmt_time(state.position))).font(regular_font(11.0)).color(t.text_muted));
                    });
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let muted = player.volume(&url).muted;
                    if media_icon_button(ui, if muted { "🔇" } else { "🔊" }, if muted { "Unmute" } else { "Mute" }).clicked() {
                        player.toggle_mute(&url);
                    }
                    let mut level = player.volume(&url).level;
                    let volume = media_slider(ui, t, &mut level, 64.0);
                    if volume.changed() {
                        player.set_level(&url, level);
                    }
                });
            });
        });
    if ui.rect_contains_pointer(ui.min_rect()) {
        ui.horizontal(|ui| {
            if media_text_action(ui, "Open externally", t) {
                ev = Some(CrocUiEvent::OpenFile(path.to_path_buf()));
            }
            if media_text_action(ui, "Show file", t) {
                ev = Some(CrocUiEvent::RevealFile(path.to_path_buf()));
            }
        });
    }
    if state.loading {
        ui.label(RichText::new("Opening audio…").font(regular_font(11.0)).color(t.text_muted));
    } else if state.playing {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(80));
    }
    ev
}

fn draw_code_preview(ui: &mut Ui, t: &Theme, path: &Path, tx_id: &str) {
    let Some(preview) = crate::crocshare::preview::code_preview(path) else { return };
    let open_id = egui::Id::new(("hyv_code_open", tx_id));
    let mut expanded = ui.ctx().data(|d| d.get_temp::<bool>(open_id).unwrap_or(false));
    let max_lines = if expanded { 2000 } else { 24 };
    let lines: Vec<&str> = preview.text.lines().take(max_lines).collect();
    let total_lines = preview.text.lines().count();
    ui.add_space(8.0);
    egui::Frame::none().fill(Color32::from_black_alpha(95)).rounding(Rounding::same(7.0)).inner_margin(egui::Margin::same(8.0)).show(ui, |ui| {
        egui::ScrollArea::both().max_height(if expanded { 360.0 } else { 220.0 }).show(ui, |ui| {
            for (i, line) in lines.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{:>4}", i + 1)).monospace().size(11.5).color(t.text_muted));
                    ui.label(RichText::new(*line).monospace().size(11.5).color(t.header_primary));
                });
            }
        });
    });
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        let note = if preview.truncated || total_lines > lines.len() { " · preview truncated" } else { "" };
        ui.label(RichText::new(format!("{} lines in preview · {}{note}", total_lines, human_size(preview.total_bytes))).font(regular_font(11.0)).color(t.text_muted));
        if pill_button(ui, if expanded { "Collapse" } else { "Expand" }, t.bg_tertiary, t.header_primary, None, 78.0, 25.0).clicked() {
            expanded = !expanded;
            ui.ctx().data_mut(|d| d.insert_temp(open_id, expanded));
        }
        if pill_button(ui, "Copy code", t.bg_tertiary, t.header_primary, None, 84.0, 25.0).clicked() {
            ui.ctx().copy_text(preview.text.clone());
        }
    });
}

/// Discord-native video presentation: no file card, checkmark or CTA button.
/// The first completed video prepares a paused poster frame; clicking either
/// the picture or the play glyph starts it. Transport chrome sits underneath
/// in neutral dark colours with a single magenta seek progress.
fn draw_native_video(ui: &mut Ui, t: &Theme, tx_id: &str, path: &Path, file_name: &str, video: &SharedVideoPreviews) -> Option<CrocUiEvent> {
    let Ok(mut players) = video.lock() else { return None };
    let shared = players.entry(tx_id.to_string()).or_default();
    let mut ev = None;
    if shared.path.is_none() {
        shared.prepare_paused(ui.ctx(), path);
        ui.ctx().request_repaint();
    }
    let active = shared.path.as_deref() == Some(path) && shared.player.is_some();
    let mut texture = None;
    let mut playing = false;
    let mut loading = active;
    let mut position = 0.0_f64;
    let mut duration = None;
    let mut error = None;
    let mut muted = false;
    let mut volume_level = 0.8_f32;
    if active {
        let LocalVideoPreview { player, .. } = &mut *shared;
        if let Some(p) = player.as_mut() {
            let state = p.state();
            texture = p.texture.clone();
            playing = state.playing;
            loading = state.loading;
            position = state.position;
            duration = state.duration;
            error = state.error;
            muted = p.muted;
            volume_level = p.volume;
        }
    }
    let surface_w = ui.available_width().min(560.0);
    let clicked_play = if let Some(tex) = texture.as_ref() {
        let [tw, th] = tex.size();
        let scale = (surface_w / tw.max(1) as f32).min(320.0 / th.max(1) as f32);
        let sz = vec2(tw as f32 * scale, th as f32 * scale);
        let pic = ui.add(egui::Image::new(tex).fit_to_exact_size(sz).rounding(Rounding::same(8.0)).sense(Sense::click()));
        let pic = pic.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(file_name);
        pic.clicked()
    } else {
        let h = (surface_w * 9.0 / 16.0).min(280.0);
        let (rect, resp) = ui.allocate_exact_size(vec2(surface_w, h), Sense::click());
        ui.painter().rect_filled(rect, Rounding::same(8.0), Color32::from_rgb(0x14, 0x15, 0x18));
        if error.is_none() {
            // A quiet play disc on the dark surface while the poster loads or
            // when another video currently owns the shared decoder.
            ui.painter().circle_filled(rect.center(), 26.0, Color32::from_black_alpha(150));
            ui.painter().text(rect.center(), Align2::CENTER_CENTER, "▶", FontId::proportional(22.0), Color32::WHITE);
        }
        resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(file_name).clicked()
    };
    if clicked_play {
        shared.toggle(ui.ctx(), path);
        ui.ctx().request_repaint();
    }
    if active {
        ui.add_space(1.0);
        egui::Frame::none()
            .fill(Color32::from_rgb(0x18, 0x19, 0x1c))
            .rounding(Rounding::same(7.0))
            .inner_margin(egui::Margin { left: 6.0, right: 8.0, top: 4.0, bottom: 4.0 })
            .show(ui, |ui| {
                ui.set_width((surface_w - 14.0).max(180.0));
                ui.horizontal(|ui| {
                    if media_icon_button(ui, if playing { "Ⅱ" } else { "▶" }, if playing { "Pause" } else { "Play" }).clicked() {
                        if let Some(p) = shared.player.as_mut() {
                            p.toggle();
                        }
                    }
                    let dur = duration.unwrap_or(0.0).max(0.0);
                    let mut fraction = if dur > 0.0 { (position / dur).clamp(0.0, 1.0) as f32 } else { 0.0 };
                    let seek_w = (surface_w - 270.0).max(100.0);
                    let seek = media_slider(ui, t, &mut fraction, seek_w);
                    if seek.changed() {
                        if let Some(p) = shared.player.as_mut() {
                            p.seek(fraction);
                        }
                    }
                    let total = duration.map(crate::video_player::fmt_time).unwrap_or_else(|| "--:--".into());
                    ui.label(RichText::new(format!("{} / {total}", crate::video_player::fmt_time(position))).font(regular_font(11.0)).color(Color32::from_rgb(0xd0, 0xd3, 0xd8)));
                    if media_icon_button(ui, if muted { "🔇" } else { "🔊" }, if muted { "Unmute" } else { "Mute" }).clicked() {
                        if let Some(p) = shared.player.as_mut() {
                            p.toggle_mute();
                        }
                    }
                    let mut v = volume_level;
                    let vol = media_slider(ui, t, &mut v, 64.0);
                    if vol.changed() {
                        if let Some(p) = shared.player.as_mut() {
                            p.set_volume(v);
                        }
                    }
                });
            });
    }
    if let Some(err) = &error {
        ui.add_space(4.0);
        ui.label(RichText::new(err).font(regular_font(12.0)).color(t.danger));
    } else if loading && texture.is_none() {
        ui.add_space(4.0);
        ui.label(RichText::new("Loading video preview…").font(regular_font(11.0)).color(t.text_muted));
    }
    ui.add_space(3.0);
    ui.horizontal(|ui| {
        if active {
            ui.label(RichText::new(file_name).font(regular_font(11.5)).color(t.text_muted));
            ui.add_space(8.0);
        }
        if media_text_action(ui, "Open externally", t) {
            ev = Some(CrocUiEvent::OpenFile(path.to_path_buf()));
        }
        if media_text_action(ui, "Show file", t) {
            ev = Some(CrocUiEvent::RevealFile(path.to_path_buf()));
        }
    });
    if playing || loading {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(16));
    }
    ev
}

/// Safely loads and caches a small thumbnail preview for a completed local image.
fn cached_local_thumbnail(ctx: &egui::Context, path: &Path) -> Option<TextureHandle> {
    if !is_image_ext(path) {
        return None;
    }
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > 100 * 1024 * 1024 {
        return None;
    }
    let cache_id = egui::Id::new(("crocshare_thumb", path.to_string_lossy().to_string(), meta.len()));
    if let Some(cached) = ctx.data(|d| d.get_temp::<Option<TextureHandle>>(cache_id)) {
        return cached;
    }
    let loaded = (|| {
        let img = image::open(path).ok()?;
        let (w, h) = (img.width(), img.height());
        // The old 4096 px ceiling sent large, perfectly valid PNG artwork to
        // the generic file card. Bound memory generously while accepting
        // modern high-resolution images and keep a 2x sharp in-chat preview.
        if w == 0 || h == 0 || w > 16384 || h > 16384 || u64::from(w) * u64::from(h) > 120_000_000 {
            return None;
        }
        let thumb = img.thumbnail(1080, 800).to_rgba8();
        let size = [thumb.width() as usize, thumb.height() as usize];
        let color = egui::ColorImage::from_rgba_unmultiplied(size, thumb.as_raw());
        Some(ctx.load_texture(format!("hyv_thumb_{}_{}", path.display(), meta.len()), color, egui::TextureOptions::LINEAR))
    })();
    ctx.data_mut(|d| d.insert_temp(cache_id, loaded.clone()));
    loaded
}

/// Draws the `hyv-share` button in the 1-on-1 DM header toolbar (left of Start
/// Voice Call) and its compact management popover when clicked.
#[allow(clippy::too_many_arguments)]
pub fn draw_dm_header_control(
    ui: &mut Ui,
    t: &Theme,
    dm_id: u64,
    peer_user_id: u64,
    paired: bool,
    dm_active_count: usize,
    cs: &CrocShareState,
) -> Option<CrocUiEvent> {
    let pop_id = egui::Id::new(("hyv_header_popout", dm_id));
    let open = ui.ctx().data(|d| d.get_temp::<bool>(pop_id)).unwrap_or(false);
    let (r, resp) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    let icon_col = if open || resp.hovered() {
        t.header_primary
    } else if paired {
        EMERALD_BRIGHT
    } else {
        t.text_muted
    };
    if open || resp.hovered() {
        ui.painter().rect_filled(r, Rounding::same(6.0), t.bg_hover);
    }
    paint_share_glyph(ui.painter(), Rect::from_center_size(r.center(), vec2(22.0, 22.0)), icon_col, 1.85);
    if paired {
        let dot_col = if dm_active_count > 0 { t.accent } else { EMERALD };
        ui.painter().circle_filled(pos2(r.right() - 5.0, r.bottom() - 5.0), 4.0, t.bg_primary);
        ui.painter().circle_filled(pos2(r.right() - 5.0, r.bottom() - 5.0), 3.0, dot_col);
    }
    let tip = if paired {
        "hyv-share paired — manage or unpair"
    } else {
        "hyv-share — pair for direct large files"
    };
    if resp.on_hover_text(tip).clicked() {
        ui.ctx().data_mut(|d| d.insert_temp(pop_id, !open));
        return None;
    }

    if !open {
        return None;
    }
    let mut ev = None;
    let mut close = false;
    let anchor = pos2((r.right() - 252.0).max(8.0), r.bottom() + 8.0);
    let area_resp = egui::Area::new(egui::Id::new(("hyv_header_area", dm_id)))
        .order(egui::Order::Foreground)
        .fixed_pos(anchor)
        .show(ui.ctx(), |ui| {
            egui::Frame::none()
                .fill(t.bg_floating)
                .stroke(Stroke::new(1.0_f32, t.border_subtle))
                .rounding(Rounding::same(10.0))
                .shadow(egui::Shadow { offset: vec2(0.0, 8.0), blur: 20.0, spread: 0.0, color: Color32::from_black_alpha(120) })
                .inner_margin(egui::Margin::same(14.0))
                .show(ui, |ui| {
                    ui.set_width(240.0);
                    ui.horizontal(|ui| {
                        paint_icon_tile(
                            ui,
                            32.0,
                            if paired { EMERALD_SOFT } else { ACCENT_SOFT },
                            if paired { EMERALD_BRIGHT } else { t.accent },
                            TileGlyph::Share,
                        );
                        ui.vertical(|ui| {
                            ui.label(RichText::new("hyv-share").font(bold_font(14.0)).color(t.header_primary));
                            if paired {
                                ui.label(RichText::new("Paired for direct files").font(regular_font(11.5)).color(EMERALD_BRIGHT));
                            } else {
                                ui.label(RichText::new("Not paired yet").font(regular_font(11.5)).color(t.text_muted));
                            }
                        });
                    });
                    ui.add_space(10.0);
                    if paired {
                        let summary = if dm_active_count > 0 {
                            format!("{dm_active_count} active transfer{} · {}", if dm_active_count == 1 { "" } else { "s" }, human_size(cs.cached_usage_bytes))
                        } else {
                            format!("Folder used: {}", human_size(cs.cached_usage_bytes))
                        };
                        ui.label(RichText::new(summary).font(regular_font(12.0)).color(t.text_muted));
                        ui.add_space(10.0);
                        let auto_download = cs.store.active_peer(dm_id).is_some_and(|p| p.auto_download);
                        if pill_button(
                            ui,
                            if auto_download { "Auto-download: ON" } else { "Auto-download: OFF" },
                            if auto_download { EMERALD_SOFT } else { t.bg_tertiary },
                            if auto_download { EMERALD_BRIGHT } else { t.header_primary },
                            auto_download.then(|| Stroke::new(1.0_f32, EMERALD.gamma_multiply(0.55))),
                            212.0,
                            30.0,
                        )
                        .clicked()
                        {
                            ev = Some(CrocUiEvent::SetAutoDownload { dm_id, enabled: !auto_download });
                        }
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(if auto_download {
                                "New files from this friend download automatically."
                            } else {
                                "Ask me before downloading each file."
                            })
                            .font(regular_font(11.0))
                            .color(t.text_muted),
                        );
                        ui.add_space(10.0);
                        if pill_button(ui, "Open Download Folder", t.bg_tertiary, t.header_primary, None, 212.0, 30.0).clicked() {
                            ev = Some(CrocUiEvent::OpenFolder);
                            close = true;
                        }
                        ui.add_space(6.0);
                        if pill_button(
                            ui,
                            "Unpair this DM",
                            Color32::from_rgba_premultiplied(0x4a, 0x1a, 0x1c, 0xc0),
                            Color32::from_rgb(0xff, 0x8e, 0x8e),
                            Some(Stroke::new(1.0_f32, t.danger.gamma_multiply(0.4))),
                            212.0,
                            30.0,
                        )
                        .clicked()
                        {
                            ev = Some(CrocUiEvent::RevokeDm(dm_id));
                            close = true;
                        }
                    } else {
                        ui.label(
                            RichText::new("Pair once to send oversized files directly between you and your friend.")
                                .font(regular_font(12.0))
                                .color(t.text_muted),
                        );
                        ui.add_space(10.0);
                        if pill_button(ui, "Send Pairing Invite", t.accent, Color32::WHITE, None, 212.0, 30.0).clicked() {
                            ev = Some(CrocUiEvent::SendInvite { dm_id, peer_user_id });
                            close = true;
                        }
                        ui.add_space(6.0);
                        if pill_button(ui, "Open Download Folder", t.bg_tertiary, t.header_primary, None, 212.0, 30.0).clicked() {
                            ev = Some(CrocUiEvent::OpenFolder);
                            close = true;
                        }
                    }
                });
        });

    if ui.ctx().input(|i| i.key_pressed(egui::Key::Escape)) {
        close = true;
    } else if ui.ctx().input(|i| i.pointer.any_click()) {
        if let Some(pos) = ui.ctx().input(|i| i.pointer.interact_pos()) {
            if !area_resp.response.rect.contains(pos) && !r.contains(pos) {
                close = true;
            }
        }
    }
    if close {
        ui.ctx().data_mut(|d| d.remove::<bool>(pop_id));
    }
    ev
}

/// Renders modern embedded banner cards for pairing invite and paired messages.
pub fn draw_pairing_banner(
    ui: &mut Ui,
    t: &Theme,
    content: &str,
    active_incoming: Option<&PendingInvite>,
    stored_invite: Option<&PendingInvite>,
    is_paired: bool,
    now_unix: i64,
) -> Option<CrocUiEvent> {
    let mut ev = None;
    if let Some(inv_payload) = crate::crocshare::protocol::parse_invite(content) {
        if let Some(inv) = active_incoming {
            let left = (inv.expires_unix - now_unix).max(0);
            if left > 0 {
                modern_card(ui, t, t.accent, 410.0, |ui| {
                    ui.horizontal(|ui| {
                        paint_icon_tile(ui, 38.0, ACCENT_SOFT, t.accent, TileGlyph::Share);
                        ui.add_space(4.0);
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("hyv-share pairing invite").font(bold_font(14.5)).color(t.header_primary));
                                pill_chip(ui, &format!("{}:{:02}", left / 60, left % 60), ACCENT_SOFT, Color32::WHITE);
                            });
                            ui.label(
                                RichText::new("Pair once to send oversized files directly in this DM.")
                                    .font(regular_font(12.5))
                                    .color(t.text_muted),
                            );
                        });
                    });
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if pill_button(ui, "Accept", t.accent, Color32::WHITE, None, 98.0, 32.0).clicked() {
                            ev = Some(CrocUiEvent::AcceptInvite(inv.invite_id.clone()));
                        }
                        if pill_button(ui, "Deny", t.bg_tertiary, t.header_primary, None, 80.0, 32.0).clicked() {
                            ev = Some(CrocUiEvent::DenyInvite(inv.invite_id.clone()));
                        }
                    });
                });
                return ev;
            }
        }

        let expired = now_unix >= inv_payload.expires_unix;
        let used = stored_invite.is_some_and(|i| i.used);
        let (stripe, chip_bg, chip_fg, status_txt, sub_txt) = if used && is_paired {
            (EMERALD, EMERALD_SOFT, EMERALD_BRIGHT, "ACCEPTED", "Direct large-file transfers are enabled.")
        } else if used {
            (t.border_subtle, t.bg_tertiary, t.text_muted, "CLOSED", "This pairing invite is no longer active.")
        } else if expired {
            (t.border_subtle, t.bg_tertiary, t.text_muted, "EXPIRED", "This pairing invite expired before it was accepted.")
        } else {
            (t.accent, ACCENT_SOFT, Color32::WHITE, "PENDING", "Waiting for your friend to accept.")
        };
        modern_card(ui, t, stripe, 410.0, |ui| {
            ui.horizontal(|ui| {
                paint_icon_tile(ui, 36.0, chip_bg, chip_fg, if used && is_paired { TileGlyph::Check } else { TileGlyph::Share });
                ui.add_space(4.0);
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("hyv-share pairing invite").font(bold_font(14.5)).color(t.header_primary));
                        pill_chip(ui, status_txt, chip_bg, chip_fg);
                    });
                    ui.label(RichText::new(sub_txt).font(regular_font(12.5)).color(t.text_muted));
                });
            });
        });
        return None;
    }

    if crate::crocshare::protocol::parse_accept(content).is_some() {
        modern_card(ui, t, EMERALD, 410.0, |ui| {
            ui.horizontal(|ui| {
                paint_icon_tile(ui, 36.0, EMERALD_SOFT, EMERALD_BRIGHT, TileGlyph::Check);
                ui.add_space(4.0);
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("hyv-share paired").font(bold_font(14.5)).color(t.header_primary));
                        pill_chip(ui, "CONNECTED", EMERALD_SOFT, EMERALD_BRIGHT);
                    });
                    ui.label(
                        RichText::new("Direct large-file transfers are now active for this DM.")
                            .font(regular_font(12.5))
                            .color(t.text_muted),
                    );
                });
            });
        });
    }
    None
}

/// A completed picture is simply the picture, like a native Discord
/// attachment. File actions only appear while the pointer is over it.
fn draw_native_image(ui: &mut Ui, t: &Theme, path: &Path, file_name: &str, tex: TextureHandle) -> Option<CrocUiEvent> {
    let mut ev = None;
    let [tw, th] = tex.size();
    let scale = (550.0 / tw.max(1) as f32).min(600.0 / th.max(1) as f32);
    let sz = vec2((tw as f32 * scale).max(48.0), (th as f32 * scale).max(48.0));
    let pic = ui.add(egui::Image::new(&tex).fit_to_exact_size(sz).rounding(Rounding::same(8.0)).sense(Sense::click()));
    let pic = pic.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(format!("{file_name} · Click to view"));
    if pic.clicked() {
        ev = Some(CrocUiEvent::ViewImage(path.to_path_buf()));
    }
    if pic.hovered() {
        ui.horizontal(|ui| {
            ui.label(RichText::new(file_name).font(regular_font(11.5)).color(t.text_muted));
            ui.add_space(6.0);
            if media_text_action(ui, "Open", t) {
                ev = Some(CrocUiEvent::OpenFile(path.to_path_buf()));
            }
            if media_text_action(ui, "Show file", t) {
                ev = Some(CrocUiEvent::RevealFile(path.to_path_buf()));
            }
        });
    }
    ev
}

/// A completed transfer whose bytes are no longer at the local path. The card
/// stops pretending the file is available: receivers can ask the sender for a
/// fresh copy, while senders are told that restoring the source is required.
fn draw_missing_file_card(ui: &mut Ui, t: &Theme, job: &TransferJob, is_send: bool) -> Option<CrocUiEvent> {
    let mut ev = None;
    modern_card(ui, t, AMBER, 460.0, |ui| {
        ui.horizontal(|ui| {
            paint_icon_tile(ui, 40.0, AMBER_SOFT, AMBER, TileGlyph::Warning);
            ui.add_space(4.0);
            ui.vertical(|ui| {
                ui.add(egui::Label::new(RichText::new(&job.file_name).font(bold_font(14.5)).color(t.header_primary)).truncate());
                ui.label(
                    RichText::new(if is_send {
                        "Original file moved or deleted"
                    } else {
                        "File no longer on this device"
                    })
                    .font(bold_font(12.5))
                    .color(AMBER),
                );
                let detail = job.last_error.as_deref().unwrap_or(if is_send {
                    "Restore it at the original path to send it again."
                } else {
                    "The earlier copy was removed. Ask your friend to transfer it again."
                });
                ui.add(egui::Label::new(RichText::new(detail).font(regular_font(12.0)).color(t.text_muted)).wrap());
            });
        });
        if !is_send {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let btn = pill_button(
                    ui,
                    "Ask for re-transfer",
                    AMBER,
                    Color32::from_rgb(0x1f, 0x18, 0x08),
                    Some(Stroke::new(1.0_f32, AMBER.gamma_multiply(0.7))),
                    156.0,
                    30.0,
                );
                if btn.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    ev = Some(CrocUiEvent::RequestRetransfer(job.tx_id.clone()));
                }
            });
        }
    });
    ev
}

/// Renders a modern transfer/local-file card for generic files and code.
/// Senders already own the local source file, so `Open` and `Show file` appear
/// immediately (even while uploading or after cancellation). Receivers see them
/// only once the file is completely verified locally.
pub fn draw_attachment_tile(
    ui: &mut Ui,
    t: &Theme,
    job: &TransferJob,
    audio: &SharedAudioPreviews,
    video: &SharedVideoPreviews,
) -> Option<CrocUiEvent> {
    let mut ev = None;
    let done = job.status == JobStatus::Completed;
    let is_send = job.direction == JobDirection::Send;
    let is_paused = job.status == JobStatus::Paused || job.status == JobStatus::Error;
    let awaiting_consent = !is_send && job.status == JobStatus::AwaitingAcceptance && !job.download_approved;
    let local_path = if is_send {
        job.source_path.as_ref().or(job.final_path.as_ref()).cloned()
    } else {
        done.then(|| job.final_path.as_ref().cloned()).flatten()
    };
    let file_missing = done && local_path.as_ref().is_none_or(|p| !p.exists());
    if file_missing {
        return draw_missing_file_card(ui, t, job, is_send);
    }
    let is_folder = local_path.as_ref().is_some_and(|p| p.is_dir());
    let can_access_file = local_path.as_ref().is_some_and(|p| is_send || done || p.exists());
    if done && !is_folder {
        if let Some(path) = local_path.as_deref().filter(|p| p.is_file()) {
            match crate::crocshare::preview::classify(&job.file_name, Some(path)) {
                PreviewKind::Image => {
                    if let Some(tex) = cached_local_thumbnail(ui.ctx(), path) {
                        return draw_native_image(ui, t, path, &job.file_name, tex);
                    }
                }
                PreviewKind::Audio => return draw_native_audio(ui, t, &job.tx_id, path, &job.file_name, audio),
                PreviewKind::Video => return draw_native_video(ui, t, &job.tx_id, path, &job.file_name, video),
                _ => {}
            }
        }
    }
    let (stripe, tile_bg, tile_fg, glyph, bar_color) = if done {
        (EMERALD, EMERALD_SOFT, EMERALD_BRIGHT, TileGlyph::Check, EMERALD)
    } else if job.status.is_terminal() {
        (t.border_subtle, t.bg_tertiary, t.text_muted, TileGlyph::Stopped, t.border_subtle)
    } else if is_paused {
        (AMBER, AMBER_SOFT, AMBER, TileGlyph::Clock, AMBER)
    } else if job.status == JobStatus::AwaitingAcceptance {
        (AMBER, AMBER_SOFT, AMBER, TileGlyph::Clock, AMBER)
    } else if is_send {
        (t.accent, ACCENT_SOFT, t.accent, TileGlyph::Upload, t.accent)
    } else {
        (t.accent, ACCENT_SOFT, t.accent, TileGlyph::Download, t.accent)
    };

    modern_card(ui, t, stripe, 460.0, |ui| {
        if done {
            if let Some(p) = &local_path {
                if let Some(tex) = cached_local_thumbnail(ui.ctx(), p) {
                    let [tw, th] = tex.size();
                    let scale = (420.0 / tw.max(1) as f32).min(260.0 / th.max(1) as f32).min(1.0);
                    let sz = vec2(tw as f32 * scale, th as f32 * scale);
                    let resp = ui.add(egui::Image::new(&tex).fit_to_exact_size(sz).rounding(Rounding::same(8.0)).sense(Sense::click()));
                    if resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text("Click to open local file").clicked() {
                        ev = Some(CrocUiEvent::OpenFile(p.clone()));
                    }
                    ui.add_space(8.0);
                }
            }
        }
        ui.horizontal(|ui| {
            paint_icon_tile(ui, 40.0, tile_bg, tile_fg, glyph);
            ui.add_space(4.0);
            ui.vertical(|ui| {
                if can_access_file {
                    if let Some(p) = &local_path {
                        let link = ui
                            .add(
                                egui::Label::new(
                                    RichText::new(&job.file_name)
                                        .font(bold_font(14.5))
                                        .color(if done { t.text_link } else { t.header_primary }),
                                )
                                .sense(Sense::click())
                                .truncate(),
                            )
                            .on_hover_cursor(CursorIcon::PointingHand)
                            .on_hover_text("Open local file");
                        if link.clicked() {
                            ev = Some(CrocUiEvent::OpenFile(p.clone()));
                        }
                    } else {
                        ui.add(egui::Label::new(RichText::new(&job.file_name).font(bold_font(14.5)).color(t.header_primary)).truncate());
                    }
                } else {
                    ui.add(egui::Label::new(RichText::new(&job.file_name).font(bold_font(14.5)).color(t.header_primary)).truncate());
                }

                let size_txt = human_size(job.file_size);
                let now_u = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
                let sender_verifying = is_send
                    && !done
                    && job.file_size > 0
                    && job.bytes_done >= job.file_size;
                let meta = if done {
                    format!("{size_txt} · {}", if is_send { "Sent" } else { "Saved locally" })
                } else if sender_verifying {
                    format!("{size_txt} · 99% · Verifying on friend's PC…")
                } else if job.status == JobStatus::AwaitingAcceptance {
                    let detail = if is_send {
                        "Waiting for friend to accept…"
                    } else if job.download_approved {
                        "Accepted — waiting for friend…"
                    } else {
                        "Incoming file · Accept to download"
                    };
                    format!("{size_txt} · {detail}")
                } else if job.status == JobStatus::Active && job.bytes_done > 0 {
                    let mut pct = if job.file_size > 0 {
                        (job.bytes_done.saturating_mul(100) / job.file_size).min(100)
                    } else {
                        0
                    };
                    if is_send {
                        pct = pct.min(99);
                    }
                    let mut parts = vec![format!("{} / {} ({pct}%)", human_size(job.bytes_done), size_txt)];
                    if job.bps > 0 {
                        parts.push(format!("{}/s", human_size(job.bps)));
                    }
                    if let Some(eta) = format_eta(job.bytes_done, job.file_size, job.bps) {
                        parts.push(eta);
                    }
                    parts.join(" · ")
                } else if job.status == JobStatus::Paused && job.next_retry_unix > now_u {
                    format!("{size_txt} · Retrying in {}s…", job.next_retry_unix - now_u)
                } else {
                    format!("{size_txt} · {}", job.status.label())
                };
                ui.horizontal(|ui| {
                    let badge = if is_folder { "DIR".to_string() } else { file_ext_badge(&job.file_name) };
                    pill_chip(ui, &badge, t.bg_tertiary, t.text_muted);
                    ui.label(RichText::new(meta).font(regular_font(12.0)).color(t.text_muted));
                });
            });
        });

        if done {
            if let Some(path) = local_path.as_deref().filter(|p| p.is_file()) {
                if crate::crocshare::preview::classify(&job.file_name, Some(path)) == PreviewKind::Code {
                    draw_code_preview(ui, t, path, &job.tx_id);
                }
            }
        }

        if !done && !job.status.is_terminal() && job.status != JobStatus::AwaitingAcceptance {
            let sender_verifying = is_send
                && !done
                && job.file_size > 0
                && job.bytes_done >= job.file_size;
            let mut frac = if job.file_size > 0 {
                (job.bytes_done as f32 / job.file_size as f32).clamp(0.0, 1.0)
            } else {
                0.0
            };
            if is_send && !done {
                frac = frac.min(0.99);
            }
            let indeterminate = !sender_verifying
                && (matches!(
                    job.status,
                    JobStatus::Preparing | JobStatus::ConnectingPeer | JobStatus::WaitingPeer | JobStatus::Queued
                ) || (job.status == JobStatus::Active && job.bytes_done == 0));
            let animate = sender_verifying || (job.status == JobStatus::Active && job.bytes_done > 0);
            ui.add_space(9.0);
            paint_progress_bar(ui, t, frac, bar_color, animate, indeterminate);
        }

        if let Some(err) = &job.last_error {
            ui.add_space(6.0);
            ui.label(RichText::new(err).font(regular_font(12.0)).color(t.danger));
        }

        // Action row: immediately accessible for senders (already on disk) and for completed receivers.
        let show_file_btns = can_access_file && local_path.is_some();
        let show_cancel = !done && !job.status.is_terminal() && !awaiting_consent;
        if show_file_btns || show_cancel || awaiting_consent {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if awaiting_consent {
                    if pill_button(ui, "Accept", EMERALD, Color32::WHITE, None, 86.0, 30.0).clicked() {
                        ev = Some(CrocUiEvent::AcceptDownload(job.tx_id.clone()));
                    }
                    if pill_button(
                        ui,
                        "Deny",
                        Color32::from_rgba_premultiplied(0x4a, 0x1a, 0x1c, 0xc0),
                        Color32::from_rgb(0xff, 0x9b, 0x9b),
                        Some(Stroke::new(1.0_f32, t.danger.gamma_multiply(0.4))),
                        76.0,
                        30.0,
                    )
                    .clicked()
                    {
                        ev = Some(CrocUiEvent::DeclineDownload(job.tx_id.clone()));
                    }
                }
                if show_file_btns {
                    if let Some(p) = &local_path {
                        let act_lbl = if is_folder { "Open folder" } else if is_media_ext(p) { "Play" } else { "Open" };
                        let primary_bg = if done { t.accent } else { t.bg_tertiary };
                        let primary_fg = if done { Color32::WHITE } else { t.header_primary };
                        if pill_button(ui, act_lbl, primary_bg, primary_fg, None, if is_folder { 104.0 } else { 68.0 }, 28.0).clicked() {
                            ev = Some(CrocUiEvent::OpenFile(p.clone()));
                        }
                        if pill_button(ui, "Show file", t.bg_tertiary, t.header_primary, None, 80.0, 28.0).clicked() {
                            ev = Some(CrocUiEvent::RevealFile(p.clone()));
                        }
                    }
                }
                if show_cancel {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if pill_button(
                            ui,
                            "Cancel",
                            Color32::from_rgba_premultiplied(0x3a, 0x1a, 0x1d, 0xaa),
                            Color32::from_rgb(0xff, 0x9b, 0x9b),
                            Some(Stroke::new(1.0_f32, t.danger.gamma_multiply(0.35))),
                            70.0,
                            28.0,
                        )
                        .clicked()
                        {
                            ev = Some(CrocUiEvent::CancelJob(job.tx_id.clone()));
                        }
                    });
                }
            });
        }
    });
    ev
}

/// Renders only temporary items that have no timeline message yet: files
/// waiting for pairing, or legacy in-flight jobs without a confirmed ID.
/// Completed transfers stay at their own message; pairing management lives in
/// the DM top header bar.
pub fn draw_dm_footer(
    ui: &mut Ui,
    t: &Theme,
    dm_id: u64,
    queued: &[&QueuedAfterPair],
    file_only: &[&TransferJob],
    audio: &SharedAudioPreviews,
    video: &SharedVideoPreviews,
) -> Option<CrocUiEvent> {
    if queued.is_empty() && file_only.is_empty() {
        return None;
    }
    let mut ev = None;
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        ui.add_space(16.0);
        ui.vertical(|ui| {
            for q in queued {
                modern_card(ui, t, AMBER, 460.0, |ui| {
                    ui.horizontal(|ui| {
                        paint_icon_tile(ui, 38.0, AMBER_SOFT, AMBER, TileGlyph::Clock);
                        ui.add_space(4.0);
                        ui.vertical(|ui| {
                            ui.add(egui::Label::new(RichText::new(&q.file_name).font(bold_font(14.0)).color(t.header_primary)).truncate());
                            ui.horizontal(|ui| {
                                pill_chip(ui, &file_ext_badge(&q.file_name), t.bg_tertiary, t.text_muted);
                                ui.label(
                                    RichText::new(format!("{} · Sends automatically when accepted", human_size(q.file_size)))
                                        .font(regular_font(12.0))
                                        .color(t.text_muted),
                                );
                            });
                        });
                    });
                    ui.add_space(8.0);
                    paint_progress_bar(ui, t, 0.0, AMBER, true, true);
                    ui.add_space(8.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if pill_button(ui, "Cancel", t.bg_tertiary, t.header_primary, None, 72.0, 28.0).clicked() {
                            ev = Some(CrocUiEvent::CancelQueued(dm_id));
                        }
                    });
                });
                ui.add_space(6.0);
            }
            for job in file_only {
                if let Some(e) = draw_attachment_tile(ui, t, job, audio, video) {
                    ev = Some(e);
                }
                ui.add_space(6.0);
            }
        });
    });
    ev
}

/// Discreet vector icon beside Mute/Deafen with compact live transfer popup.
pub fn draw_sidebar_icon(ui: &mut Ui, btn_rect: Rect, t: &Theme, cs: &CrocShareState) -> bool {
    let (sends, recvs, up_bps, down_bps) = cs.active_counts();
    let active = sends + recvs > 0;
    let resp = ui.interact(btn_rect, ui.id().with("panel_crocshare"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    let fill = if resp.hovered() { t.bg_hover } else { Color32::TRANSPARENT };
    ui.painter().rect_filled(btn_rect, 8.0, fill);
    let color = if active { t.accent } else if resp.hovered() { t.header_primary } else { t.interactive_normal };
    paint_share_glyph(ui.painter(), Rect::from_center_size(btn_rect.center(), vec2(20.0, 20.0)), color, 1.8);
    if active {
        ui.painter().circle_filled(pos2(btn_rect.right() - 6.0, btn_rect.top() + 6.0), 3.5, EMERALD);
    }
    resp.on_hover_ui(|ui| {
        ui.set_min_width(256.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("hyv-share").font(bold_font(14.0)).color(t.header_primary));
            if !cs.status_line.is_empty() {
                let is_ok = cs.status_line == "Online" || cs.status_line == "Ready";
                pill_chip(
                    ui,
                    if is_ok { "ONLINE" } else { "ISSUE" },
                    if is_ok { EMERALD_SOFT } else { AMBER_SOFT },
                    if is_ok { EMERALD_BRIGHT } else { AMBER },
                );
            }
        });
        if active {
            let line = format!("↑ {sends} ({}/s) · ↓ {recvs} ({}/s)", human_size(up_bps), human_size(down_bps));
            ui.label(RichText::new(line).font(regular_font(12.0)).color(t.text_normal));
            ui.add_space(4.0);
            for j in cs.store.jobs.iter().rev().filter(|j| !j.status.is_terminal()).take(4) {
                let arrow = if j.direction == JobDirection::Send { "↑" } else { "↓" };
                let detail = if j.bytes_done > 0 && j.file_size > 0 {
                    format!("{}%", (j.bytes_done.saturating_mul(100) / j.file_size).min(100))
                } else {
                    j.status.label().to_string()
                };
                ui.add(
                    egui::Label::new(
                        RichText::new(format!("{arrow} {} · {detail}", j.file_name))
                            .font(regular_font(12.0))
                            .color(t.text_muted),
                    )
                    .truncate(),
                );
            }
        } else {
            ui.label(RichText::new("No active transfers").font(regular_font(12.0)).color(t.text_muted));
        }
        ui.add_space(4.0);
        ui.label(
            RichText::new(format!("Folder used: {} · Click to open", human_size(cs.cached_usage_bytes)))
                .font(regular_font(11.5))
                .color(t.text_muted),
        );
    })
    .clicked()
}

/// Renders the live status panel inside Settings → Rencord Plugins → hyv-share.
pub fn draw_settings_status_panel(ui: &mut Ui, t: &Theme, cs: &CrocShareState) -> Option<CrocUiEvent> {
    let mut ev = None;
    let paired_count = cs.store.paired.values().filter(|p| !p.revoked).count();
    let is_ok = cs.status_line == "Online" || cs.status_line == "Ready";
    let status_lbl = if cs.status_line.is_empty() { "Starting…" } else { cs.status_line.as_str() };
    modern_card(ui, t, if is_ok { EMERALD } else { t.accent }, 430.0, |ui| {
        ui.horizontal(|ui| {
            paint_icon_tile(ui, 38.0, if is_ok { EMERALD_SOFT } else { ACCENT_SOFT }, if is_ok { EMERALD_BRIGHT } else { t.accent }, TileGlyph::Share);
            ui.add_space(4.0);
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("hyv-share").font(bold_font(14.5)).color(t.header_primary));
                    pill_chip(
                        ui,
                        if is_ok { "ONLINE" } else { "STATUS" },
                        if is_ok { EMERALD_SOFT } else { t.bg_tertiary },
                        if is_ok { EMERALD_BRIGHT } else { t.text_normal },
                    );
                });
                ui.label(
                    RichText::new(format!("{status_lbl} · {paired_count} paired DM{} · {} used", if paired_count == 1 { "" } else { "s" }, human_size(cs.cached_usage_bytes)))
                        .font(regular_font(12.0))
                        .color(t.text_muted),
                );
            });
        });
        ui.add_space(10.0);
        if pill_button(ui, "Open Download Folder", t.bg_tertiary, t.header_primary, None, 165.0, 30.0).clicked() {
            ev = Some(CrocUiEvent::OpenFolder);
        }
    });

    ui.add_space(12.0);
    ui.label(RichText::new("Active & recent transfers").font(bold_font(13.5)).color(t.header_secondary));
    ui.add_space(6.0);
    if cs.store.jobs.is_empty() && cs.queued_after_pair.is_empty() {
        ui.label(
            RichText::new("No transfers yet. Drop a file bigger than Discord's limit in a 1-on-1 DM to send it directly.")
                .font(regular_font(12.5))
                .color(t.text_muted),
        );
    } else {
        for q in &cs.queued_after_pair {
            modern_card(ui, t, AMBER, 430.0, |ui| {
                ui.horizontal(|ui| {
                    paint_icon_tile(ui, 36.0, AMBER_SOFT, AMBER, TileGlyph::Clock);
                    ui.add_space(4.0);
                    ui.vertical(|ui| {
                        ui.add(egui::Label::new(RichText::new(&q.file_name).font(bold_font(13.5)).color(t.header_primary)).truncate());
                        ui.label(
                            RichText::new(format!("{} · Waiting for pairing accept", human_size(q.file_size)))
                                .font(regular_font(12.0))
                                .color(t.text_muted),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if pill_button(ui, "Cancel", t.bg_tertiary, t.header_primary, None, 68.0, 28.0).clicked() {
                            ev = Some(CrocUiEvent::CancelQueued(q.dm_id));
                        }
                    });
                });
            });
            ui.add_space(6.0);
        }
        for job in cs.store.jobs.iter().rev().take(8) {
            if let Some(e) = draw_attachment_tile(ui, t, job, &cs.audio_previews, &cs.video_previews) {
                ev = Some(e);
            }
            ui.add_space(6.0);
        }
    }
    ui.add_space(8.0);
    ev
}

pub enum UnpairedAction {
    Invite,
    Compress,
    Cancel,
}

pub fn draw_unpaired_modal(ctx: &egui::Context, t: &Theme, prompt: &crate::crocshare::UnpairedPrompt) -> Option<UnpairedAction> {
    let mut choice = None;
    let ready_id = egui::Id::new(("croc_unpaired_ready", prompt.channel, prompt.file_name.clone()));
    let seen = ctx.data(|d| d.get_temp::<bool>(ready_id)).unwrap_or(false);
    if seen && ctx.input(|i| i.key_pressed(egui::Key::Enter)) {
        ctx.data_mut(|d| d.remove::<bool>(ready_id));
        return Some(UnpairedAction::Invite);
    }
    if seen && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        ctx.data_mut(|d| d.remove::<bool>(ready_id));
        return Some(UnpairedAction::Cancel);
    }
    if !seen {
        ctx.data_mut(|d| d.insert_temp(ready_id, true));
    }
    egui::Window::new(RichText::new("Send large file with hyv-share").font(bold_font(15.0)))
        .collapsible(false)
        .resizable(false)
        .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
        .frame(
            egui::Frame::none()
                .fill(t.bg_floating)
                .stroke(Stroke::new(1.0_f32, t.border_subtle))
                .rounding(Rounding::same(12.0))
                .shadow(egui::Shadow { offset: vec2(0.0, 12.0), blur: 32.0, spread: 0.0, color: Color32::from_black_alpha(150) })
                .inner_margin(egui::Margin::same(18.0)),
        )
        .show(ctx, |ui| {
            ui.set_max_width(430.0);
            let extra = if prompt.pending_files.len() > 1 {
                format!(" +{} more", prompt.pending_files.len() - 1)
            } else {
                String::new()
            };
            ui.horizontal(|ui| {
                paint_icon_tile(ui, 42.0, ACCENT_SOFT, t.accent, TileGlyph::Share);
                ui.add_space(6.0);
                ui.vertical(|ui| {
                    ui.add(egui::Label::new(RichText::new(format!("{}{extra}", prompt.file_name)).font(bold_font(14.5)).color(t.header_primary)).truncate());
                    ui.horizontal(|ui| {
                        pill_chip(ui, &file_ext_badge(&prompt.file_name), t.bg_tertiary, t.text_muted);
                        ui.label(RichText::new(format!("{} · Too big for Discord", human_size(prompt.file_size))).font(regular_font(12.5)).color(t.text_muted));
                    });
                });
            });
            ui.add_space(10.0);
            ui.label(
                RichText::new("Pair with this friend once — your file stays on this PC and sends automatically the moment they accept.")
                    .font(regular_font(13.0))
                    .color(t.text_normal),
            );
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                if pill_button(ui, "Invite & send  ↵", t.accent, Color32::WHITE, None, 138.0, 34.0).clicked() {
                    choice = Some(UnpairedAction::Invite);
                }
                if prompt.can_compress {
                    if pill_button(ui, "Compress", t.bg_tertiary, t.header_primary, None, 96.0, 34.0).clicked() {
                        choice = Some(UnpairedAction::Compress);
                    }
                }
                if pill_button(ui, "Cancel", t.bg_tertiary, t.header_primary, None, 78.0, 34.0).clicked() {
                    choice = Some(UnpairedAction::Cancel);
                }
            });
            if !prompt.can_compress {
                ui.add_space(6.0);
                ui.label(
                    RichText::new("Compression is unavailable for this file type.")
                        .font(regular_font(11.5))
                        .color(t.text_muted),
                );
            }
        });
    if choice.is_some() {
        ctx.data_mut(|d| d.remove::<bool>(ready_id));
    }
    choice
}
