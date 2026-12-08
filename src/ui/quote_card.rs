//! Spotify-style editorial Lyrics Quote Card generator and modal exporter.

use std::sync::{Arc, Mutex};

use egui::text::LayoutJob;
use egui::{Color32, Pos2, Rect, Sense, Ui, Vec2, pos2, vec2};
use image::{Rgba, RgbaImage, imageops};

use crate::model::{Track, pick, sized};
use crate::theme::{self, icon};

use super::{notes, pages, widgets};

const CARD_W: u32 = 900;
const CARD_H: u32 = 1125;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum CardTheme {
    Album,
    Charcoal,
    Midnight,
    Paper,
}

impl CardTheme {
    const ALL: [Self; 4] = [Self::Album, Self::Charcoal, Self::Midnight, Self::Paper];

    fn label(self) -> &'static str {
        match self {
            Self::Album => "Album",
            Self::Charcoal => "Charcoal",
            Self::Midnight => "Midnight",
            Self::Paper => "Paper",
        }
    }
}

pub struct State {
    pub track: Track,
    pub lines: Vec<String>,
    /// Inclusive line range (`0..lines.len()`), clamped to 1..=4 lines.
    pub start: usize,
    pub end: usize,
    pub style: CardTheme,
    pub fallback_accent: Color32,
    cover_url: Option<String>,
    cover: Option<RgbaImage>,
    cover_failed: bool,
    rendered_key: Option<(usize, usize, CardTheme, bool)>,
    rendered_rgba: Option<RgbaImage>,
    preview_tex: Option<egui::TextureHandle>,
    status: Arc<Mutex<Option<String>>>,
}

impl State {
    pub fn new(track: Track, timed_lines: Vec<(Option<f64>, String)>, default_start: usize, fallback_accent: Color32) -> Self {
        let lines: Vec<String> = timed_lines.into_iter().map(|(_, s)| s).collect();
        let len = lines.len();
        let start = default_start.min(len.saturating_sub(1));
        let end = (start + 2).min(len.saturating_sub(1));
        let cover_url = pick(&track.thumbs, 544).map(|u| sized(u, 544));
        Self {
            track,
            lines,
            start,
            end,
            style: CardTheme::Album,
            fallback_accent,
            cover_url,
            cover: None,
            cover_failed: false,
            rendered_key: None,
            rendered_rgba: None,
            preview_tex: None,
            status: Arc::new(Mutex::new(None)),
        }
    }

    fn selected_lines(&self) -> &[String] {
        if self.lines.is_empty() {
            &[]
        } else {
            let a = self.start.min(self.lines.len() - 1);
            let b = self.end.clamp(a, self.lines.len() - 1);
            &self.lines[a..=b]
        }
    }
}

