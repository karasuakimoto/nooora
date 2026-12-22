use std::time::Duration;

use serde::Deserialize;
use sqlx::PgPool;

use crate::error::BotError;
use crate::sync::db::{
    flush_batch, load_sync_cursor, save_sync_cursor, CatalogSource, CharacterDraft, PendingBatch,
    SeriesExtIds, SeriesRegistry,
};
use crate::sync::http::{
    clean_character_name, clean_series_title, retry_delay_secs, sanitize_shikimori_url, RatePacer,
};
use crate::sync::{SyncOptions, SyncSummary};

/// Must use `shikimori.io` directly (`shikimori.one` returns 308 redirects).
const SHIKIMORI_ENDPOINT: &str = "https://shikimori.io/api/graphql";
const SHIKIMORI_LIMIT: u32 = 50;

const SHIKIMORI_ANIME_QUERY: &str = r#"
query ($page: Int!, $limit: Int!) {
  animes(limit: $limit, page: $page, order: popularity, censored: true) {
    id
    malId
    name
    english
    rating
    isCensored
    score
    characterRoles {
      rolesEn
      character {
        id
        name
        poster {
          originalUrl
          mainUrl
        }
      }
    }
  }
}
"#;

/// Manga type on Shikimori GraphQL does not expose a `rating` field; keep separate from anime query.
const SHIKIMORI_MANGA_QUERY: &str = r#"
query ($page: Int!, $limit: Int!) {
  mangas(limit: $limit, page: $page, order: popularity, censored: true) {
    id
    malId
    name
    english
    isCensored
    score
    characterRoles {
      rolesEn
      character {
        id
        name
        poster {
          originalUrl
          mainUrl
        }
      }
    }
  }
}
"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShikimoriKind {
    Anime,
    Manga,
}

impl ShikimoriKind {
    fn label(self) -> &'static str {
        match self {
            Self::Anime => "anime",
            Self::Manga => "manga",
        }
    }

    fn namespace(self) -> &'static str {
        match self {
            Self::Anime => "shikimori_anime",
            Self::Manga => "shikimori_manga",
        }
    }

    fn mal_tag(self) -> &'static str {
        match self {
            Self::Anime => "mal_anime",
            Self::Manga => "mal_manga",
        }
    }

    fn state_key(self) -> &'static str {
        match self {
            Self::Anime => "shikimori_anime",
            Self::Manga => "shikimori_manga",
        }
    }
}

#[derive(Debug, Deserialize)]
struct ShikimoriGraphQl<T> {
    data: Option<T>,
    errors: Option<Vec<ShikimoriError>>,
}

#[derive(Debug, Deserialize)]
struct ShikimoriError {
    message: String,
}

#[derive(Debug, Deserialize)]
struct AnimeData {
    #[serde(default)]
    animes: Vec<ShikimoriMedia>,
}

#[derive(Debug, Deserialize)]
struct MangaData {
    #[serde(default)]
    mangas: Vec<ShikimoriMedia>,
}

#[derive(Debug, Deserialize)]
struct ShikimoriMedia {
    id: String,
    #[serde(rename = "malId", default)]
    mal_id: Option<String>,
    name: Option<String>,
    english: Option<String>,
    #[serde(default)]
    rating: Option<String>,
    #[serde(rename = "isCensored", default)]
    is_censored: Option<bool>,
    #[serde(default)]
    score: Option<f64>,
    #[serde(rename = "characterRoles", default)]
    character_roles: Option<Vec<ShikimoriRole>>,
}

#[derive(Debug, Deserialize)]
struct ShikimoriRole {
    #[serde(rename = "rolesEn", default)]
    roles_en: Vec<String>,
    character: Option<ShikimoriCharacter>,
}

#[derive(Debug, Deserialize)]
struct ShikimoriCharacter {
    id: String,
    name: Option<String>,
    poster: Option<ShikimoriPoster>,
}

#[derive(Debug, Deserialize)]
struct ShikimoriPoster {
    #[serde(rename = "originalUrl", default)]
    original_url: Option<String>,
    #[serde(rename = "mainUrl", default)]
    main_url: Option<String>,
}

pub fn classify_shikimori_character(
    is_main: bool,
    pop_rank: u32,
    score: f64,
) -> (&'static str, i32) {
    if is_main && pop_rank <= 500 && score >= 8.2 {
        ("shiny", 40)
    } else if is_main && ((pop_rank <= 2_500 && score >= 7.0) || score >= 8.5) {
        ("rare", 180)
    } else {
        ("standard", 1000)
    }
}

