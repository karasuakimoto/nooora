use std::f32::consts::TAU;

use image::{Rgba, RgbaImage};

use crate::engine::renderer::assets::{Rect, CARD_H, CARD_W};
use crate::engine::renderer::compose::{
    apply_claimed_veil, blend_additive, blit_alpha, draw_sparkle, PreparedCard,
};
use crate::models::RarityTier;

/// Renders one animated frame at normalized phase `phase ∈ [0.0, 1.0)`.
pub fn render_animated_frame(card: &PreparedCard, phase: f32) -> RgbaImage {
    let mut img = card.base_canvas.clone();
    let w = card.geom.window;

    // 1. 3D Parallax shift inside the portrait window (before frame overlay)
    if card.rarity == RarityTier::ThreeD {
        if let Some(ref over) = card.parallax_portrait {
            apply_3d_parallax(&mut img, over, w, phase);
        }
    }

    // 2. Under-frame rarity lighting & particles (sit inside the fantasy portrait glass)
    match card.rarity {
        RarityTier::Standard => {}
        RarityTier::Rare => paint_rare_under_frame(&mut img, w, card.seed, phase),
        RarityTier::Shiny => paint_shiny_under_frame(&mut img, w, card.seed, phase),
        RarityTier::ThreeD => paint_3d_under_frame(&mut img, w, card.seed, phase),
        RarityTier::Event => paint_event_under_frame(&mut img, w, card.seed, phase),
    }

    // 3. Fantasy frame overlay
    blit_alpha(&mut img, &card.frame_layer, 0, 0);

    // 4. Over-frame rim glints, floating sparks, & celestial halo accents
    match card.rarity {
        RarityTier::Standard => {}
        RarityTier::Rare => paint_rare_over_frame(&mut img, w, card.seed, phase),
        RarityTier::Shiny => paint_shiny_over_frame(&mut img, card.seed, phase),
        RarityTier::ThreeD => paint_3d_over_frame(&mut img, w, card.seed, phase),
        RarityTier::Event => paint_event_over_frame(&mut img, w, card.seed, phase),
    }

    // 5. Crisp static nameplate & typography on top
    blit_alpha(&mut img, &card.overlay_layer, 0, 0);

    if card.claimed {
        apply_claimed_veil(&mut img);
        if let Some(ref stamp) = card.claimed_stamp {
            blit_alpha(&mut img, stamp, 0, 0);
        }
    }

    img
}

/// Rare (Arcane Sapphire): pulsing mana rim glow + 14 rising sapphire mana embers.
fn paint_rare_under_frame(img: &mut RgbaImage, w: Rect, seed: u32, phase: f32) {
    let pulse = 0.55 + 0.45 * (phase * TAU).sin();
    let x1 = (w.x + w.w).min(CARD_W);
    let y1 = (w.y + w.h).min(CARD_H);

    // Inner arcane border aura (12px soft inner glow)
    let rim = 14i32;
    for y in w.y..y1 {
        let dy = (y - w.y).min(y1 - 1 - y) as i32;
        for x in w.x..x1 {
            let dx = (x - w.x).min(x1 - 1 - x) as i32;
            let edge = dx.min(dy);
            if edge < rim {
                let f = 1.0 - (edge as f32 / rim as f32);
                let a = (f * f * 105.0 * pulse) as u8;
                blend_additive(img, x, y, Rgba([72, 168, 255, a]));
            }
        }
    }

    // Gentle diagonal crystalline sheen sweep
    let sweep = -0.3 + phase * 1.6;
    for y in w.y..y1 {
        let ny = (y - w.y) as f32 / w.h.max(1) as f32;
        for x in w.x..x1 {
            let nx = (x - w.x) as f32 / w.w.max(1) as f32;
            let diag = (nx * 0.75 + ny * 0.45) - sweep;
            let dist = diag.abs();
            if dist < 0.085 {
                let band = 1.0 - dist / 0.085;
                let a = (band * band * 52.0) as u8;
                blend_additive(img, x, y, Rgba([160, 224, 255, a]));
            }
        }
    }

    // 14 rising arcane mana embers
    for i in 0..14u32 {
        let s = seed.wrapping_mul(2654435761).rotate_left(i * 5 + 3);
        let base_x = (s & 0xfff) as f32 / 4096.0;
        let base_y = ((s >> 12) & 0xfff) as f32 / 4096.0;
        let y_norm = (base_y - phase).rem_euclid(1.0);
        let sway = ((phase * TAU) + i as f32 * 0.9).sin() * 6.0;
        let px = w.x as f32 + base_x * w.w as f32 + sway;
        let py = w.y as f32 + y_norm * w.h as f32;
        let twinkle = (0.35 + 0.65 * ((phase * TAU + i as f32 * 1.3).sin() * 0.5 + 0.5)) * 195.0;
        draw_ember(img, px as i32, py as i32, 3, Rgba([96, 196, 255, twinkle as u8]));
    }
}