/// Draw the Spotify-style Lyrics Quote Card modal. Returns `true` when closed.
pub fn show(state: &mut State, ctx: &egui::Context) -> (bool, Option<String>) {
    poll_cover(state, ctx);
    ensure_rendered(state, ctx);

    let mut close = false;
    let mut toast_msg = state.status.lock().unwrap().take();

    let modal = egui::Modal::new(egui::Id::unique("lyrics-quote-card"))
        .frame(notes::surface())
        .backdrop_color(theme::shade(0.62))
        .show(ctx, |ui| {
            let max_w = 780.0_f32.min(ctx.content_rect().width() - 48.0);
            ui.set_width(max_w);
            egui::Frame::new().inner_margin(egui::Margin::symmetric(24, 20)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Share lyric card").font(theme::bold(20.0)).color(theme::text()));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if widgets::icon_button(ui, icon::X, 16.0, "Close", false).clicked() {
                            close = true;
                        }
                    });
                });
                ui.add_space(14.0);

                ui.horizontal_top(|ui| {
                    // Left column: crisp 4:5 PNG preview
                    let prev_w = (max_w * 0.42).clamp(220.0, 310.0);
                    let prev_h = prev_w * (CARD_H as f32 / CARD_W as f32);
                    let (prev_r, _) = ui.allocate_exact_size(vec2(prev_w, prev_h), Sense::hover());
                    if let Some(tex) = &state.preview_tex {
                        widgets::soft_shadow(ui, prev_r, 14.0, 24.0, 0.35);
                        egui::Image::from_texture(tex).corner_radius(14.0).paint_at(ui, prev_r);
                    } else {
                        ui.painter().rect_filled(prev_r, 14.0, theme::glass(0.06));
                        ui.painter().text(prev_r.center(), egui::Align2::CENTER_CENTER, "Rendering…", theme::regular(13.0), theme::text_dim());
                    }

                    ui.add_space(20.0);

                    // Right column: line selector + editorial theme picker + actions
                    ui.vertical(|ui| {
                        let right_w = ui.available_width().max(200.0);
                        ui.set_width(right_w);
                        ui.label(egui::RichText::new("PICK 1–4 LYRIC LINES").font(theme::semibold(11.0)).color(theme::text_faint()));
                        ui.add_space(6.0);

                        egui::Frame::new()
                            .fill(theme::glass(0.04))
                            .stroke(egui::Stroke::new(1.0, theme::glass(0.08)))
                            .corner_radius(10.0)
                            .inner_margin(egui::Margin::symmetric(8, 8))
                            .show(ui, |ui| {
                                egui::ScrollArea::vertical().id_salt("quote-card-lines").max_height(prev_h - 142.0).auto_shrink([false, false]).show(ui, |ui| {
                                    ui.spacing_mut().item_spacing = vec2(0.0, 4.0);
                                    let len = state.lines.len();
                                    let mut clicked_idx = None;
                                    for i in 0..len {
                                        let in_sel = i >= state.start && i <= state.end;
                                        let bg = if in_sel {
                                            theme::with_alpha(state.fallback_accent, 0.24)
                                        } else {
                                            Color32::TRANSPARENT
                                        };
                                        let border = if in_sel {
                                            egui::Stroke::new(1.0, theme::with_alpha(state.fallback_accent, 0.55))
                                        } else {
                                            egui::Stroke::NONE
                                        };
                                        let line_text = &state.lines[i];
                                        let r = egui::Frame::new()
                                            .fill(bg)
                                            .stroke(border)
                                            .corner_radius(8.0)
                                            .inner_margin(egui::Margin::symmetric(10, 7))
                                            .show(ui, |ui| {
                                                ui.set_width((right_w - 38.0).max(120.0));
                                                ui.label(
                                                    egui::RichText::new(line_text)
                                                        .font(if in_sel { theme::semibold(13.5) } else { theme::regular(13.0) })
                                                        .color(if in_sel { theme::text() } else { theme::text_dim() }),
                                                );
                                            })
                                            .response
                                            .interact(Sense::click())
                                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                                        if r.clicked() {
                                            clicked_idx = Some(i);
                                        }
                                    }
                                    if let Some(i) = clicked_idx {
                                        update_range(state, i);
                                    }
                                });
                            });

                        ui.add_space(14.0);
                        ui.label(egui::RichText::new("CARD STYLE").font(theme::semibold(11.0)).color(theme::text_faint()));
                        ui.add_space(6.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
                            for s in CardTheme::ALL {
                                if pages::pill(ui, s.label(), None, state.style == s).clicked() {
                                    state.style = s;
                                }
                            }
                        });

                        ui.add_space(18.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 10.0;
                            if pages::pill(ui, "Copy image", Some(icon::COPY), false).clicked()
                                && let Some(rgba) = &state.rendered_rgba
                            {
                                toast_msg = copy_image_to_clipboard(rgba, &state.status, ui.ctx().clone());
                            }
                            if pages::pill(ui, "Save PNG", Some(icon::DOWNLOAD), true).clicked()
                                && let Some(rgba) = &state.rendered_rgba
                            {
                                toast_msg = save_png_dialog(rgba, &state.track);
                            }
                        });
                    });
                });
            });
        });

    if modal.should_close() {
        close = true;
    }
    (close, toast_msg)
}