fn is_sfw_media(media: &ShikimoriMedia) -> bool {
    if media.is_censored.unwrap_or(false) {
        return false;
    }
    if media
        .rating
        .as_deref()
        .is_some_and(|r| r.eq_ignore_ascii_case("rx"))
    {
        return false;
    }
    true
}

pub async fn sync_shikimori(
    pool: &PgPool,
    http: &reqwest::Client,
    registry: &mut SeriesRegistry,
    options: &SyncOptions,
    summary: &mut SyncSummary,
) -> Result<(), BotError> {
    let mut pacer = RatePacer::new(options.effective_shikimori_delay_ms());
    sync_shikimori_kind(pool, http, &mut pacer, registry, options, ShikimoriKind::Anime, summary)
        .await?;
    if !options.explicit_no_manga {
        sync_shikimori_kind(
            pool,
            http,
            &mut pacer,
            registry,
            options,
            ShikimoriKind::Manga,
            summary,
        )
        .await?;
    }
    Ok(())
}

async fn sync_shikimori_kind(
    pool: &PgPool,
    http: &reqwest::Client,
    pacer: &mut RatePacer,
    registry: &mut SeriesRegistry,
    options: &SyncOptions,
    kind: ShikimoriKind,
    summary: &mut SyncSummary,
) -> Result<(), BotError> {
    let mut page: u32 = if options.resume {
        load_sync_cursor(pool, kind.state_key())
            .await?
            .and_then(|c| c.parse::<u32>().ok())
            .filter(|&p| p >= 1)
            .unwrap_or(1)
    } else {
        options.start_page.max(1)
    };
    let max_pages = options.shikimori_pages;
    let mut pages_done: u32 = 0;

    tracing::info!(
        kind = kind.label(),
        start_page = page,
        max_pages = ?max_pages,
        delay_ms = options.effective_shikimori_delay_ms(),
        "starting Shikimori GraphQL sync"
    );

    loop {
        if let Some(limit) = max_pages {
            if pages_done >= limit {
                break;
            }
        }

        let media_list = fetch_shikimori_page(http, pacer, kind, page).await?;
        let fetched_len = media_list.len();
        if fetched_len == 0 {
            let _ = save_sync_cursor(pool, kind.state_key(), None).await;
            break;
        }

        let mut pending = PendingBatch::new();
        let mut drafts = Vec::new();

        for (idx, media) in media_list.into_iter().enumerate() {
            if !is_sfw_media(&media) {
                summary.skipped += 1;
                continue;
            }
            let pop_rank = (page - 1)
                .saturating_mul(SHIKIMORI_LIMIT)
                .saturating_add(idx as u32)
                .saturating_add(1);
            let score = media.score.unwrap_or(0.0);

            let english = media.english.as_deref().and_then(clean_series_title);
            let romaji = media.name.as_deref().and_then(clean_series_title);
            let Some(primary_title) = english.clone().or_else(|| romaji.clone()) else {
                summary.skipped += 1;
                continue;
            };
            let mut alt_titles = Vec::new();
            for candidate in [english, romaji].into_iter().flatten() {
                if !alt_titles
                    .iter()
                    .any(|s: &String| s.eq_ignore_ascii_case(&candidate))
                {
                    alt_titles.push(candidate);
                }
            }

            let roles = media.character_roles.unwrap_or_default();
            if roles.is_empty() {
                summary.skipped += 1;
                continue;
            }

            let mut media_chars = Vec::new();
            for role in roles {
                let Some(ch) = role.character else {
                    summary.skipped += 1;
                    continue;
                };
                let Some(char_name) = ch.name.as_deref().and_then(clean_character_name) else {
                    summary.skipped += 1;
                    continue;
                };
                let poster = ch.poster.as_ref();
                let Some(image_url) = sanitize_shikimori_url(
                    poster.and_then(|p| p.original_url.clone()),
                    poster.and_then(|p| p.main_url.clone()),
                ) else {
                    summary.skipped += 1;
                    continue;
                };
                let is_main = role
                    .roles_en
                    .iter()
                    .any(|r| r.eq_ignore_ascii_case("main"));
                let (rarity, weight) = classify_shikimori_character(is_main, pop_rank, score);
                media_chars.push((ch.id, char_name, image_url, rarity, weight));
            }

            if media_chars.is_empty() {
                continue;
            }

            let mut external_links = vec![(kind.namespace(), media.id.clone())];
            if let Some(mal) = media
                .mal_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()))
            {
                external_links.push((kind.mal_tag(), mal.to_string()));
            }
            let ext_ids = SeriesExtIds {
                anilist_anime_media_id: None,
                external_links,
            };

            let (series_id, series_name) = registry.resolve_or_queue(
                kind.namespace(),
                &media.id,
                &primary_title,
                &alt_titles,
                &ext_ids,
                &mut pending,
            );

            for (char_id, char_name, image_url, rarity, weight) in media_chars {
                drafts.push(CharacterDraft {
                    source: CatalogSource::Shikimori,
                    source_key: Some(char_id),
                    anilist_char_id: None,
                    character_name: char_name,
                    series_id: series_id.clone(),
                    series_name: series_name.clone(),
                    image_url,
                    rarity_tier: rarity,
                    weight,
                });
            }
        }

        let page_upserted = flush_batch(pool, &pending, &drafts).await?;
        pages_done += 1;
        summary.pages_fetched += 1;
        summary.shikimori_pages += 1;
        summary.series_touched += pending.series_inserts.len();
        summary.shikimori_upserted += page_upserted;
        summary.characters_upserted += page_upserted;

        let more = fetched_len >= SHIKIMORI_LIMIT as usize;
        page += 1;
        let next_cursor = page.to_string();
        let _ = save_sync_cursor(
            pool,
            kind.state_key(),
            if more { Some(next_cursor.as_str()) } else { None },
        )
        .await;

        if pages_done == 1 || pages_done % 5 == 0 || !more || max_pages == Some(pages_done) {
            tracing::info!(
                kind = kind.label(),
                pages_done,
                next_page = page,
                page_upserted,
                shikimori_total = summary.shikimori_upserted,
                "Shikimori sync progress"
            );
        }

        if !more {
            break;
        }
    }

    Ok(())
}

