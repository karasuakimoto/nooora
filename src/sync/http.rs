use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use reqwest::header::HeaderMap;

use crate::error::BotError;

pub const SHIKIMORI_BASE: &str = "https://shikimori.io";

pub fn build_sync_http() -> Result<reqwest::Client, BotError> {
    reqwest::Client::builder()
        .user_agent("NoooraBot/0.1 (https://github.com/karasuakimoto/nooora)")
        .timeout(Duration::from_secs(25))
        .build()
        .map_err(|err| BotError::user_message(format!("sync http client: {err}")))
}

#[derive(Debug, Clone)]
pub struct RatePacer {
    min_interval: Duration,
    last_request: Option<Instant>,
}

impl RatePacer {
    pub fn new(min_interval_ms: u64) -> Self {
        Self {
            min_interval: Duration::from_millis(min_interval_ms),
            last_request: None,
        }
    }

    pub async fn wait(&mut self) {
        if let Some(last) = self.last_request {
            let elapsed = last.elapsed();
            if elapsed < self.min_interval {
                tokio::time::sleep(self.min_interval - elapsed).await;
            }
        }
        self.last_request = Some(Instant::now());
    }

    pub async fn adapt_from_headers(&mut self, headers: &HeaderMap) {
        let remaining = header_u32(headers, "x-ratelimit-remaining");
        if remaining.is_some_and(|rem| rem <= 2) {
            let wait_secs = compute_reset_wait_secs(headers).unwrap_or(5).clamp(2, 65);
            tracing::debug!(
                remaining = ?remaining,
                wait_secs,
                "rate-limit remaining low, pausing before next request"
            );
            tokio::time::sleep(Duration::from_secs(wait_secs)).await;
            self.last_request = Some(Instant::now());
        }
    }
}

pub fn header_u32(headers: &HeaderMap, name: &str) -> Option<u32> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u32>().ok())
}

pub fn header_u64(headers: &HeaderMap, name: &str) -> Option<u64> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
}

pub fn compute_reset_wait_secs(headers: &HeaderMap) -> Option<u64> {
    if let Some(retry_after) = header_u64(headers, "retry-after") {
        return Some(retry_after.max(1));
    }
    let reset = header_u64(headers, "x-ratelimit-reset")?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_secs();
    if reset > now {
        Some((reset - now).saturating_add(1))
    } else if reset <= 120 {
        // Some APIs send relative delta seconds in x-ratelimit-reset.
        Some(reset.max(1))
    } else {
        Some(2)
    }
}

pub fn retry_delay_secs(headers: &HeaderMap, attempt: u32) -> u64 {
    compute_reset_wait_secs(headers)
        .unwrap_or_else(|| (3u64 << attempt.min(5)).min(60))
        .clamp(1, 65)
}

pub fn sanitize_image_url(url: Option<String>) -> Option<String> {
    let url = url?.trim().to_string();
    let lower = url.to_ascii_lowercase();
    if url.is_empty()
        || !(lower.starts_with("https://") || lower.starts_with("http://"))
        || lower.ends_with("/default.jpg")
        || lower.ends_with("/default.png")
        || lower.contains("/no-portrait")
        || lower.contains("/no-image")
        || lower.contains("/placeholder")
        || lower.contains("missing_image")
        || lower.contains("missing_original")
        || lower.contains("questionmark")
    {
        return None;
    }
    Some(url)
}

/// Validates Shikimori character poster URLs.
/// Rejects Shikimori's `/uploads/cache/poster/image/` fallback (which returns HTTP 404)
/// and requires real character poster paths under `/uploads/poster/characters/`.
pub fn sanitize_shikimori_url(
    original: Option<String>,
    main: Option<String>,
) -> Option<String> {
    for candidate in [original, main].into_iter().flatten() {
        let trimmed = candidate.trim();
        if trimmed.is_empty() {
            continue;
        }
        let normalized = if trimmed.starts_with('/') {
            format!("{SHIKIMORI_BASE}{trimmed}")
        } else {
            trimmed.to_string()
        };
        let lower = normalized.to_ascii_lowercase();
        if lower.contains("/uploads/cache/poster/image/") || lower.contains("missing_") {
            continue;
        }
        if !lower.contains("/uploads/poster/characters/") {
            continue;
        }
        if let Some(valid) = sanitize_image_url(Some(normalized)) {
            return Some(valid);
        }
    }
    None
}

pub fn decode_html_entities(raw: &str) -> String {
    raw.replace("&amp;", "&")
        .replace("&#039;", "'")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&quot;", "\"")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", " ")
}