fn update_range(state: &mut State, idx: usize) {
    if state.lines.is_empty() {
        return;
    }
    if idx < state.start {
        if state.end - idx < 4 {
            state.start = idx;
        } else {
            state.start = idx;
            state.end = (idx + 1).min(state.lines.len() - 1);
        }
    } else if idx > state.end {
        if idx - state.start < 4 {
            state.end = idx;
        } else {
            state.start = idx;
            state.end = (idx + 1).min(state.lines.len() - 1);
        }
    } else if state.start == state.end {
        // Clicking again keeps a single line selected.
    } else if idx == state.start {
        state.start += 1;
    } else if idx == state.end {
        state.end -= 1;
    } else {
        state.start = idx;
        state.end = idx;
    }
}

fn poll_cover(state: &mut State, ctx: &egui::Context) {
    if state.cover.is_some() || state.cover_failed {
        return;
    }
    let Some(url) = state.cover_url.as_deref() else {
        state.cover_failed = true;
        return;
    };
    match ctx.try_load_bytes(url) {
        Ok(egui::load::BytesPoll::Ready { bytes, .. }) => {
            if let Ok(img) = image::load_from_memory(bytes.as_ref()) {
                state.cover = Some(img.to_rgba8());
            } else {
                state.cover_failed = true;
            }
        }
        Ok(egui::load::BytesPoll::Pending { .. }) => {
            ctx.request_repaint();
        }
        Err(_) => {
            state.cover_failed = true;
        }
    }
}

fn ensure_rendered(state: &mut State, ctx: &egui::Context) {
    let key = (state.start, state.end, state.style, state.cover.is_some());
    if state.rendered_key == Some(key) && state.rendered_rgba.is_some() {
        return;
    }
    let rgba = render_card(state, ctx);
    let cimg = egui::ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw());
    match &mut state.preview_tex {
        Some(tex) => tex.set(cimg, egui::TextureOptions::LINEAR),
        None => {
            state.preview_tex = Some(ctx.load_texture("quote-card-preview", cimg, egui::TextureOptions::LINEAR));
        }
    }
    state.rendered_rgba = Some(rgba);
    state.rendered_key = Some(key);
}

