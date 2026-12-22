use ab_glyph::{FontArc, PxScale};
use image::{Rgba, RgbaImage};
use imageproc::drawing::{draw_text_mut, text_size};

use crate::engine::renderer::assets::{frame_overlay, FrameGeometry, Fonts, Rect, CARD_H, CARD_W};
use crate::engine::renderer::{rarity_rgb, CardFace};
use crate::models::{parse_hex_color, OutlineMode, RarityTier};

/// Pre-computed static layers for a single card so multi-frame GIF rendering
/// never repeats expensive image decode, resize, frame tinting, or text rasterization.
pub struct PreparedCard {
    pub rarity: RarityTier,
    pub geom: FrameGeometry,
    /// Full-card background + portrait (for 3D, holds a 1.06x overscanned portrait window buffer).
    pub base_canvas: RgbaImage,
    /// Overscanned portrait (only populated for 3D animated parallax).
    pub parallax_portrait: Option<RgbaImage>,
    /// Pre-tinted fantasy frame overlay (transparent portrait window).
    pub frame_layer: RgbaImage,
    /// Pre-rendered nameplate scrim, badges, and crisp display typography.
    pub overlay_layer: RgbaImage,
    /// Optional CLAIMED stamp rendered above the dimmed card veil.
    pub claimed_stamp: Option<RgbaImage>,
    /// Deterministic seed derived from character + series for particles/effects.
    pub seed: u32,
    pub has_effect_3d: bool,
    pub claimed: bool,
}

impl PreparedCard {
    pub fn build(fonts: &Fonts, face: &CardFace, will_animate_3d: bool) -> Self {
        let rarity = RarityTier::parse(&face.rarity);
        let geom = FrameGeometry::for_rarity(rarity);
        let seed = hash_str(&format!("{}:{}", face.series_id, face.character_name));

        let (mut base_canvas, mut parallax_portrait) =
            build_base_layers(face, rarity, geom, seed, will_animate_3d);

        if let Some(filter_id) = face.cosmetics.filter_id.as_deref() {
            apply_filter_in_rect(&mut base_canvas, geom.window, filter_id);
            if let Some(ref mut p) = parallax_portrait {
                let full = Rect { x: 0, y: 0, w: p.width(), h: p.height() };
                apply_filter_in_rect(p, full, filter_id);
            }
        }

        let mut frame_layer = frame_overlay(rarity).clone();
        if let Some(frame_id) = face.cosmetics.frame_id.as_deref() {
            tint_frame_overlay(&mut frame_layer, frame_id);
        }

        let overlay_layer = build_text_and_badges_overlay(fonts, face, rarity, geom);
        let claimed_stamp = if face.claimed {
            let mut stamp = RgbaImage::new(CARD_W, CARD_H);
            paint_claimed_stamp(fonts, &mut stamp);
            Some(stamp)
        } else {
            None
        };

        Self {
            rarity,
            geom,
            base_canvas,
            parallax_portrait,
            frame_layer,
            overlay_layer,
            claimed_stamp,
            seed,
            has_effect_3d: face.cosmetics.effect_3d_id.is_some(),
            claimed: face.claimed,
        }
    }

    /// Composes a single static card (frame phase = None).
    pub fn compose_static(&self) -> RgbaImage {
        let mut out = self.base_canvas.clone();
        blit_alpha(&mut out, &self.frame_layer, 0, 0);
        if self.has_effect_3d {
            paint_static_3d_accent(&mut out, self.geom.window, self.seed);
        }
        blit_alpha(&mut out, &self.overlay_layer, 0, 0);
        if self.claimed {
            apply_claimed_veil(&mut out);
            if let Some(ref stamp) = self.claimed_stamp {
                blit_alpha(&mut out, stamp, 0, 0);
            }
        }
        out
    }
}

