mod assets;
mod compose;
mod effects;
mod gif;

use image::{Rgba, RgbaImage};

use crate::error::BotError;
use crate::models::{Cosmetics, RarityTier};

pub use assets::{Fonts, CARD_H, CARD_W};

const GAP: u32 = 16;
const CARD_GIF_MAX_BYTES: usize = 1_500_000;
const DROP_GIF_MAX_BYTES: usize = 3_000_000;
/// Set to `true` to also animate drops when the highest unclaimed card is `Rare`.
const ANIMATE_RARE_DROPS: bool = false;

#[derive(Debug, Clone)]
pub struct CardFace {
    pub character_name: String,
    pub series_name: String,
    pub series_id: String,
    pub rarity: String,
    pub variant: String,
    pub print_number: Option<i32>,
    pub card_uid: Option<String>,
    pub base_png: Option<Vec<u8>>,
    pub cosmetics: Cosmetics,
    pub slot_label: Option<u8>,
    pub claimed: bool,
}

#[derive(Debug, Clone)]
pub struct RenderedAsset {
    pub bytes: Vec<u8>,
    pub filename: &'static str,
    pub is_animated: bool,
}

pub fn rarity_rgb(rarity: RarityTier) -> [u8; 3] {
    match rarity {
        RarityTier::Standard => [200, 203, 214],
        RarityTier::Rare => [59, 130, 246],
        RarityTier::Shiny => [245, 183, 49],
        RarityTier::ThreeD => [168, 85, 247],
        RarityTier::Event => [244, 63, 94],
    }
}

pub fn should_animate_drop(faces: &[CardFace; 3]) -> bool {
    faces.iter().any(|face| {
        if face.claimed {
            return false;
        }
        match RarityTier::parse(&face.rarity) {
            RarityTier::Shiny | RarityTier::ThreeD | RarityTier::Event => true,
            RarityTier::Rare => ANIMATE_RARE_DROPS,
            RarityTier::Standard => false,
        }
    })
}

pub fn render_card(fonts: &Fonts, face: &CardFace) -> Result<RenderedAsset, BotError> {
    let rarity = RarityTier::parse(&face.rarity);
    let spec = card_gif_spec(rarity);

    let Some((frame_count, delay_ms, speed)) = spec else {
        let prepared = compose::PreparedCard::build(fonts, face, false);
        let png = encode_png(&prepared.compose_static())?;
        return Ok(RenderedAsset {
            bytes: png,
            filename: "card.png",
            is_animated: false,
        });
    };

    let prepared = compose::PreparedCard::build(fonts, face, rarity == RarityTier::ThreeD);
    let mut frames = Vec::with_capacity(frame_count);
    for idx in 0..frame_count {
        let phase = idx as f32 / frame_count as f32;
        frames.push(effects::render_animated_frame(&prepared, phase));
    }
    let bytes = gif::encode_gif(frames, delay_ms, speed, CARD_GIF_MAX_BYTES)?;
    Ok(RenderedAsset {
        bytes,
        filename: "card.gif",
        is_animated: true,
    })
}