fn render_card(state: &State, ctx: &egui::Context) -> RgbaImage {
    let w = CARD_W as f32;
    let h = CARD_H as f32;
    let mut canvas = RgbaImage::new(CARD_W, CARD_H);

    // 1. Sample cover color and pick palette.
    let sampled = state.cover.as_ref().map(dominant_cover_color).unwrap_or(state.fallback_accent);
    let (card_top, card_bot, ink_primary, ink_secondary, divider_alpha) = match state.style {
        CardTheme::Album => {
            let rich = darken_for_card(sampled, 0.42);
            let deep = darken_for_card(sampled, 0.24);
            (rich, deep, Color32::from_rgb(252, 252, 252), Color32::from_rgba_unmultiplied(255, 255, 255, 192), 0.14)
        }
        CardTheme::Charcoal => (
            Color32::from_rgb(32, 32, 37),
            Color32::from_rgb(20, 20, 24),
            Color32::from_rgb(248, 248, 250),
            Color32::from_rgba_unmultiplied(248, 248, 250, 178),
            0.10,
        ),
        CardTheme::Midnight => (
            Color32::from_rgb(20, 31, 51),
            Color32::from_rgb(12, 18, 32),
            Color32::from_rgb(245, 247, 252),
            Color32::from_rgba_unmultiplied(220, 228, 245, 184),
            0.12,
        ),
        CardTheme::Paper => (
            Color32::from_rgb(245, 241, 232),
            Color32::from_rgb(235, 229, 217),
            Color32::from_rgb(24, 24, 27),
            Color32::from_rgba_unmultiplied(24, 24, 27, 175),
            0.10,
        ),
    };

    // 2. Outer editorial backdrop (blurred cover backdrop for Album style, tonal canvas otherwise).
    if state.style == CardTheme::Album
        && let Some(cov) = &state.cover
    {
        let small = imageops::resize(cov, 180, 225, imageops::FilterType::Triangle);
        let blurred = imageops::blur(&small, 22.0);
        let scaled = imageops::resize(&blurred, CARD_W, CARD_H, imageops::FilterType::Triangle);
        for (y, row) in scaled.rows().enumerate() {
            let t = y as f32 / (h - 1.0);
            let dim = 0.28 + 0.16 * t;
            for (x, px) in row.enumerate() {
                let p = canvas.get_pixel_mut(x as u32, y as u32);
                *p = Rgba([
                    (px[0] as f32 * (1.0 - dim) + 10.0 * dim).round() as u8,
                    (px[1] as f32 * (1.0 - dim) + 10.0 * dim).round() as u8,
                    (px[2] as f32 * (1.0 - dim) + 12.0 * dim).round() as u8,
                    255,
                ]);
            }
        }
    } else {
        let (o0, o1) = match state.style {
            CardTheme::Paper => (Color32::from_rgb(225, 219, 208), Color32::from_rgb(212, 205, 192)),
            CardTheme::Midnight => (Color32::from_rgb(8, 12, 22), Color32::from_rgb(5, 8, 15)),
            _ => (Color32::from_rgb(13, 13, 16), Color32::from_rgb(8, 8, 11)),
        };
        fill_vgradient(&mut canvas, Rect::from_min_size(pos2(0.0, 0.0), vec2(w, h)), o0, o1);
    }

    // 3. Inner rounded Spotify-grade card slab (`780 × 995`, generous margin `60px`).
    let margin = 60.0;
    let card_r = Rect::from_min_max(pos2(margin, 65.0), pos2(w - margin, h - 65.0));
    let card_radius = 34.0;
    draw_rounded_gradient_card(&mut canvas, card_r, card_radius, card_top, card_bot);

    let pad_x = 56.0;
    let inner_l = card_r.left() + pad_x;
    let inner_r = card_r.right() - pad_x;
    let inner_w = inner_r - inner_l;

    // 4. Top header: crisp 104×104 rounded album cover + Title & Artist.
    let art_size = 104.0;
    let art_r = Rect::from_min_size(pos2(inner_l, card_r.top() + 54.0), Vec2::splat(art_size));
    if let Some(cov) = &state.cover {
        let resized = imageops::resize(cov, art_size as u32, art_size as u32, imageops::FilterType::Lanczos3);
        blit_rounded_rgba(&mut canvas, &resized, art_r, 14.0);
    } else {
        draw_rounded_solid(&mut canvas, art_r, 14.0, theme::with_alpha(ink_primary, 0.10));
    }

    let meta_l = art_r.right() + 24.0;
    let meta_w = (inner_r - meta_l).max(120.0);
    let title_galley = layout_single(ctx, &state.track.title, theme::semibold(27.0), ink_primary, meta_w);
    let artist_line = state.track.artist_line();
    let artist_galley = layout_single(ctx, &artist_line, theme::regular(21.0), ink_secondary, meta_w);
    let meta_h = title_galley.size().y + 6.0 + artist_galley.size().y;
    let meta_y = art_r.center().y - meta_h / 2.0;

    let ppp = ctx.pixels_per_point();
    let atlas = ctx.fonts(|f| f.image());
    composite_galley(&mut canvas, &atlas, &title_galley, pos2(meta_l, meta_y), ink_primary, ppp);
    composite_galley(&mut canvas, &atlas, &artist_galley, pos2(meta_l, meta_y + title_galley.size().y + 6.0), ink_secondary, ppp);

    // 5. Hero lyric quote block centered comfortably between header and footer.
    let quote_top = art_r.bottom() + 48.0;
    let footer_y = card_r.bottom() - 88.0;
    let quote_max_h = (footer_y - 36.0 - quote_top).max(160.0);
    let quote_text = state.selected_lines().join("\n");
    let mut font_sz = match state.selected_lines().len() {
        0..=1 => 46.0,
        2 => 42.0,
        3 => 36.0,
        _ => 32.0,
    };
    let mut q_galley = layout_wrapped(ctx, &quote_text, theme::bold(font_sz), ink_primary, inner_w);
    while q_galley.size().y > quote_max_h && font_sz > 22.0 {
        font_sz -= 2.0;
        q_galley = layout_wrapped(ctx, &quote_text, theme::bold(font_sz), ink_primary, inner_w);
    }
    let q_y = quote_top + ((quote_max_h - q_galley.size().y) * 0.44).max(0.0);
    // Galley might have triggered new glyphs in the atlas, so fetch updated atlas right before compositing.
    let atlas = ctx.fonts(|f| f.image());
    composite_galley(&mut canvas, &atlas, &q_galley, pos2(inner_l, q_y), ink_primary, ppp);

    // 6. Clean editorial footer: hairline divider + subtle BitChord wordmark & bars mark.
    let div_y = footer_y as i32;
    let div_col = theme::with_alpha(ink_primary, divider_alpha);
    for x in (inner_l as i32)..(inner_r as i32) {
        blend_pixel(&mut canvas, x, div_y, div_col, 1.0);
    }

    let mark_y = card_r.bottom() - 48.0;
    // Minimal 3-bar soundwave icon mark (`16px` tall), clean vector raster.
    let bars = [(0.0, 10.0), (6.0, 18.0), (12.0, 12.0)];
    for (dx, bh) in bars {
        let br = Rect::from_center_size(pos2(inner_l + 3.0 + dx, mark_y), vec2(3.5, bh));
        draw_rounded_solid(&mut canvas, br, 1.75, theme::with_alpha(ink_primary, 0.85));
    }
    let brand_g = layout_single(ctx, "BitChord", theme::semibold(21.0), theme::with_alpha(ink_primary, 0.88), 200.0);
    let atlas = ctx.fonts(|f| f.image());
    composite_galley(&mut canvas, &atlas, &brand_g, pos2(inner_l + 24.0, mark_y - brand_g.size().y / 2.0), theme::with_alpha(ink_primary, 0.88), ppp);

    if let Some(album) = &state.track.album
        && !album.name.is_empty()
    {
        let alb_g = layout_single(ctx, &album.name, theme::regular(16.0), ink_secondary, (inner_w - 160.0).max(80.0));
        let atlas = ctx.fonts(|f| f.image());
        composite_galley(&mut canvas, &atlas, &alb_g, pos2(inner_r - alb_g.size().x, mark_y - alb_g.size().y / 2.0), ink_secondary, ppp);
    }

    canvas
}