fn paint_rare_over_frame(img: &mut RgbaImage, w: Rect, _seed: u32, phase: f32) {
    // Twinkling glints on the 4 corner sapphire gems
    let corners = [(26, 26), (CARD_W as i32 - 26, 26), (26, CARD_H as i32 - 26), (CARD_W as i32 - 26, CARD_H as i32 - 26)];
    for (idx, (cx, cy)) in corners.iter().enumerate() {
        let wave = ((phase * TAU) + idx as f32 * 1.57).sin();
        if wave > 0.15 {
            let a = ((wave - 0.15) / 0.85 * 220.0) as u8;
            draw_sparkle(img, *cx, *cy, 7, Rgba([130, 220, 255, a]));
        }
    }
    // Top crest diamond glint
    let top_pulse = (0.5 + 0.5 * (phase * TAU).cos()).powi(2);
    draw_sparkle(
        img,
        CARD_W as i32 / 2,
        w.y.saturating_sub(14) as i32,
        8,
        Rgba([170, 235, 255, (top_pulse * 225.0) as u8]),
    );
}

/// Shiny (Gilded Solar Foil): prismatic diagonal holographic sheen + warm gold radiance.
fn paint_shiny_under_frame(img: &mut RgbaImage, w: Rect, seed: u32, phase: f32) {
    let x1 = (w.x + w.w).min(CARD_W);
    let y1 = (w.y + w.h).min(CARD_H);

    // Dual sweeping diagonal holographic foil ribbons (seamless periodic loop)
    for y in w.y..y1 {
        let ny = (y - w.y) as f32 / w.h.max(1) as f32;
        for x in w.x..x1 {
            let nx = (x - w.x) as f32 / w.w.max(1) as f32;
            let u = (nx * 0.85 + ny * 0.55 - phase).rem_euclid(1.0);
            let dist = (u - 0.5).abs();
            if dist < 0.14 {
                let band = 1.0 - (dist / 0.14);
                let strength = band * band;
                let hue = (nx * 1.4 + ny * 0.8 + phase * 2.0).rem_euclid(1.0);
                let [hr, hg, hb] = rainbow_gold_rgb(hue);
                let a = (strength * 118.0) as u8;
                blend_additive(img, x, y, Rgba([hr, hg, hb, a]));
            }
            // Secondary narrow hot-gold specular highlight right in the ribbon core
            if dist < 0.035 {
                let core = 1.0 - (dist / 0.035);
                blend_additive(img, x, y, Rgba([255, 245, 196, (core * 110.0) as u8]));
            }
        }
    }

    // 10 twinkling 4-point solar star sparkles inside portrait
    for i in 0..10u32 {
        let s = seed.wrapping_mul(1103515245).rotate_left(i * 7 + 5);
        let px = w.x as i32 + 16 + ((s & 0xffff) as i32 % (w.w.saturating_sub(32).max(1) as i32));
        let py = w.y as i32 + 16 + (((s >> 16) & 0xffff) as i32 % (w.h.saturating_sub(32).max(1) as i32));
        let wave = ((phase * TAU + i as f32 * 0.72).sin() * 0.5 + 0.5).powi(3);
        if wave > 0.12 {
            let arm = 4 + (wave * 6.0) as i32;
            draw_sparkle(img, px, py, arm, Rgba([255, 224, 118, (wave * 245.0) as u8]));
        }
    }
}

