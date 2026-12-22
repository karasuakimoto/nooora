use std::sync::OnceLock;

use ab_glyph::FontArc;
use image::RgbaImage;

use crate::error::BotError;
use crate::models::RarityTier;

pub const CARD_W: u32 = 360;
pub const CARD_H: u32 = 520;

const FONT_BYTES: &[u8] = include_bytes!("../../../assets/fonts/Roboto-Regular.ttf");

const FRAME_STANDARD_BYTES: &[u8] = include_bytes!("../../../assets/frames/standard.png");
const FRAME_RARE_BYTES: &[u8] = include_bytes!("../../../assets/frames/rare.png");
const FRAME_SHINY_BYTES: &[u8] = include_bytes!("../../../assets/frames/shiny.png");
const FRAME_3D_BYTES: &[u8] = include_bytes!("../../../assets/frames/3d.png");
const FRAME_EVENT_BYTES: &[u8] = include_bytes!("../../../assets/frames/event.png");

static FRAME_STANDARD: OnceLock<RgbaImage> = OnceLock::new();
static FRAME_RARE: OnceLock<RgbaImage> = OnceLock::new();
static FRAME_SHINY: OnceLock<RgbaImage> = OnceLock::new();
static FRAME_3D: OnceLock<RgbaImage> = OnceLock::new();
static FRAME_EVENT: OnceLock<RgbaImage> = OnceLock::new();

#[derive(Clone)]
pub struct Fonts {
    pub regular: FontArc,
}

impl Fonts {
    pub fn load() -> Result<Self, BotError> {
        let regular = FontArc::try_from_slice(FONT_BYTES)
            .map_err(|err| BotError::user_message(format!("font failed to load: {err:?}")))?;
        Ok(Self { regular })
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

#[derive(Debug, Clone, Copy)]
pub struct FrameGeometry {
    /// Transparent portrait window inside the 360x520 fantasy frame.
    pub window: Rect,
    /// Optional subtle readability scrim placed over the dark plaque behind text.
    pub scrim: Rect,
    /// Character name baseline Y & max width & base font scale.
    pub name_y: i32,
    pub name_max_w: u32,
    pub name_scale: f32,
    /// Series line Y & max width & font scale.
    pub series_y: i32,
    pub series_max_w: u32,
    pub series_scale: f32,
    /// Rarity / print / UID metadata line Y & max width & font scale.
    pub meta_y: i32,
    pub meta_max_w: u32,
    pub meta_scale: f32,
}

impl FrameGeometry {
    pub fn for_rarity(rarity: RarityTier) -> Self {
        match rarity {
            // Single sculpted obsidian plaque at bottom: y=432..486
            RarityTier::Standard => Self {
                window: Rect { x: 40, y: 42, w: 280, h: 364 },
                scrim: Rect { x: 58, y: 430, w: 244, h: 48 },
                name_y: 431,
                name_max_w: 240,
                name_scale: 20.5,
                series_y: 452,
                series_max_w: 236,
                series_scale: 13.0,
                meta_y: 466,
                meta_max_w: 230,
                meta_scale: 12.5,
            },
            // Ribbon nameplate y=374..404 + wide lower plaque y=412..478
            RarityTier::Rare => Self {
                window: Rect { x: 38, y: 38, w: 284, h: 346 },
                scrim: Rect { x: 46, y: 414, w: 268, h: 64 },
                name_y: 379,
                name_max_w: 178,
                name_scale: 20.0,
                series_y: 422,
                series_max_w: 256,
                series_scale: 18.0,
                meta_y: 448,
                meta_max_w: 256,
                meta_scale: 16.5,
            },
            // Gilded ribbon nameplate y=379..409 + wide espresso plaque y=415..478
            RarityTier::Shiny => Self {
                window: Rect { x: 44, y: 44, w: 272, h: 346 },
                scrim: Rect { x: 50, y: 416, w: 260, h: 62 },
                name_y: 384,
                name_max_w: 176,
                name_scale: 20.0,
                series_y: 423,
                series_max_w: 248,
                series_scale: 18.0,
                meta_y: 448,
                meta_max_w: 248,
                meta_scale: 16.5,
            },
            // Wide sculpted amethyst void plaque y=406..478
            RarityTier::ThreeD => Self {
                window: Rect { x: 45, y: 50, w: 270, h: 336 },
                scrim: Rect { x: 52, y: 410, w: 256, h: 66 },
                name_y: 411,
                name_max_w: 248,
                name_scale: 24.0,
                series_y: 438,
                series_max_w: 248,
                series_scale: 16.0,
                meta_y: 457,
                meta_max_w: 248,
                meta_scale: 15.0,
            },
            // Wide sculpted crimson-velvet plaque y=406..474
            RarityTier::Event => Self {
                window: Rect { x: 63, y: 74, w: 234, h: 300 },
                scrim: Rect { x: 58, y: 410, w: 244, h: 64 },
                name_y: 411,
                name_max_w: 236,
                name_scale: 23.0,
                series_y: 437,
                series_max_w: 236,
                series_scale: 15.5,
                meta_y: 456,
                meta_max_w: 236,
                meta_scale: 14.5,
            },
        }
    }
}

pub fn frame_overlay(rarity: RarityTier) -> &'static RgbaImage {
    let (slot, bytes) = match rarity {
        RarityTier::Standard => (&FRAME_STANDARD, FRAME_STANDARD_BYTES),
        RarityTier::Rare => (&FRAME_RARE, FRAME_RARE_BYTES),
        RarityTier::Shiny => (&FRAME_SHINY, FRAME_SHINY_BYTES),
        RarityTier::ThreeD => (&FRAME_3D, FRAME_3D_BYTES),
        RarityTier::Event => (&FRAME_EVENT, FRAME_EVENT_BYTES),
    };
    slot.get_or_init(|| decode_frame(bytes))
}

fn decode_frame(bytes: &[u8]) -> RgbaImage {
    match image::load_from_memory(bytes) {
        Ok(img) => {
            let rgba = img.to_rgba8();
            if rgba.width() == CARD_W && rgba.height() == CARD_H {
                rgba
            } else {
                image::imageops::resize(
                    &rgba,
                    CARD_W,
                    CARD_H,
                    image::imageops::FilterType::Lanczos3,
                )
            }
        }
        Err(_) => RgbaImage::new(CARD_W, CARD_H),
    }
}