fn layout_single(ctx: &egui::Context, text: &str, font: egui::FontId, color: Color32, max_w: f32) -> Arc<egui::Galley> {
    let mut job = LayoutJob::single_section(text.to_owned(), egui::TextFormat { font_id: font, color, ..Default::default() });
    job.wrap.max_width = max_w;
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    ctx.fonts_mut(|f| f.layout_job(job))
}

fn layout_wrapped(ctx: &egui::Context, text: &str, font: egui::FontId, color: Color32, max_w: f32) -> Arc<egui::Galley> {
    let mut job = LayoutJob::single_section(
        text.to_owned(),
        egui::TextFormat { font_id: font, color, line_height: Some(font_line_height(&font)), ..Default::default() },
    );
    job.wrap.max_width = max_w;
    ctx.fonts_mut(|f| f.layout_job(job))
}

fn font_line_height(font: &egui::FontId) -> f32 {
    font.size * 1.32
}

fn composite_galley(
    canvas: &mut RgbaImage,
    atlas: &egui::FontImage,
    galley: &egui::Galley,
    origin: Pos2,
    tint: Color32,
    ppp: f32,
) {
    let aw = atlas.size[0] as isize;
    let ah = atlas.size[1] as isize;
    let tint_a = tint.a() as f32 / 255.0;
    for row in &galley.rows {
        for gl in &row.row.glyphs {
            let uv = gl.uv_rect;
            if uv.is_nothing() {
                continue;
            }
            let r = Rect::from_min_size(origin + row.pos.to_vec2() + gl.pos.to_vec2() + uv.offset, uv.size);
            let tx0 = uv.min[0] as isize;
            let ty0 = uv.min[1] as isize;
            let tw = (uv.max[0].saturating_sub(uv.min[0])) as isize;
            let th = (uv.max[1].saturating_sub(uv.min[1])) as isize;
            if tw <= 0 || th <= 0 || r.width() <= 0.0 || r.height() <= 0.0 {
                continue;
            }
            let _ = ppp; // UV texels map from [0..tw, 0..th] directly into physical pixel rect `r` cleanly via bilinear interpolation.
            let ix0 = r.left().floor().max(0.0) as i32;
            let iy0 = r.top().floor().max(0.0) as i32;
            let ix1 = (r.right().ceil() as i32).min(canvas.width() as i32);
            let iy1 = (r.bottom().ceil() as i32).min(canvas.height() as i32);
            let texel = |x: isize, y: isize| -> f32 {
                if x < 0 || y < 0 || x >= tw || y >= th {
                    return 0.0;
                }
                let ax = tx0 + x;
                let ay = ty0 + y;
                if ax < 0 || ay < 0 || ax >= aw || ay >= ah {
                    return 0.0;
                }
                atlas.pixels[ay as usize * aw as usize + ax as usize].a() as f32 / 255.0
            };
            for y in iy0..iy1 {
                let fy = (y as f32 + 0.5 - r.top()) / r.height() * th as f32 - 0.5;
                let sy = fy.floor() as isize;
                let ky = fy - sy as f32;
                for x in ix0..ix1 {
                    let fx = (x as f32 + 0.5 - r.left()) / r.width() * tw as f32 - 0.5;
                    let sx = fx.floor() as isize;
                    let kx = fx - sx as f32;
                    let top = texel(sx, sy) * (1.0 - kx) + texel(sx + 1, sy) * kx;
                    let bot = texel(sx, sy + 1) * (1.0 - kx) + texel(sx + 1, sy + 1) * kx;
                    let a = (top * (1.0 - ky) + bot * ky) * tint_a;
                    if a > 0.004 {
                        blend_pixel(canvas, x, y, tint, a);
                    }
                }
            }
        }
    }
}