fn paint_shiny_over_frame(img: &mut RgbaImage, _seed: u32, phase: f32) {
    // Sunburst top crest shimmer + gilded corner sparkles
    let glint_pts = [
        (CARD_W as i32 / 2, 24, 11),
        (32, 32, 8),
        (CARD_W as i32 - 32, 32, 8),
        (34, CARD_H as i32 - 36, 7),
        (CARD_W as i32 - 34, CARD_H as i32 - 36, 7),
    ];
    for (idx, (gx, gy, max_arm)) in glint_pts.iter().enumerate() {
        let w = ((phase * TAU + idx as f32 * 1.15).sin() * 0.5 + 0.5).powi(2);
        if w > 0.2 {
            draw_sparkle(
                img,
                *gx,
                *gy,
                ((*max_arm as f32) * w).round() as i32,
                Rgba([255, 232, 132, (w * 245.0) as u8]),
            );
        }
    }
}

/// 3D (Amethyst Dimensional Rift): smooth elliptical parallax shift + cyan/magenta holo rim + crystal motes.
fn apply_3d_parallax(img: &mut RgbaImage, over: &RgbaImage, w: Rect, phase: f32) {
    let angle = phase * TAU;
    let dx = (angle.sin() * 5.0).round() as i32;
    let dy = (angle.cos() * 3.0).round() as i32;
    let pad_x = (over.width().saturating_sub(w.w) / 2) as i32;
    let pad_y = (over.height().saturating_sub(w.h) / 2) as i32;

    let x_end = (w.x + w.w).min(CARD_W);
    let y_end = (w.y + w.h).min(CARD_H);
    for y in w.y..y_end {
        let sy = ((y - w.y) as i32 + pad_y + dy).clamp(0, over.height() as i32 - 1) as u32;
        for x in w.x..x_end {
            let sx = ((x - w.x) as i32 + pad_x + dx).clamp(0, over.width() as i32 - 1) as u32;
            let p = *over.get_pixel(sx, sy);
            if p.0[3] == 255 {
                img.put_pixel(x, y, p);
            } else if p.0[3] > 0 {
                crate::engine::renderer::compose::blend_pixel(img, x, y, p);
            }
        }
    }
}

fn paint_3d_under_frame(img: &mut RgbaImage, w: Rect, seed: u32, phase: f32) {
    let angle = phase * TAU;
    let x1 = (w.x + w.w).min(CARD_W);
    let y1 = (w.y + w.h).min(CARD_H);

    // Chromatic dimensional rift rim (alternating cyan-left / amethyst-right glow as card tilts)
    let tilt = angle.sin();
    let rim = 16i32;
    for y in w.y..y1 {
        for x in w.x..x1 {
            let dl = (x - w.x) as i32;
            let dr = (x1 - 1 - x) as i32;
            if dl < rim {
                let f = 1.0 - dl as f32 / rim as f32;
                let a = (f * f * (65.0 + 45.0 * tilt.max(0.0))) as u8;
                blend_additive(img, x, y, Rgba([72, 232, 255, a]));
            }
            if dr < rim {
                let f = 1.0 - dr as f32 / rim as f32;
                let a = (f * f * (65.0 + 45.0 * (-tilt).max(0.0))) as u8;
                blend_additive(img, x, y, Rgba([212, 92, 255, a]));
            }
        }
    }

    // 12 orbiting dimensional crystal motes
    for i in 0..12u32 {
        let s = seed.wrapping_mul(1664525).rotate_left(i * 5 + 1);
        let bx = (s & 0xfff) as f32 / 4096.0;
        let by = ((s >> 12) & 0xfff) as f32 / 4096.0;
        let orbit_x = (angle + i as f32 * 0.85).cos() * 9.0;
        let orbit_y = (angle + i as f32 * 0.85).sin() * 6.0;
        let px = (w.x as f32 + bx * w.w as f32 + orbit_x) as i32;
        let py = (w.y as f32 + by * w.h as f32 + orbit_y) as i32;
        let color = if i % 2 == 0 {
            Rgba([112, 236, 255, 190])
        } else {
            Rgba([214, 128, 255, 190])
        };
        draw_ember(img, px, py, 3, color);
    }
}