fn build_base_layers(
    face: &CardFace,
    rarity: RarityTier,
    geom: FrameGeometry,
    seed: u32,
    will_animate_3d: bool,
) -> (RgbaImage, Option<RgbaImage>) {
    let mut backdrop = procedural_fantasy_backdrop(rarity, geom.window, seed);
    let mut parallax_portrait = None;

    if let Some(bytes) = &face.base_png {
        match image::load_from_memory(bytes) {
            Ok(decoded) => {
                let rgba = decoded.to_rgba8();
                let w = geom.window;
                if has_transparent_corners(&rgba) {
                    let pad = 8u32;
                    let max_w = w.w.saturating_sub(pad * 2).max(1);
                    let max_h = w.h.saturating_sub(pad * 2).max(1);
                    let fitted = contain(&rgba, max_w, max_h);
                    let ox = w.x + (w.w.saturating_sub(fitted.width())) / 2;
                    let oy = w.y + (w.h.saturating_sub(fitted.height())) / 2;
                    if will_animate_3d {
                        let mut layer = RgbaImage::new(w.w + 16, w.h + 16);
                        let lx = (layer.width().saturating_sub(fitted.width())) / 2;
                        let ly = (layer.height().saturating_sub(fitted.height())) / 2;
                        blit_alpha(&mut layer, &fitted, lx, ly);
                        parallax_portrait = Some(layer);
                    } else {
                        blit_alpha(&mut backdrop, &fitted, ox, oy);
                    }
                } else {
                    // Slight overscan ensures crisp fill past anti-aliased frame inner bevel.
                    let pad = 6u32;
                    let target_w = (w.w + pad * 2).min(CARD_W);
                    let target_h = (w.h + pad * 2).min(CARD_H);
                    let covered = cover(&rgba, target_w, target_h);
                    let ox = w.x.saturating_sub(pad);
                    let oy = w.y.saturating_sub(pad);
                    if will_animate_3d {
                        let over_w = w.w + 22;
                        let over_h = w.h + 22;
                        parallax_portrait = Some(cover(&rgba, over_w, over_h));
                    }
                    blit_alpha(&mut backdrop, &covered, ox, oy);
                }
            }
            Err(err) => {
                tracing::warn!(
                    character = %face.character_name,
                    error = %err,
                    "failed to decode card artwork"
                );
            }
        }
    }

    (backdrop, parallax_portrait)
}

fn procedural_fantasy_backdrop(rarity: RarityTier, window: Rect, seed: u32) -> RgbaImage {
    let mut img = RgbaImage::from_pixel(CARD_W, CARD_H, Rgba([12, 10, 20, 255]));
    let accent = rarity_rgb(rarity);
    let c1 = [
        (accent[0] as u16 / 3 + (seed & 0x3f) as u16 / 2).min(110) as u8,
        (accent[1] as u16 / 3 + ((seed >> 8) & 0x3f) as u16 / 2).min(100) as u8,
        (accent[2] as u16 / 3 + ((seed >> 16) & 0x3f) as u16 / 2).min(130) as u8,
    ];
    let c2 = [
        (c1[0] / 3).max(12),
        (c1[1] / 3).max(10),
        (c1[2] / 2).max(20),
    ];

    let cx = (window.x + window.w / 2) as f32;
    let cy = (window.y + window.h / 2) as f32;
    let max_r = (window.w.max(window.h) as f32) * 0.65;

    for y in 0..CARD_H {
        let t = y as f32 / CARD_H as f32;
        for x in 0..CARD_W {
            let dx = x as f32 - cx;
            let dy = y as f32 - cy;
            let dist = (dx * dx + dy * dy).sqrt();
            let glow = (1.0 - (dist / max_r)).clamp(0.0, 1.0);
            let glow_sq = glow * glow;

            let r = sat(lerp(c1[0], c2[0], t) as i32 + (accent[0] as f32 * glow_sq * 0.38) as i32);
            let g = sat(lerp(c1[1], c2[1], t) as i32 + (accent[1] as f32 * glow_sq * 0.38) as i32);
            let b = sat(lerp(c1[2], c2[2], t) as i32 + (accent[2] as f32 * glow_sq * 0.38) as i32);
            img.put_pixel(x, y, Rgba([r, g, b, 255]));
        }
    }

    // Subtle arcane concentric ring behind transparent cutouts.
    let ring_r = (window.w as f32) * 0.34;
    for y in window.y..(window.y + window.h).min(CARD_H) {
        for x in window.x..(window.x + window.w).min(CARD_W) {
            let dx = x as f32 - cx;
            let dy = y as f32 - cy;
            let d = (dx * dx + dy * dy).sqrt();
            if (d - ring_r).abs() < 1.6 || (d - ring_r * 0.82).abs() < 1.0 {
                blend_pixel(&mut img, x, y, Rgba([accent[0], accent[1], accent[2], 44]));
            }
        }
    }

    img
}