async fn fetch_shikimori_page(
    http: &reqwest::Client,
    pacer: &mut RatePacer,
    kind: ShikimoriKind,
    page: u32,
) -> Result<Vec<ShikimoriMedia>, BotError> {
    let query = match kind {
        ShikimoriKind::Anime => SHIKIMORI_ANIME_QUERY,
        ShikimoriKind::Manga => SHIKIMORI_MANGA_QUERY,
    };
    let payload = serde_json::json!({
        "query": query,
        "variables": {
            "page": page,
            "limit": SHIKIMORI_LIMIT
        }
    });

    for attempt in 0..5u32 {
        pacer.wait().await;
        let response = http
            .post(SHIKIMORI_ENDPOINT)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json")
            .json(&payload)
            .send()
            .await;

        let response = match response {
            Ok(resp) => resp,
            Err(err) if attempt + 1 < 5 => {
                let wait = 2u64 << attempt;
                tracing::warn!(kind = kind.label(), page, attempt = attempt + 1, wait, error = %err, "Shikimori request failed, retrying");
                tokio::time::sleep(Duration::from_secs(wait)).await;
                continue;
            }
            Err(err) => return Err(BotError::Http(err)),
        };

        let status = response.status();
        let headers = response.headers().clone();

        if status.as_u16() == 429 || status.is_server_error() {
            if attempt + 1 >= 5 {
                return Err(BotError::user_message(format!(
                    "Shikimori returned HTTP {} on {} page {page}",
                    status.as_u16(),
                    kind.label()
                )));
            }
            let wait = retry_delay_secs(&headers, attempt);
            tracing::warn!(kind = kind.label(), page, status = status.as_u16(), wait, "Shikimori rate-limited or busy, sleeping");
            tokio::time::sleep(Duration::from_secs(wait)).await;
            continue;
        }

        if !status.is_success() {
            return Err(BotError::user_message(format!(
                "Shikimori returned HTTP {} on {} page {page}",
                status.as_u16(),
                kind.label()
            )));
        }

        match kind {
            ShikimoriKind::Anime => {
                let body: ShikimoriGraphQl<AnimeData> = response.json().await?;
                if let Some(errors) = body.errors {
                    let joined = errors
                        .into_iter()
                        .map(|e| e.message)
                        .collect::<Vec<_>>()
                        .join("; ");
                    return Err(BotError::user_message(format!(
                        "Shikimori anime GraphQL error on page {page}: {joined}"
                    )));
                }
                pacer.adapt_from_headers(&headers).await;
                return Ok(body.data.map(|d| d.animes).unwrap_or_default());
            }
            ShikimoriKind::Manga => {
                let body: ShikimoriGraphQl<MangaData> = response.json().await?;
                if let Some(errors) = body.errors {
                    let joined = errors
                        .into_iter()
                        .map(|e| e.message)
                        .collect::<Vec<_>>()
                        .join("; ");
                    return Err(BotError::user_message(format!(
                        "Shikimori manga GraphQL error on page {page}: {joined}"
                    )));
                }
                pacer.adapt_from_headers(&headers).await;
                return Ok(body.data.map(|d| d.mangas).unwrap_or_default());
            }
        }
    }

    Err(BotError::user_message("Shikimori sync exceeded retries"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_shikimori_placeholder_posters_and_rx_media() {
        let anime_json = r#"{
            "data": {
                "animes": [
                    {
                        "id": "1",
                        "malId": "1",
                        "name": "Cowboy Bebop",
                        "english": "Cowboy Bebop",
                        "rating": "r",
                        "isCensored": false,
                        "score": 8.75,
                        "characterRoles": [
                            {
                                "rolesEn": ["Main"],
                                "character": {
                                    "id": "1",
                                    "name": "Spike Spiegel",
                                    "poster": {
                                        "originalUrl": "https://shikimori.io/uploads/poster/characters/1/abc.jpeg",
                                        "mainUrl": "https://shikimori.io/uploads/poster/characters/1/abc.webp"
                                    }
                                }
                            },
                            {
                                "rolesEn": ["Supporting"],
                                "character": {
                                    "id": "154081",
                                    "name": "Ghost Extra",
                                    "poster": {
                                        "originalUrl": "https://shikimori.io/uploads/cache/poster/image/daaabec6727ad077b4475af5b617b66e.png",
                                        "mainUrl": "https://shikimori.io/uploads/cache/poster/image/daaabec6727ad077b4475af5b617b66e.png"
                                    }
                                }
                            }
                        ]
                    },
                    {
                        "id": "99999",
                        "malId": "99999",
                        "name": "Adult Show",
                        "english": null,
                        "rating": "rx",
                        "isCensored": true,
                        "score": 6.0,
                        "characterRoles": []
                    }
                ]
            }
        }"#;
        let parsed: ShikimoriGraphQl<AnimeData> = serde_json::from_str(anime_json).unwrap();
        let animes = parsed.data.unwrap().animes;
        assert!(is_sfw_media(&animes[0]));
        assert!(!is_sfw_media(&animes[1]));

        let roles = animes[0].character_roles.as_ref().unwrap();
        let spike_poster = roles[0].character.as_ref().unwrap().poster.as_ref().unwrap();
        assert_eq!(
            sanitize_shikimori_url(spike_poster.original_url.clone(), spike_poster.main_url.clone())
                .as_deref(),
            Some("https://shikimori.io/uploads/poster/characters/1/abc.jpeg")
        );
        let ghost_poster = roles[1].character.as_ref().unwrap().poster.as_ref().unwrap();
        assert!(sanitize_shikimori_url(
            ghost_poster.original_url.clone(),
            ghost_poster.main_url.clone()
        )
        .is_none());
    }

    #[test]
    fn parses_shikimori_manga_payload_without_rating_field() {
        let manga_json = r#"{
            "data": {
                "mangas": [
                    {
                        "id": "2",
                        "malId": "2",
                        "name": "Berserk",
                        "english": "Berserk",
                        "isCensored": false,
                        "score": 9.47,
                        "characterRoles": [
                            {
                                "rolesEn": ["Main"],
                                "character": {
                                    "id": "422",
                                    "name": "Guts",
                                    "poster": {
                                        "originalUrl": "/uploads/poster/characters/422/guts.jpeg",
                                        "mainUrl": null
                                    }
                                }
                            }
                        ]
                    }
                ]
            }
        }"#;
        let parsed: ShikimoriGraphQl<MangaData> = serde_json::from_str(manga_json).unwrap();
        let mangas = parsed.data.unwrap().mangas;
        assert_eq!(mangas.len(), 1);
        assert!(is_sfw_media(&mangas[0]));
        assert_eq!(classify_shikimori_character(true, 1, 9.47), ("shiny", 40));
        assert_eq!(classify_shikimori_character(true, 1_200, 7.5), ("rare", 180));
        assert_eq!(classify_shikimori_character(false, 10, 9.5), ("standard", 1000));
    }

    #[test]
    fn shikimori_queries_omit_nonexistent_character_is_censored_field() {
        for query in [SHIKIMORI_ANIME_QUERY, SHIKIMORI_MANGA_QUERY] {
            let char_block = query
                .split("character {")
                .nth(1)
                .expect("character selection set");
            assert!(
                !char_block.contains("isCensored"),
                "Shikimori GraphQL Character type does not expose isCensored"
            );
        }
        assert!(SHIKIMORI_ANIME_QUERY.contains("rating"));
        assert!(!SHIKIMORI_MANGA_QUERY.contains("rating"));
    }
}