fn dominant_cover_color(cov: &RgbaImage) -> Color32 {
    let small = imageops::resize(cov, 24, 24, imageops::FilterType::Triangle);
    let (mut wr, mut wg, mut wb, mut wsum) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    for px in small.pixels() {
        let [r, g, b, _] = px.0;
        let max = r.max(g).max(b) as f32;
        let min = r.min(g).min(b) as f32;
        let sat = if max > 0.0 { (max - min) / max } else { 0.0 };
        let lum = (r as f32 + g as f32 + b as f32) / 765.0;
        if lum < 0.08 || lum > 0.92 {
            continue;
        }
        let w = 0.25 + sat * 2.5;
        wr += r as f32 * w;
        wg += g as f32 * w;
        wb += b as f32 * w;
        wsum += w;
    }
    if wsum <= 0.0 {
        return Color32::from_rgb(64, 58, 72);
    }
    Color32::from_rgb((wr / wsum).round() as u8, (wg / wsum).round() as u8, (wb / wsum).round() as u8)
}

fn darken_for_card(c: Color32, keep: f32) -> Color32 {
    // Mix toward a deep slate base so the card stays saturated without blowing out white type.
    let base = [16.0, 16.0, 20.0];
    let r = (c.r() as f32 * keep + base[0] * (1.0 - keep)).round().clamp(14.0, 155.0) as u8;
    let g = (c.g() as f32 * keep + base[1] * (1.0 - keep)).round().clamp(14.0, 155.0) as u8;
    let b = (c.b() as f32 * keep + base[2] * (1.0 - keep)).round().clamp(16.0, 165.0) as u8;
    Color32::from_rgb(r, g, b)
}