fn build_text_and_badges_overlay(
    fonts: &Fonts,
    face: &CardFace,
    rarity: RarityTier,
    geom: FrameGeometry,
) -> RgbaImage {
    let mut overlay = RgbaImage::new(CARD_W, CARD_H);

    // Subtle dark readability scrim strictly inside the plaque interior.
    fill_rounded_rect(
        &mut overlay,
        geom.scrim.x,
        geom.scrim.y,
        geom.scrim.w,
        geom.scrim.h,
        8,
        Rgba([10, 8, 18, 120]),
    );

    let fill = face
        .cosmetics
        .text_color_hex
        .as_deref()
        .and_then(parse_hex_color)
        .unwrap_or([255, 250, 242]);
    let outline = face.cosmetics.outline_mode;

    // 1. Character name (centered in sculpted nameplate/ribbon)
    let font_bump = face
        .cosmetics
        .font_family
        .as_deref()
        .map(|id| (hash_str(id) % 3) as f32)
        .unwrap_or(0.0);
    let name_scale = PxScale::from(geom.name_scale + font_bump);
    let name = fit_text(&fonts.regular, name_scale, &face.character_name, geom.name_max_w);
    draw_centered_outlined(
        fonts,
        &mut overlay,
        &name,
        CARD_W as i32 / 2,
        geom.name_y,
        name_scale,
        fill,
        outline,
        true,
    );

    // 2. Series name + short series_id (centered)
    let series_scale = PxScale::from(geom.series_scale);
    let series_raw = format!("{}  [{}]", face.series_name, face.series_id);
    let series = fit_text(&fonts.regular, series_scale, &series_raw, geom.series_max_w);
    draw_centered_outlined(
        fonts,
        &mut overlay,
        &series,
        CARD_W as i32 / 2,
        geom.series_y,
        series_scale,
        [224, 218, 240],
        OutlineMode::Black,
        false,
    );

    // 3. Rarity + variant + print # + uid (centered, rarity-tinted)
    let mut meta = rarity.as_str().to_uppercase();
    if !face.variant.is_empty()
        && face.variant != "normal"
        && !face.variant.eq_ignore_ascii_case(rarity.as_str())
    {
        meta.push_str(" • ");
        meta.push_str(&face.variant.to_uppercase());
    }
    if let Some(print) = face.print_number {
        meta.push_str(&format!("  #{print}"));
    }
    if let Some(uid) = &face.card_uid {
        meta.push_str("  ");
        meta.push_str(uid);
    }
    let meta_scale = PxScale::from(geom.meta_scale);
    let meta_fit = fit_text(&fonts.regular, meta_scale, &meta, geom.meta_max_w);
    draw_centered_outlined(
        fonts,
        &mut overlay,
        &meta_fit,
        CARD_W as i32 / 2,
        geom.meta_y,
        meta_scale,
        rarity_rgb(rarity),
        OutlineMode::Black,
        false,
    );

    // 4. Drop-strip slot crystal medallion (top-left)
    if let Some(slot) = face.slot_label {
        paint_slot_medallion(fonts, &mut overlay, slot, rarity_rgb(rarity));
    }

    // 5. Low-print golden wax seal (inspect view when print_number <= 10, tucked inside portrait window so corner gems stay unobstructed)
    if face.slot_label.is_none() {
        if let Some(print) = face.print_number {
            if print > 0 && print <= 10 {
                paint_low_print_seal(fonts, &mut overlay, geom.window, print);
            }
        }
    }

    overlay
}