fn paint_3d_over_frame(img: &mut RgbaImage, _w: Rect, _seed: u32, phase: f32) {
    let angle = phase * TAU;
    let p_cyan = (0.45 + 0.55 * (angle.sin() * 0.5 + 0.5)) * 225.0;
    let p_violet = (0.45 + 0.55 * (angle.cos() * 0.5 + 0.5)) * 225.0;
    // Top levitating prism crest + 4 corner amethyst clusters
    draw_sparkle(img, CARD_W as i32 / 2, 28, 10, Rgba([164, 240, 255, p_cyan as u8]));
    draw_sparkle(img, 26, 26, 7, Rgba([218, 134, 255, p_violet as u8]));
    draw_sparkle(img, CARD_W as i32 - 26, 26, 7, Rgba([120, 236, 255, p_cyan as u8]));
    draw_sparkle(img, 26, CARD_H as i32 - 26, 7, Rgba([120, 236, 255, p_cyan as u8]));
    draw_sparkle(img, CARD_W as i32 - 26, CARD_H as i32 - 26, 7, Rgba([218, 134, 255, p_violet as u8]));
}

/// Event (Celestial Mythic): crimson-gold aurora waves + radiant halo + 18 starlight sparks.
fn paint_event_under_frame(img: &mut RgbaImage, w: Rect, seed: u32, phase: f32) {
    let angle = phase * TAU;
    let x1 = (w.x + w.w).min(CARD_W);
    let y1 = (w.y + w.h).min(CARD_H);
    let cx = (w.x + w.w / 2) as f32;
    let cy = (w.y + w.h / 2) as f32;

    // Undulating celestial rose-gold & crimson aurora band across top + radiant halo glow
    for y in w.y..y1 {
        let ny = (y - w.y) as f32 / w.h.max(1) as f32;
        for x in w.x..x1 {
            let nx = (x - w.x) as f32 / w.w.max(1) as f32;
            // Top aurora wave
            if ny < 0.42 {
                let wave = 0.14 + 0.08 * (nx * TAU * 1.5 + angle).sin() + 0.04 * (nx * TAU * 3.0 - angle).cos();
                let dist = (ny - wave).abs();
                if dist < 0.14 {
                    let f = 1.0 - dist / 0.14;
                    let a = (f * f * 105.0) as u8;
                    let mix = (nx + phase).rem_euclid(1.0);
                    let r = 255u8;
                    let g = (95.0 + 115.0 * (mix * TAU).sin().abs()) as u8;
                    let b = (135.0 + 75.0 * (mix * TAU).cos().abs()) as u8;
                    blend_additive(img, x, y, Rgba([r, g, b, a]));
                }
            }
            // Soft ethereal pulsing mythic halo aura around portrait center
            let dx = x as f32 - cx;
            let dy = y as f32 - cy;
            let r = (dx * dx + dy * dy).sqrt();
            let halo_r = (w.w as f32) * (0.40 + 0.03 * angle.sin());
            let dr = (r - halo_r).abs();
            if dr < 14.0 {
                let f = 1.0 - dr / 14.0;
                let a = (f * f * f * 40.0 * (0.65 + 0.35 * angle.cos())) as u8;
                blend_additive(img, x, y, Rgba([255, 206, 130, a]));
            }
        }
    }

    // 18 rising celestial starlight sparks
    for i in 0..18u32 {
        let s = seed.wrapping_mul(2246822519).rotate_left(i * 5 + 2);
        let bx = (s & 0xfff) as f32 / 4096.0;
        let by = ((s >> 12) & 0xfff) as f32 / 4096.0;
        let y_norm = (by - phase).rem_euclid(1.0);
        let sway = (angle + i as f32 * 0.7).sin() * 5.0;
        let px = (w.x as f32 + bx * w.w as f32 + sway) as i32;
        let py = (w.y as f32 + y_norm * w.h as f32) as i32;
        let twinkle = ((angle + i as f32 * 1.1).sin() * 0.5 + 0.5).powi(2);
        let col = if i % 3 == 0 {
            Rgba([255, 240, 175, (twinkle * 240.0) as u8])
        } else {
            Rgba([255, 118, 158, (twinkle * 225.0) as u8])
        };
        if i % 3 == 0 {
            draw_sparkle(img, px, py, 5, col);
        } else {
            draw_ember(img, px, py, 3, col);
        }
    }
}