fn fill_vgradient(canvas: &mut RgbaImage, rect: Rect, top: Color32, bot: Color32) {
    let x0 = rect.left().max(0.0) as i32;
    let y0 = rect.top().max(0.0) as i32;
    let x1 = (rect.right() as i32).min(canvas.width() as i32);
    let y1 = (rect.bottom() as i32).min(canvas.height() as i32);
    let h = (y1 - y0).max(1) as f32;
    for y in y0..y1 {
        let t = (y - y0) as f32 / h;
        let c = theme::lerp_color(top, bot, t);
        let px = Rgba([c.r(), c.g(), c.b(), 255]);
        for x in x0..x1 {
            canvas.put_pixel(x as u32, y as u32, px);
        }
    }
}

fn sd_rounded_rect(p: Pos2, rect: Rect, r: f32) -> f32 {
    let center = rect.center();
    let half = rect.size() * 0.5 - Vec2::splat(r);
    let dx = (p.x - center.x).abs() - half.x;
    let dy = (p.y - center.y).abs() - half.y;
    let out = vec2(dx.max(0.0), dy.max(0.0)).length();
    let inside = dx.max(dy).min(0.0);
    out + inside - r
}

fn draw_rounded_gradient_card(canvas: &mut RgbaImage, rect: Rect, r: f32, top: Color32, bot: Color32) {
    // Soft ambient drop shadow first.
    let pad = 36;
    let x0 = (rect.left() as i32 - pad).max(0);
    let y0 = (rect.top() as i32 - 12).max(0);
    let x1 = (rect.right() as i32 + pad).min(canvas.width() as i32);
    let y1 = (rect.bottom() as i32 + pad + 16).min(canvas.height() as i32);
    for y in y0..y1 {
        for x in x0..x1 {
            let p = pos2(x as f32 + 0.5, y as f32 + 0.5);
            let sd_shadow = sd_rounded_rect(p - vec2(0.0, 14.0), rect, r);
            if sd_shadow > -2.0 && sd_shadow < 34.0 {
                let k = (1.0 - (sd_shadow.max(0.0) / 34.0)).powf(2.2) * 0.36;
                blend_pixel(canvas, x, y, Color32::BLACK, k);
            }
            let d = sd_rounded_rect(p, rect, r);
            if d < 0.75 {
                let cov = (0.75 - d).clamp(0.0, 1.0);
                let t = ((p.y - rect.top()) / rect.height()).clamp(0.0, 1.0);
                let col = theme::lerp_color(top, bot, t);
                blend_pixel(canvas, x, y, col, cov);
                // Crisp subtle 1px top highlight inside the card rim.
                if d > -1.4 && p.y < rect.center().y {
                    blend_pixel(canvas, x, y, Color32::WHITE, 0.08 * cov);
                }
            }
        }
    }
}

fn draw_rounded_solid(canvas: &mut RgbaImage, rect: Rect, r: f32, col: Color32) {
    let x0 = (rect.left() as i32 - 2).max(0);
    let y0 = (rect.top() as i32 - 2).max(0);
    let x1 = (rect.right() as i32 + 2).min(canvas.width() as i32);
    let y1 = (rect.bottom() as i32 + 2).min(canvas.height() as i32);
    let a = col.a() as f32 / 255.0;
    for y in y0..y1 {
        for x in x0..x1 {
            let d = sd_rounded_rect(pos2(x as f32 + 0.5, y as f32 + 0.5), rect, r);
            if d < 0.75 {
                let cov = (0.75 - d).clamp(0.0, 1.0) * a;
                blend_pixel(canvas, x, y, col, cov);
            }
        }
    }
}