pub fn render_drop_strip(fonts: &Fonts, faces: &[CardFace; 3]) -> Result<RenderedAsset, BotError> {
    let strip_w = CARD_W * 3 + GAP * 2;
    if !should_animate_drop(faces) {
        let mut strip = RgbaImage::from_pixel(strip_w, CARD_H, Rgba([10, 8, 18, 255]));
        for (index, face) in faces.iter().enumerate() {
            let prepared = compose::PreparedCard::build(fonts, face, false);
            let card = prepared.compose_static();
            compose::blit(&mut strip, &card, (CARD_W + GAP) * index as u32, 0);
        }
        return Ok(RenderedAsset {
            bytes: encode_png(&strip)?,
            filename: "drop.png",
            is_animated: false,
        });
    }

    // Animated jackpot strip: only unclaimed high-rarity slots animate per frame;
    // Standard / claimed slots are rendered once and blitted cleanly.
    const DROP_FRAMES: usize = 10;
    const DROP_DELAY_MS: u32 = 100;
    const DROP_SPEED: i32 = 24;

    let animated_flags: [bool; 3] = std::array::from_fn(|i| {
        !faces[i].claimed
            && matches!(
                RarityTier::parse(&faces[i].rarity),
                RarityTier::Shiny | RarityTier::ThreeD | RarityTier::Event
            )
    });

    let prepared: [compose::PreparedCard; 3] = std::array::from_fn(|i| {
        let is_3d = animated_flags[i] && RarityTier::parse(&faces[i].rarity) == RarityTier::ThreeD;
        compose::PreparedCard::build(fonts, &faces[i], is_3d)
    });

    let mut base_strip = RgbaImage::from_pixel(strip_w, CARD_H, Rgba([10, 8, 18, 255]));
    for i in 0..3 {
        if !animated_flags[i] {
            let static_card = prepared[i].compose_static();
            compose::blit(&mut base_strip, &static_card, (CARD_W + GAP) * i as u32, 0);
        }
    }

    let mut frames = Vec::with_capacity(DROP_FRAMES);
    for frame_idx in 0..DROP_FRAMES {
        let phase = frame_idx as f32 / DROP_FRAMES as f32;
        let mut strip = base_strip.clone();
        for i in 0..3 {
            if animated_flags[i] {
                let card = effects::render_animated_frame(&prepared[i], phase);
                compose::blit(&mut strip, &card, (CARD_W + GAP) * i as u32, 0);
            }
        }
        frames.push(strip);
    }

    let bytes = gif::encode_gif(frames, DROP_DELAY_MS, DROP_SPEED, DROP_GIF_MAX_BYTES)?;
    Ok(RenderedAsset {
        bytes,
        filename: "drop.gif",
        is_animated: true,
    })
}

fn card_gif_spec(rarity: RarityTier) -> Option<(usize, u32, i32)> {
    match rarity {
        RarityTier::Standard => None,
        RarityTier::Rare => Some((10, 110, 20)),
        RarityTier::Shiny => Some((12, 90, 20)),
        RarityTier::ThreeD => Some((14, 85, 20)),
        RarityTier::Event => Some((14, 80, 18)),
    }
}