fn paint_event_over_frame(img: &mut RgbaImage, _w: Rect, _seed: u32, phase: f32) {
    let angle = phase * TAU;
    let crown_pulse = (0.55 + 0.45 * angle.sin()).powi(2);
    // Glowing ruby crown crest + angelic wing tips + 4 ruby corner gems
    draw_sparkle(img, CARD_W as i32 / 2, 34, 12, Rgba([255, 224, 152, (crown_pulse * 250.0) as u8]));
    let wing_a = ((0.45 + 0.55 * angle.cos()) * 215.0) as u8;
    draw_sparkle(img, 116, 26, 7, Rgba([255, 244, 224, wing_a]));
    draw_sparkle(img, CARD_W as i32 - 116, 26, 7, Rgba([255, 244, 224, wing_a]));
    let corners = [
        (32, 34),
        (CARD_W as i32 - 32, 34),
        (32, CARD_H as i32 - 34),
        (CARD_W as i32 - 32, CARD_H as i32 - 34),
    ];
    for (idx, (cx, cy)) in corners.iter().enumerate() {
        let w = ((angle + idx as f32 * 1.57).sin() * 0.5 + 0.5).powi(2);
        if w > 0.15 {
            draw_sparkle(img, *cx, *cy, 8, Rgba([255, 136, 162, (w * 235.0) as u8]));
        }
    }
}

fn draw_ember(img: &mut RgbaImage, cx: i32, cy: i32, radius: i32, color: Rgba<u8>) {
    if color.0[3] == 0 {
        return;
    }
    let (w, h) = (img.width() as i32, img.height() as i32);
    let r2 = (radius * radius) as f32;
    for dy in -radius..=radius {
        let py = cy + dy;
        if py < 0 || py >= h {
            continue;
        }
        for dx in -radius..=radius {
            let px = cx + dx;
            if px < 0 || px >= w {
                continue;
            }
            let d2 = (dx * dx + dy * dy) as f32;
            if d2 <= r2 {
                let f = 1.0 - (d2 / r2);
                let a = (color.0[3] as f32 * f * f) as u8;
                blend_additive(img, px as u32, py as u32, Rgba([color.0[0], color.0[1], color.0[2], a]));
            }
        }
    }
}

fn rainbow_gold_rgb(t: f32) -> [u8; 3] {
    // Warm golden-prismatic spectrum (gold -> rose -> cyan -> champagne gold)
    let a = t * TAU;
    let r = (225.0 + 30.0 * a.cos()).clamp(150.0, 255.0) as u8;
    let g = (195.0 + 55.0 * (a + 1.2).cos()).clamp(130.0, 255.0) as u8;
    let b = (165.0 + 85.0 * (a + 2.8).cos()).clamp(95.0, 255.0) as u8;
    [r, g, b]
}