fn blit_rounded_rgba(canvas: &mut RgbaImage, src: &RgbaImage, rect: Rect, r: f32) {
    let x0 = rect.left().round() as i32;
    let y0 = rect.top().round() as i32;
    let sw = src.width() as i32;
    let sh = src.height() as i32;
    for sy in 0..sh {
        let dy = y0 + sy;
        if dy < 0 || dy >= canvas.height() as i32 {
            continue;
        }
        for sx in 0..sw {
            let dx = x0 + sx;
            if dx < 0 || dx >= canvas.width() as i32 {
                continue;
            }
            let d = sd_rounded_rect(pos2(dx as f32 + 0.5, dy as f32 + 0.5), rect, r);
            if d < 0.75 {
                let cov = (0.75 - d).clamp(0.0, 1.0);
                let px = src.get_pixel(sx as u32, sy as u32).0;
                blend_pixel(canvas, dx, dy, Color32::from_rgb(px[0], px[1], px[2]), cov * (px[3] as f32 / 255.0));
            }
        }
    }
}

#[inline]
fn blend_pixel(canvas: &mut RgbaImage, x: i32, y: i32, src: Color32, alpha: f32) {
    if x < 0 || y < 0 || x >= canvas.width() as i32 || y >= canvas.height() as i32 {
        return;
    }
    let a = alpha.clamp(0.0, 1.0);
    if a <= 0.0 {
        return;
    }
    let dst = canvas.get_pixel_mut(x as u32, y as u32);
    let inv = 1.0 - a;
    dst.0[0] = (src.r() as f32 * a + dst.0[0] as f32 * inv).round().clamp(0.0, 255.0) as u8;
    dst.0[1] = (src.g() as f32 * a + dst.0[1] as f32 * inv).round().clamp(0.0, 255.0) as u8;
    dst.0[2] = (src.b() as f32 * a + dst.0[2] as f32 * inv).round().clamp(0.0, 255.0) as u8;
    dst.0[3] = 255;
}

fn save_png_dialog(rgba: &RgbaImage, track: &Track) -> Option<String> {
    let raw_name = format!("{} - {} lyrics", track.title, track.artist_line());
    let clean: String = raw_name
        .chars()
        .map(|c| if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') { '_' } else { c })
        .collect();
    let filename = format!("{}.png", clean.trim());
    let Some(path) = rfd::FileDialog::new().add_filter("PNG image", &["png"]).set_file_name(&filename).save_file() else {
        return None;
    };
    match rgba.save(&path) {
        Ok(()) => Some(format!("Saved {}", path.file_name().and_then(|s| s.to_str()).unwrap_or("lyric card"))),
        Err(e) => Some(format!("Could not save PNG: {e}")),
    }
}

fn copy_image_to_clipboard(rgba: &RgbaImage, status: &Arc<Mutex<Option<String>>>, ctx: egui::Context) -> Option<String> {
    let tmp = std::env::temp_dir().join("bitchord-lyric-card.png");
    if let Err(e) = rgba.save(&tmp) {
        return Some(format!("Could not prepare image: {e}"));
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let path_str = tmp.to_string_lossy().replace('\'', "''");
        let ps = format!(
            "Add-Type -AssemblyName System.Windows.Forms,System.Drawing; \
             $img = [System.Drawing.Image]::FromFile('{path_str}'); \
             [System.Windows.Forms.Clipboard]::SetImage($img); \
             $img.Dispose()"
        );
        let status = status.clone();
        std::thread::spawn(move || {
            let res = std::process::Command::new("powershell")
                .args(["-NoProfile", "-NonInteractive", "-STA", "-Command", &ps])
                .creation_flags(CREATE_NO_WINDOW)
                .status();
            let msg = match res {
                Ok(s) if s.success() => "Lyric card copied to clipboard".to_owned(),
                _ => "Could not copy image — use Save PNG instead".to_owned(),
            };
            *status.lock().unwrap() = Some(msg);
            ctx.request_repaint();
        });
        None
    }
    #[cfg(not(windows))]
    {
        let _ = (status, ctx);
        Some("Use Save PNG to export the lyric card".to_owned())
    }
}