fn paint_slot_medallion(fonts: &Fonts, img: &mut RgbaImage, slot: u8, accent: [u8; 3]) {
    let cx = 34i32;
    let cy = 34i32;
    let outer_r = 20.0f32;
    let inner_r = 16.5f32;
    for y in (cy - 22).max(0)..=(cy + 22).min(CARD_H as i32 - 1) {
        for x in (cx - 22).max(0)..=(cx + 22).min(CARD_W as i32 - 1) {
            let dx = (x - cx) as f32;
            let dy = (y - cy) as f32;
            let d = (dx * dx + dy * dy).sqrt();
            if d <= inner_r {
                blend_pixel(img, x as u32, y as u32, Rgba([16, 12, 26, 230]));
            } else if d <= outer_r {
                blend_pixel(img, x as u32, y as u32, Rgba([accent[0], accent[1], accent[2], 245]));
            }
        }
    }
    let label = slot.to_string();
    let scale = PxScale::from(24.0);
    draw_centered_outlined(
        fonts,
        img,
        &label,
        cx,
        cy - 12,
        scale,
        [255, 250, 236],
        OutlineMode::Black,
        false,
    );
}

fn paint_low_print_seal(fonts: &Fonts, img: &mut RgbaImage, window: Rect, print: i32) {
    let bw = 46;
    let bh = 22;
    let bx = (window.x + window.w).saturating_sub(bw + 8);
    let by = window.y + 8;
    fill_rounded_rect(img, bx, by, bw, bh, 6, Rgba([18, 13, 8, 220]));
    hollow_rect(img, bx, by, bw, bh, 2, Rgba([248, 206, 88, 245]));
    let text = format!("#{print}");
    draw_centered_outlined(
        fonts,
        img,
        &text,
        (bx + bw / 2) as i32,
        by as i32 + 3,
        PxScale::from(14.5),
        [255, 234, 146],
        OutlineMode::Black,
        false,
    );
}

fn paint_claimed_stamp(fonts: &Fonts, img: &mut RgbaImage) {
    let bx = 62u32;
    let by = 212u32;
    let bw = CARD_W - 124;
    let bh = 56u32;
    fill_rounded_rect(img, bx, by, bw, bh, 10, Rgba([16, 12, 24, 225]));
    hollow_rect(img, bx, by, bw, bh, 3, Rgba([244, 63, 94, 245]));
    draw_centered_outlined(
        fonts,
        img,
        "CLAIMED",
        CARD_W as i32 / 2,
        by as i32 + 10,
        PxScale::from(34.0),
        [255, 238, 242],
        OutlineMode::Black,
        true,
    );
}

pub fn apply_claimed_veil(img: &mut RgbaImage) {
    // Preserve hue while dimming cleanly, leaving the CLAIMED stamp crisp on top if called before stamp.
    for pixel in img.pixels_mut() {
        pixel.0[0] = (pixel.0[0] as u16 * 42 / 100) as u8;
        pixel.0[1] = (pixel.0[1] as u16 * 40 / 100) as u8;
        pixel.0[2] = (pixel.0[2] as u16 * 48 / 100) as u8;
    }
}

