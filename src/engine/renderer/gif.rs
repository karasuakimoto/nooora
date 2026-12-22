use image::codecs::gif::{GifEncoder, Repeat};
use image::{Delay, Frame, RgbaImage};

use crate::error::BotError;

/// Encodes a sequence of RGBA frames into an infinitely looping GIF with a
/// configurable quantization speed (`1..=30`, higher is faster) and automatic
/// size-budget fallback (halves frame count if output exceeds `max_bytes`).
pub fn encode_gif(
    frames: Vec<RgbaImage>,
    delay_ms: u32,
    speed: i32,
    max_bytes: usize,
) -> Result<Vec<u8>, BotError> {
    if frames.is_empty() {
        return Err(BotError::user_message("cannot encode an empty GIF"));
    }
    let bytes = encode_gif_pass(&frames, delay_ms, speed)?;
    if bytes.len() <= max_bytes || frames.len() <= 4 {
        return Ok(bytes);
    }

    tracing::warn!(
        bytes = bytes.len(),
        max_bytes,
        frames = frames.len(),
        "GIF exceeded target size budget, retrying at half frame rate"
    );
    let reduced: Vec<RgbaImage> = frames.into_iter().step_by(2).collect();
    encode_gif_pass(&reduced, delay_ms.saturating_mul(2), speed.max(24))
}

fn encode_gif_pass(frames: &[RgbaImage], delay_ms: u32, speed: i32) -> Result<Vec<u8>, BotError> {
    let mut out = Vec::with_capacity(frames.len() * 64 * 1024);
    {
        let mut encoder = GifEncoder::new_with_speed(&mut out, speed.clamp(1, 30));
        encoder.set_repeat(Repeat::Infinite).map_err(BotError::from)?;
        let delay = Delay::from_numer_denom_ms(delay_ms.max(20), 1);
        for img in frames {
            let frame = Frame::from_parts(img.clone(), 0, 0, delay);
            encoder.encode_frame(frame).map_err(BotError::from)?;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_empty_frame_slice() {
        let err = encode_gif(Vec::new(), 100, 20, 1_000_000).unwrap_err();
        assert!(err.is_user_facing());
    }
}