pub fn encode_png(img: &RgbaImage) -> Result<Vec<u8>, BotError> {
    let mut bytes = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new_with_quality(
        &mut bytes,
        image::codecs::png::CompressionType::Fast,
        image::codecs::png::FilterType::Sub,
    );
    use image::ImageEncoder;
    encoder
        .write_image(
            img.as_raw(),
            img.width(),
            img.height(),
            image::ExtendedColorType::Rgba8,
        )
        .map_err(BotError::from)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::OutlineMode;

    fn sample(name: &str, rarity: &str) -> CardFace {
        CardFace {
            character_name: name.into(),
            series_name: "Naruto".into(),
            series_id: "086c62".into(),
            rarity: rarity.into(),
            variant: rarity.into(),
            print_number: Some(7),
            card_uid: Some("Ab12Cd34".into()),
            base_png: None,
            cosmetics: Cosmetics {
                frame_id: None,
                filter_id: None,
                effect_3d_id: None,
                font_family: None,
                text_color_hex: None,
                outline_mode: OutlineMode::Black,
            },
            slot_label: None,
            claimed: false,
        }
    }

    #[test]
    fn standard_renders_png_and_higher_rarities_render_animated_gifs() {
        let fonts = Fonts::load().unwrap();

        let std_card = render_card(&fonts, &sample("Rock Lee", "standard")).unwrap();
        assert!(!std_card.is_animated);
        assert_eq!(std_card.filename, "card.png");
        assert!(std_card.bytes.starts_with(b"\x89PNG"));

        for rarity in ["rare", "shiny", "3d", "event"] {
            let asset = render_card(&fonts, &sample("Naruto Uzumaki", rarity)).unwrap();
            assert!(asset.is_animated, "{rarity} should be animated");
            assert_eq!(asset.filename, "card.gif");
            assert!(asset.bytes.starts_with(b"GIF89a"), "{rarity} should emit GIF89a");
            assert!(
                asset.bytes.len() <= CARD_GIF_MAX_BYTES,
                "{rarity} GIF too large: {} bytes",
                asset.bytes.len()
            );
        }
    }

    #[test]
    fn drop_strip_animates_only_when_unclaimed_high_rarity_present() {
        let fonts = Fonts::load().unwrap();

        let normal_faces = [
            sample("A", "standard"),
            sample("B", "rare"),
            sample("C", "standard"),
        ];
        assert!(!should_animate_drop(&normal_faces));
        let static_strip = render_drop_strip(&fonts, &normal_faces).unwrap();
        assert!(!static_strip.is_animated);
        assert_eq!(static_strip.filename, "drop.png");
        assert!(static_strip.bytes.starts_with(b"\x89PNG"));

        let jackpot_faces = [
            sample("A", "standard"),
            sample("B", "shiny"),
            sample("C", "event"),
        ];
        assert!(should_animate_drop(&jackpot_faces));
        let anim_strip = render_drop_strip(&fonts, &jackpot_faces).unwrap();
        assert!(anim_strip.is_animated);
        assert_eq!(anim_strip.filename, "drop.gif");
        assert!(anim_strip.bytes.starts_with(b"GIF89a"));
        assert!(anim_strip.bytes.len() <= DROP_GIF_MAX_BYTES);

        let mut claimed_jackpot = jackpot_faces.clone();
        claimed_jackpot[1].claimed = true;
        claimed_jackpot[2].claimed = true;
        assert!(!should_animate_drop(&claimed_jackpot));
    }

    #[test]
    fn renders_opaque_and_transparent_base_artwork_with_cosmetics() {
        let fonts = Fonts::load().unwrap();

        let opaque_png =
            encode_png(&RgbaImage::from_pixel(200, 300, Rgba([220, 40, 80, 255]))).unwrap();
        let mut opaque_face = sample("Ahri", "standard");
        opaque_face.base_png = Some(opaque_png);
        opaque_face.cosmetics = Cosmetics {
            frame_id: Some("frame_gold_1".into()),
            filter_id: Some("filter_holo".into()),
            effect_3d_id: Some("effect_3d_1".into()),
            font_family: Some("font_1".into()),
            text_color_hex: Some("#ffe28a".into()),
            outline_mode: OutlineMode::Black,
        };
        let rendered_opaque = render_card(&fonts, &opaque_face).unwrap();
        assert!(rendered_opaque.bytes.starts_with(b"\x89PNG"));

        let mut cutout = RgbaImage::from_pixel(200, 200, Rgba([0, 0, 0, 0]));
        for y in 40..160 {
            for x in 40..160 {
                cutout.put_pixel(x, y, Rgba([255, 220, 60, 255]));
            }
        }
        let cutout_png = encode_png(&cutout).unwrap();
        let mut cutout_face = sample("Pikachu", "3d");
        cutout_face.base_png = Some(cutout_png);
        let rendered_cutout = render_card(&fonts, &cutout_face).unwrap();
        assert!(rendered_cutout.bytes.starts_with(b"GIF89a"));
    }

    #[test]
    fn animated_3d_cutout_does_not_bake_static_ghost_into_base_canvas() {
        let fonts = Fonts::load().unwrap();
        let mut cutout = RgbaImage::from_pixel(200, 200, Rgba([0, 0, 0, 0]));
        for y in 40..160 {
            for x in 40..160 {
                cutout.put_pixel(x, y, Rgba([255, 220, 60, 255]));
            }
        }
        let cutout_png = encode_png(&cutout).unwrap();

        let mut with_cutout = sample("Pikachu", "3d");
        with_cutout.base_png = Some(cutout_png);
        let without_cutout = sample("Pikachu", "3d");

        let p_with = compose::PreparedCard::build(&fonts, &with_cutout, true);
        let p_without = compose::PreparedCard::build(&fonts, &without_cutout, true);

        assert!(p_with.parallax_portrait.is_some());
        assert_eq!(p_with.base_canvas.as_raw(), p_without.base_canvas.as_raw());
    }

    #[test]
    fn renders_multibyte_unicode_names_without_panicking() {
        let fonts = Fonts::load().unwrap();
        let mut face = sample("葬送のフリーレン・超長い名前のテストキャラクター名", "event");
        face.series_name = "魔法少女まどか☆マギカ・外伝シリーズ長いタイトル".into();
        let asset = render_card(&fonts, &face).unwrap();
        assert!(asset.bytes.starts_with(b"GIF89a"));
    }

    #[test]
    #[ignore = "writes sample rendered PNG/GIF previews to NOOORA_PREVIEW_DIR for visual inspection"]
    fn render_visual_previews() {
        let dir = std::env::var("NOOORA_PREVIEW_DIR").expect("set NOOORA_PREVIEW_DIR");
        let fonts = Fonts::load().unwrap();
        // Rich gradient portrait mock with bright character silhouette so frame & text alignment are clearly visible
        let mut portrait = RgbaImage::new(320, 440);
        for (x, y, px) in portrait.enumerate_pixels_mut() {
            let nx = x as f32 / 320.0;
            let ny = y as f32 / 440.0;
            let r = (36.0 + 140.0 * (1.0 - ny) * (0.5 + 0.5 * (nx * 4.0).sin())) as u8;
            let g = (24.0 + 95.0 * (1.0 - (nx - 0.5).abs() * 1.5).max(0.0)) as u8;
            let b = (68.0 + 160.0 * ny) as u8;
            *px = Rgba([r, g, b, 255]);
        }
        let portrait_png = encode_png(&portrait).unwrap();

        let specs = [
            ("standard", "Rock Lee", "Naruto", "086c62", 42),
            ("rare", "Kakashi Hatake", "Naruto", "086c62", 18),
            ("shiny", "Satoru Gojo", "Jujutsu Kaisen", "4d5e6f", 5),
            ("3d", "Frieren", "Frieren: Beyond Journey's End", "aa10bb", 3),
            ("event", "Itachi Uchiha", "Naruto", "086c62", 1),
        ];

        let mut drop_faces = Vec::new();
        for (idx, (rarity, name, series, sid, print)) in specs.iter().enumerate() {
            let mut face = sample(name, rarity);
            face.series_name = (*series).into();
            face.series_id = (*sid).into();
            face.print_number = Some(*print);
            face.base_png = Some(portrait_png.clone());
            let asset = render_card(&fonts, &face).unwrap();
            let ext = if asset.is_animated { "gif" } else { "png" };
            let out = format!("{dir}/preview_{rarity}.{ext}");
            std::fs::write(&out, &asset.bytes).unwrap();
            eprintln!("wrote {out} ({} KB)", asset.bytes.len() / 1024);
            if idx == 0 || idx == 2 || idx == 4 {
                let mut df = face.clone();
                df.slot_label = Some((drop_faces.len() + 1) as u8);
                df.print_number = None;
                df.card_uid = None;
                if drop_faces.len() == 0 {
                    df.claimed = true;
                }
                drop_faces.push(df);
            }
        }

        let arr: [CardFace; 3] = drop_faces.try_into().unwrap();
        let strip = render_drop_strip(&fonts, &arr).unwrap();
        let strip_out = format!("{dir}/preview_{}", strip.filename);
        std::fs::write(&strip_out, &strip.bytes).unwrap();
        eprintln!("wrote {strip_out} ({} KB)", strip.bytes.len() / 1024);
    }
}