fn clean_text_common(raw: &str) -> String {
    let decoded = decode_html_entities(raw);
    let mut out = String::with_capacity(decoded.len());
    let mut prev_space = true;
    for ch in decoded.chars() {
        if ch.is_control() || matches!(ch, '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{FEFF}') {
            continue;
        }
        let mapped = match ch {
            '\u{2018}' | '\u{2019}' | '\u{02BC}' => '\'',
            '\u{201C}' | '\u{201D}' => '"',
            '\u{2013}' | '\u{2014}' => '-',
            '\u{FF1A}' => ':',
            other => other,
        };
        if mapped.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(mapped);
            prev_space = false;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

pub fn clean_character_name(raw: &str) -> Option<String> {
    let cleaned = clean_text_common(raw);
    if cleaned.is_empty() || cleaned.chars().count() > 100 {
        return None;
    }
    if !cleaned.chars().any(char::is_alphanumeric) {
        return None;
    }
    let lower = cleaned.to_lowercase();
    if matches!(
        lower.as_str(),
        "?" | "???" | "unknown" | "narrator" | "unnamed" | "extra" | "background character"
    ) {
        return None;
    }
    Some(cleaned)
}

pub fn clean_series_title(raw: &str) -> Option<String> {
    let cleaned = clean_text_common(raw);
    if cleaned.is_empty() || cleaned.chars().count() > 200 {
        return None;
    }
    Some(cleaned)
}

/// Normalizes series titles across sources for deduplication without stripping
/// subtitles (preserving distinct spin-offs/installments).
pub fn normalize_series_key(raw: &str) -> String {
    let cleaned = clean_text_common(raw).to_lowercase();
    let mut out = String::with_capacity(cleaned.len());
    let mut prev_space = true;
    for ch in cleaned.chars() {
        let mapped = match ch {
            ':' | ';' | '/' | '!' | '?' | '.' | '\u{00B7}' | '-' | ',' | '_' => ' ',
            '\'' | '"' => continue,
            other => other,
        };
        if mapped.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(mapped);
            prev_space = false;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_placeholder_images_strictly() {
        assert!(sanitize_image_url(Some(
            "https://s4.anilist.co/file/anilistcdn/character/large/default.jpg".into()
        ))
        .is_none());
        assert!(sanitize_image_url(Some("ftp://example.com/a.png".into())).is_none());
        assert!(sanitize_image_url(Some("https://example.com/no-image.png".into())).is_none());
        assert!(sanitize_image_url(Some("https://example.com/questionmark_23.gif".into())).is_none());
        assert_eq!(
            sanitize_image_url(Some(
                "https://s4.anilist.co/file/anilistcdn/character/large/b17-IazhyjRCWTc6.png".into()
            ))
            .as_deref(),
            Some("https://s4.anilist.co/file/anilistcdn/character/large/b17-IazhyjRCWTc6.png")
        );
    }

    #[test]
    fn sanitizes_shikimori_posters_and_rejects_404_placeholders() {
        assert!(sanitize_shikimori_url(
            Some("https://shikimori.io/uploads/cache/poster/image/daaabec6727ad077b4475af5b617b66e.png".into()),
            None,
        )
        .is_none());
        assert_eq!(
            sanitize_shikimori_url(
                Some("https://shikimori.io/uploads/cache/poster/image/bad.png".into()),
                Some("/uploads/poster/characters/417/abc123.webp".into()),
            )
            .as_deref(),
            Some("https://shikimori.io/uploads/poster/characters/417/abc123.webp")
        );
        assert_eq!(
            sanitize_shikimori_url(
                Some("https://shikimori.io/uploads/poster/characters/17/xyz.jpeg".into()),
                Some("https://shikimori.io/uploads/poster/characters/17/xyz.webp".into()),
            )
            .as_deref(),
            Some("https://shikimori.io/uploads/poster/characters/17/xyz.jpeg")
        );
    }

    #[test]
    fn cleans_names_and_normalizes_series_titles() {
        assert_eq!(
            clean_character_name("  Jeanne d&#039;Arc &amp; Alter  ").as_deref(),
            Some("Jeanne d'Arc & Alter")
        );
        assert!(clean_character_name("???").is_none());
        assert!(clean_character_name("Narrator").is_none());
        assert!(clean_character_name("   ").is_none());

        assert_eq!(
            normalize_series_key("JoJo’s Bizarre Adventure"),
            normalize_series_key("JoJo's Bizarre Adventure")
        );
        assert_eq!(
            normalize_series_key("Re：ZERO"),
            normalize_series_key("Re:Zero")
        );
        assert_ne!(
            normalize_series_key("Mobile Suit Gundam: Iron-Blooded Orphans"),
            normalize_series_key("Mobile Suit Gundam: The Witch from Mercury")
        );
    }
}