fn paint_static_3d_accent(img: &mut RgbaImage, window: Rect, seed: u32) {
    let cyan = Rgba([80, 220, 255, 140]);
    let magenta = Rgba([255, 80, 180, 125]);
    hollow_rect(
        img,
        window.x.saturating_sub(2),
        window.y.saturating_sub(2),
        (window.w + 4).min(CARD_W - window.x.saturating_sub(2)),
        (window.h + 4).min(CARD_H - window.y.saturating_sub(2)),
        2,
        cyan,
    );
    hollow_rect(img, window.x, window.y, window.w, window.h, 1, magenta);
    for n in 0..14u32 {
        let x = window.x + (seed.rotate_left(n * 3) % window.w.saturating_sub(12).max(1)) + 6;
        let y = window.y + (seed.rotate_left(n * 3 + 7) % window.h.saturating_sub(12).max(1)) + 6;
        draw_sparkle(img, x as i32, y as i32, 4, Rgba([255, 255, 255, 175]));
    }
}

fn tint_frame_overlay(frame: &mut RgbaImage, frame_id: &str) {
    let lower = frame_id.to_ascii_lowercase();
    let tint = if lower.contains("gold") || lower.contains("sun") {
        [255, 210, 96]
    } else if lower.contains("crimson") || lower.contains("ruby") || lower.contains("blood") {
        [240, 82, 108]
    } else if lower.contains("ice") || lower.contains("frost") || lower.contains("azure") {
        [110, 210, 255]
    } else if lower.contains("emerald") || lower.contains("jade") || lower.contains("forest") {
        [86, 224, 152]
    } else if lower.contains("void") || lower.contains("shadow") || lower.contains("amethyst") {
        [182, 118, 255]
    } else if lower.contains("rose") || lower.contains("sakura") || lower.contains("celestial") {
        [255, 156, 206]
    } else {
        let p = palette(hash_str(frame_id));
        [
            p[0].saturating_add(70),
            p[1].saturating_add(70),
            p[2].saturating_add(70),
        ]
    };

    // Luminance-preserving tint blend (38% strength) so metallic shading & filigree stay crisp.
    for pixel in frame.pixels_mut() {
        let a = pixel.0[3];
        if a <= 16 {
            continue;
        }
        let lum = (pixel.0[0] as f32 * 0.299
            + pixel.0[1] as f32 * 0.587
            + pixel.0[2] as f32 * 0.114)
            / 255.0;
        let tr = (tint[0] as f32 * (0.25 + lum * 0.95)).min(255.0);
        let tg = (tint[1] as f32 * (0.25 + lum * 0.95)).min(255.0);
        let tb = (tint[2] as f32 * (0.25 + lum * 0.95)).min(255.0);
        pixel.0[0] = (pixel.0[0] as f32 * 0.62 + tr * 0.38).round() as u8;
        pixel.0[1] = (pixel.0[1] as f32 * 0.62 + tg * 0.38).round() as u8;
        pixel.0[2] = (pixel.0[2] as f32 * 0.62 + tb * 0.38).round() as u8;
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FilterKind {
    None,
    Warm,
    Cool,
    Gray,
    Vivid,
    Holo,
}

fn filter_kind(id: &str) -> FilterKind {
    let id = id.to_ascii_lowercase();
    if id.contains("holo") || id.contains("shiny") {
        FilterKind::Holo
    } else if id.contains("warm") || id.contains("gold") || id.contains("sepia") {
        FilterKind::Warm
    } else if id.contains("cool") || id.contains("ice") || id.contains("blue") {
        FilterKind::Cool
    } else if id.contains("gray") || id.contains("grey") || id.contains("noir") {
        FilterKind::Gray
    } else if id.contains("vivid") || id.contains("neon") {
        FilterKind::Vivid
    } else {
        match hash_str(&id) % 5 {
            0 => FilterKind::Warm,
            1 => FilterKind::Cool,
            2 => FilterKind::Gray,
            3 => FilterKind::Vivid,
            _ => FilterKind::Holo,
        }
    }
}

fn apply_filter_in_rect(img: &mut RgbaImage, rect: Rect, filter_id: &str) {
    let kind = filter_kind(filter_id);
    if kind == FilterKind::None {
        return;
    }
    let x_end = (rect.x + rect.w).min(img.width());
    let y_end = (rect.y + rect.h).min(img.height());
    for y in rect.y..y_end {
        for x in rect.x..x_end {
            let pixel = img.get_pixel_mut(x, y);
            let [r, g, b, a] = pixel.0;
            let (nr, ng, nb) = match kind {
                FilterKind::None => (r, g, b),
                FilterKind::Warm => (sat(r as i32 + 22), g, sat(b as i32 - 16)),
                FilterKind::Cool => (sat(r as i32 - 14), g, sat(b as i32 + 24)),
                FilterKind::Gray => {
                    let y = ((r as u16) * 30 + (g as u16) * 59 + (b as u16) * 11) / 100;
                    (y as u8, y as u8, y as u8)
                }
                FilterKind::Vivid => (
                    sat((r as i32 - 128) * 13 / 10 + 128),
                    sat((g as i32 - 128) * 13 / 10 + 128),
                    sat((b as i32 - 128) * 13 / 10 + 128),
                ),
                FilterKind::Holo => {
                    let shift = ((x + y) % 48) as i32;
                    (
                        sat(r as i32 + shift - 16),
                        sat(g as i32 + 8),
                        sat(b as i32 + (24 - shift)),
                    )
                }
            };
            *pixel = Rgba([nr, ng, nb, a]);
        }
    }
}

fn has_transparent_corners(img: &RgbaImage) -> bool {
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return false;
    }
    let corners = [
        img.get_pixel(0, 0).0[3],
        img.get_pixel(w - 1, 0).0[3],
        img.get_pixel(0, h - 1).0[3],
        img.get_pixel(w - 1, h - 1).0[3],
    ];
    corners.iter().any(|&a| a < 240)
}

fn draw_centered_outlined(
    fonts: &Fonts,
    img: &mut RgbaImage,
    text: &str,
    center_x: i32,
    y: i32,
    scale: PxScale,
    fill: [u8; 3],
    outline: OutlineMode,
    bold: bool,
) {
    if text.is_empty() {
        return;
    }
    let (tw, _) = text_size(scale, &fonts.regular, text);
    let x = center_x - (tw as i32) / 2;

    // Soft drop shadow for fantasy display depth
    draw_text_mut(
        img,
        Rgba([0, 0, 0, 175]),
        x + 1,
        y + 2,
        scale,
        &fonts.regular,
        text,
    );

    let outline_color = match outline {
        OutlineMode::None => None,
        OutlineMode::Black => Some(Rgba([8, 6, 14, 245])),
        OutlineMode::White => Some(Rgba([255, 255, 255, 245])),
    };
    if let Some(color) = outline_color {
        for dy in -1..=1 {
            for dx in -1..=1 {
                if dx == 0 && dy == 0 {
                    continue;
                }
                draw_text_mut(img, color, x + dx, y + dy, scale, &fonts.regular, text);
            }
        }
    }

    let fg = Rgba([fill[0], fill[1], fill[2], 255]);
    draw_text_mut(img, fg, x, y, scale, &fonts.regular, text);
    if bold {
        draw_text_mut(img, Rgba([fill[0], fill[1], fill[2], 190]), x + 1, y, scale, &fonts.regular, text);
    }
}

fn fit_text(font: &FontArc, scale: PxScale, text: &str, max_w: u32) -> String {
    if text.is_empty() {
        return String::new();
    }
    if text_size(scale, font, text).0 <= max_w {
        return text.to_string();
    }
    let mut kept: String = text.chars().take(48).collect();
    while kept.chars().count() > 1 && text_size(scale, font, &format!("{kept}...")).0 > max_w {
        kept.pop();
    }
    format!("{kept}...")
}

pub fn cover(src: &RgbaImage, w: u32, h: u32) -> RgbaImage {
    let (sw, sh) = src.dimensions();
    if sw == 0 || sh == 0 {
        return RgbaImage::from_pixel(w, h, Rgba([20, 16, 28, 255]));
    }
    let scale = (w as f32 / sw as f32).max(h as f32 / sh as f32);
    let nw = ((sw as f32) * scale).ceil().max(1.0) as u32;
    let nh = ((sh as f32) * scale).ceil().max(1.0) as u32;
    let resized = image::imageops::resize(src, nw, nh, image::imageops::FilterType::Triangle);
    let x = nw.saturating_sub(w) / 2;
    // Slight top bias keeps character heads/faces framed cleanly inside the fantasy window.
    let y = nh.saturating_sub(h) / 5;
    image::imageops::crop_imm(&resized, x, y, w, h).to_image()
}

pub fn contain(src: &RgbaImage, max_w: u32, max_h: u32) -> RgbaImage {
    let (sw, sh) = src.dimensions();
    if sw == 0 || sh == 0 {
        return RgbaImage::new(1, 1);
    }
    let scale = (max_w as f32 / sw as f32).min(max_h as f32 / sh as f32);
    let nw = ((sw as f32) * scale).round().max(1.0) as u32;
    let nh = ((sh as f32) * scale).round().max(1.0) as u32;
    image::imageops::resize(src, nw, nh, image::imageops::FilterType::Triangle)
}

pub fn draw_sparkle(img: &mut RgbaImage, cx: i32, cy: i32, arm: i32, color: Rgba<u8>) {
    if arm <= 0 || color.0[3] == 0 {
        return;
    }
    let (w, h) = (img.width() as i32, img.height() as i32);
    for d in -arm..=arm {
        let falloff = 1.0 - (d.abs() as f32 / (arm as f32 + 0.5));
        let alpha = (color.0[3] as f32 * falloff * falloff).round() as u8;
        if alpha == 0 {
            continue;
        }
        let px = Rgba([color.0[0], color.0[1], color.0[2], alpha]);
        if cx + d >= 0 && cx + d < w && cy >= 0 && cy < h {
            blend_additive(img, (cx + d) as u32, cy as u32, px);
        }
        if d != 0 && cx >= 0 && cx < w && cy + d >= 0 && cy + d < h {
            blend_additive(img, cx as u32, (cy + d) as u32, px);
        }
    }
    // Bright white core pixel
    if cx >= 0 && cx < w && cy >= 0 && cy < h {
        blend_additive(img, cx as u32, cy as u32, Rgba([255, 255, 255, color.0[3]]));
    }
}

pub fn blit_alpha(dest: &mut RgbaImage, src: &RgbaImage, ox: u32, oy: u32) {
    let dw = dest.width();
    let dh = dest.height();
    for (x, y, pixel) in src.enumerate_pixels() {
        let a = pixel.0[3];
        if a == 0 {
            continue;
        }
        let dx = ox + x;
        let dy = oy + y;
        if dx < dw && dy < dh {
            blend_pixel(dest, dx, dy, *pixel);
        }
    }
}

pub fn blit(dest: &mut RgbaImage, src: &RgbaImage, ox: u32, oy: u32) {
    let dw = dest.width();
    let dh = dest.height();
    for (x, y, pixel) in src.enumerate_pixels() {
        let dx = ox + x;
        let dy = oy + y;
        if dx < dw && dy < dh {
            dest.put_pixel(dx, dy, *pixel);
        }
    }
}

pub fn hollow_rect(img: &mut RgbaImage, x: u32, y: u32, w: u32, h: u32, t: u32, color: Rgba<u8>) {
    fill_rect(img, x as i32, y as i32, w as i32, t as i32, color);
    fill_rect(img, x as i32, (y + h.saturating_sub(t)) as i32, w as i32, t as i32, color);
    fill_rect(img, x as i32, y as i32, t as i32, h as i32, color);
    fill_rect(img, (x + w.saturating_sub(t)) as i32, y as i32, t as i32, h as i32, color);
}

pub fn fill_rect(img: &mut RgbaImage, x0: i32, y0: i32, w: i32, h: i32, color: Rgba<u8>) {
    if w <= 0 || h <= 0 {
        return;
    }
    let iw = img.width() as i32;
    let ih = img.height() as i32;
    for y in y0.max(0)..(y0 + h).min(ih) {
        for x in x0.max(0)..(x0 + w).min(iw) {
            blend_pixel(img, x as u32, y as u32, color);
        }
    }
}

fn fill_rounded_rect(
    img: &mut RgbaImage,
    x0: u32,
    y0: u32,
    w: u32,
    h: u32,
    radius: u32,
    color: Rgba<u8>,
) {
    let r = radius.min(w / 2).min(h / 2) as f32;
    let x1 = (x0 + w).min(img.width());
    let y1 = (y0 + h).min(img.height());
    for y in y0..y1 {
        for x in x0..x1 {
            let lx = (x - x0) as f32;
            let ly = (y - y0) as f32;
            let rx = (w as f32 - 1.0) - lx;
            let ry = (h as f32 - 1.0) - ly;
            let cx = lx.min(rx);
            let cy = ly.min(ry);
            if cx < r && cy < r {
                let dx = r - cx;
                let dy = r - cy;
                if dx * dx + dy * dy > r * r {
                    continue;
                }
            }
            blend_pixel(img, x, y, color);
        }
    }
}

#[inline]
pub fn blend_pixel(img: &mut RgbaImage, x: u32, y: u32, src: Rgba<u8>) {
    let a = src.0[3] as u32;
    if a == 0 {
        return;
    }
    if a == 255 {
        img.put_pixel(x, y, src);
        return;
    }
    let dst = img.get_pixel(x, y).0;
    let da = dst[3] as u32;
    if da == 0 {
        img.put_pixel(x, y, src);
        return;
    }
    let inv = 255 - a;
    let out_a = a + (da * inv + 127) / 255;
    if out_a == 0 {
        return;
    }
    let mix = |s: u8, d: u8| {
        let num = s as u32 * a * 255 + d as u32 * da * inv;
        (num / (out_a * 255)).min(255) as u8
    };
    img.put_pixel(
        x,
        y,
        Rgba([mix(src.0[0], dst[0]), mix(src.0[1], dst[1]), mix(src.0[2], dst[2]), out_a as u8]),
    );
}

#[inline]
pub fn blend_additive(img: &mut RgbaImage, x: u32, y: u32, src: Rgba<u8>) {
    let a = src.0[3] as u32;
    if a == 0 {
        return;
    }
    let dst = img.get_pixel_mut(x, y);
    dst.0[0] = (dst.0[0] as u32 + (src.0[0] as u32 * a) / 255).min(255) as u8;
    dst.0[1] = (dst.0[1] as u32 + (src.0[1] as u32 * a) / 255).min(255) as u8;
    dst.0[2] = (dst.0[2] as u32 + (src.0[2] as u32 * a) / 255).min(255) as u8;
}

pub fn palette(seed: u32) -> [u8; 3] {
    [
        40 + (seed & 0xff) as u8 / 2,
        30 + ((seed >> 8) & 0xff) as u8 / 2,
        60 + ((seed >> 16) & 0xff) as u8 / 2,
    ]
}

pub fn hash_str(value: &str) -> u32 {
    let mut hash = 2166136261u32;
    for byte in value.as_bytes() {
        hash ^= *byte as u32;
        hash = hash.wrapping_mul(16777619);
    }
    hash
}

pub fn lerp(a: u8, b: u8, t: f32) -> u8 {
    (a as f32 + (b as f32 - a as f32) * t).round() as u8
}

pub fn sat(v: i32) -> u8 {
    v.clamp(0, 255) as u8
}
