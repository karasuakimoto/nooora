use std::collections::HashMap;
use std::time::Duration;

use serde::Deserialize;
use sqlx::{PgPool, Postgres, Transaction};

use crate::error::BotError;

const ANILIST_ENDPOINT: &str = "https://graphql.anilist.co";
const MEDIA_PER_PAGE: u32 = 50;
const CHARS_PER_MEDIA: u32 = 25;

const ANILIST_QUERY: &str = r#"
query ($page: Int!, $perPage: Int!, $charPerPage: Int!) {
  Page(page: $page, perPage: $perPage) {
    pageInfo {
      currentPage
      lastPage
      hasNextPage
    }
    media(type: ANIME, isAdult: false, sort: [POPULARITY_DESC, ID]) {
      id
      title {
        english
        romaji
      }
      characters(sort: [FAVOURITES_DESC, ROLE], perPage: $charPerPage) {
        edges {
          role
          node {
            id
            name {
              full
            }
            image {
              large
            }
            favourites
          }
        }
      }
    }
  }
}
"#;

#[derive(Debug, Clone)]
pub struct SyncOptions {
    pub start_page: u32,
    pub max_pages: Option<u32>,
    pub delay_ms: u64,
}

impl SyncOptions {
    pub fn parse_cli(args: &[String]) -> Result<Self, BotError> {
        let mut start_page: u32 = 1;
        let mut max_pages: Option<u32> = Some(20);
        let mut delay_ms: u64 = 750;
        let mut idx = 0;
        while idx < args.len() {
            match args[idx].as_str() {
                "--all" => {
                    max_pages = None;
                }
                "--pages" => {
                    idx += 1;
                    let raw = args.get(idx).ok_or_else(|| {
                        BotError::user_message("--pages requires a positive integer")
                    })?;
                    let parsed: u32 = raw.parse().map_err(|_| {
                        BotError::user_message("--pages must be a positive integer")
                    })?;
                    max_pages = Some(parsed.max(1));
                }
                "--start-page" => {
                    idx += 1;
                    let raw = args.get(idx).ok_or_else(|| {
                        BotError::user_message("--start-page requires a positive integer")
                    })?;
                    let parsed: u32 = raw.parse().map_err(|_| {
                        BotError::user_message("--start-page must be a positive integer")
                    })?;
                    start_page = parsed.max(1);
                }
                "--delay-ms" => {
                    idx += 1;
                    let raw = args.get(idx).ok_or_else(|| {
                        BotError::user_message("--delay-ms requires a number")
                    })?;
                    delay_ms = raw.parse().map_err(|_| {
                        BotError::user_message("--delay-ms must be an integer")
                    })?;
                }
                other => {
                    return Err(BotError::user_message(format!(
                        "unknown sync flag `{other}` (use --pages N, --start-page N, --all, or --delay-ms N)"
                    )));
                }
            }
            idx += 1;
        }
        Ok(Self {
            start_page,
            max_pages,
            delay_ms,
        })
    }
}

#[derive(Debug, Default, Clone)]
pub struct SyncSummary {
    pub pages_fetched: u32,
    pub series_touched: usize,
    pub characters_upserted: usize,
    pub skipped: usize,
}

#[derive(Debug, Deserialize)]
struct GraphQlResponse {
    data: Option<ResponseData>,
    errors: Option<Vec<GraphQlError>>,
}

#[derive(Debug, Deserialize)]
struct GraphQlError {
    message: String,
}

#[derive(Debug, Deserialize)]
struct ResponseData {
    #[serde(rename = "Page")]
    page: MediaPage,
}

#[derive(Debug, Deserialize)]
struct MediaPage {
    #[serde(rename = "pageInfo")]
    page_info: PageInfo,
    media: Vec<MediaNode>,
}

#[derive(Debug, Deserialize)]
struct PageInfo {
    #[serde(rename = "currentPage")]
    #[allow(dead_code)]
    current_page: Option<u32>,
    #[serde(rename = "lastPage")]
    last_page: Option<u32>,
    #[serde(rename = "hasNextPage")]
    has_next_page: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct MediaNode {
    id: i32,
    title: Option<MediaTitle>,
    characters: Option<CharacterConnection>,
}

#[derive(Debug, Deserialize)]
struct MediaTitle {
    english: Option<String>,
    romaji: Option<String>,
}

#[derive(Debug, Deserialize)]
struct CharacterConnection {
    edges: Vec<CharacterEdge>,
}

#[derive(Debug, Deserialize)]
struct CharacterEdge {
    role: Option<String>,
    node: Option<AnilistCharacter>,
}

#[derive(Debug, Deserialize)]
struct AnilistCharacter {
    id: i32,
    name: Option<CharacterName>,
    image: Option<CharacterImage>,
    favourites: Option<i32>,
}

#[derive(Debug, Deserialize)]
struct CharacterName {
    full: Option<String>,
}

#[derive(Debug, Deserialize)]
struct CharacterImage {
    large: Option<String>,
}

pub async fn run_anilist_sync(
    pool: &PgPool,
    http: &reqwest::Client,
    options: SyncOptions,
) -> Result<SyncSummary, BotError> {
    let mut summary = SyncSummary::default();
    let mut series_cache: HashMap<i32, (String, String)> = HashMap::new();
    let mut page = options.start_page.max(1);
    let end_page = options
        .max_pages
        .map(|count| page.saturating_add(count).saturating_sub(1));

    tracing::info!(
        start_page = page,
        max_pages = ?options.max_pages,
        "starting AniList anime catalog sync (up to 50 anime x 25 characters per page)"
    );

    loop {
        if let Some(limit) = end_page {
            if page > limit {
                break;
            }
        }

        let (fetched, rate_remaining) = fetch_page(http, page).await?;
        let has_next = fetched.page_info.has_next_page.unwrap_or(false);
        let last_page = fetched.page_info.last_page;

        let mut tx = crate::db::begin(pool).await?;
        let mut page_upserted = 0usize;
        for media in fetched.media {
            let title = media.title.unwrap_or(MediaTitle {
                english: None,
                romaji: None,
            });
            let Some(primary_title) = pick_series_title(&title) else {
                summary.skipped += 1;
                continue;
            };
            let edges = media.characters.map(|c| c.edges).unwrap_or_default();
            if edges.is_empty() {
                summary.skipped += 1;
                continue;
            }
            let alt_titles = candidate_titles(&title);

            let (series_id, series_name) = if let Some(cached) = series_cache.get(&media.id) {
                cached.clone()
            } else {
                let resolved =
                    ensure_series(&mut tx, media.id, &primary_title, &alt_titles).await?;
                series_cache.insert(media.id, resolved.clone());
                summary.series_touched += 1;
                resolved
            };

            for edge in edges {
                let Some(character) = edge.node else {
                    summary.skipped += 1;
                    continue;
                };
                let Some(char_name) = character
                    .name
                    .and_then(|n| n.full)
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                else {
                    summary.skipped += 1;
                    continue;
                };

                let image_url = sanitize_image_url(character.image.and_then(|i| i.large));
                let (rarity, weight) =
                    classify_character(character.favourites.unwrap_or(0), edge.role.as_deref());

                upsert_character(
                    &mut tx,
                    character.id,
                    &char_name,
                    &series_id,
                    &series_name,
                    image_url.as_deref(),
                    rarity,
                    weight,
                )
                .await?;
                page_upserted += 1;
            }
        }
        tx.commit().await?;

        summary.pages_fetched += 1;
        summary.characters_upserted += page_upserted;

        if summary.pages_fetched % 5 == 0 || !has_next || end_page == Some(page) {
            tracing::info!(
                page,
                last_page = ?last_page,
                total_characters = summary.characters_upserted,
                total_series = summary.series_touched,
                "AniList sync progress"
            );
        }

        if !has_next {
            break;
        }
        page += 1;

        let pause_ms = if rate_remaining.is_some_and(|rem| rem <= 2) {
            options.delay_ms.max(2500)
        } else {
            options.delay_ms
        };
        if pause_ms > 0 {
            tokio::time::sleep(Duration::from_millis(pause_ms)).await;
        }
    }

    tracing::info!(
        pages = summary.pages_fetched,
        series = summary.series_touched,
        characters = summary.characters_upserted,
        skipped = summary.skipped,
        "AniList anime catalog sync finished"
    );
    Ok(summary)
}

async fn fetch_page(
    http: &reqwest::Client,
    page: u32,
) -> Result<(MediaPage, Option<u32>), BotError> {
    let payload = serde_json::json!({
        "query": ANILIST_QUERY,
        "variables": {
            "page": page,
            "perPage": MEDIA_PER_PAGE,
            "charPerPage": CHARS_PER_MEDIA
        }
    });

    for attempt in 0..5u32 {
        let response = http
            .post(ANILIST_ENDPOINT)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json")
            .json(&payload)
            .send()
            .await;

        let response = match response {
            Ok(resp) => resp,
            Err(err) if attempt + 1 < 5 => {
                let wait = 2u64 << attempt;
                tracing::warn!(page, attempt = attempt + 1, wait, error = %err, "AniList request failed, retrying");
                tokio::time::sleep(Duration::from_secs(wait)).await;
                continue;
            }
            Err(err) => return Err(BotError::Http(err)),
        };

        let status = response.status();
        let remaining = response
            .headers()
            .get("x-ratelimit-remaining")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<u32>().ok());
        let retry_after = response
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<u64>().ok());

        if status.as_u16() == 429 || status.is_server_error() {
            if attempt + 1 >= 5 {
                return Err(BotError::user_message(format!(
                    "AniList returned HTTP {} on page {page}",
                    status.as_u16()
                )));
            }
            let wait = retry_after.unwrap_or_else(|| (3u64 << attempt).min(60));
            tracing::warn!(page, status = status.as_u16(), wait, "AniList rate-limited or busy, sleeping");
            tokio::time::sleep(Duration::from_secs(wait.max(1))).await;
            continue;
        }

        if !status.is_success() {
            return Err(BotError::user_message(format!(
                "AniList returned HTTP {} on page {page}",
                status.as_u16()
            )));
        }

        let body: GraphQlResponse = response.json().await?;
        if let Some(errors) = body.errors {
            let joined = errors
                .into_iter()
                .map(|e| e.message)
                .collect::<Vec<_>>()
                .join("; ");
            return Err(BotError::user_message(format!(
                "AniList GraphQL error on page {page}: {joined}"
            )));
        }
        let Some(data) = body.data else {
            return Err(BotError::user_message(format!(
                "AniList returned empty data on page {page}"
            )));
        };
        return Ok((data.page, remaining));
    }

    Err(BotError::user_message("AniList sync exceeded retries"))
}

async fn ensure_series(
    tx: &mut Transaction<'_, Postgres>,
    media_id: i32,
    primary_title: &str,
    alt_titles: &[String],
) -> Result<(String, String), BotError> {
    if let Some(existing) = sqlx::query_as::<_, (String, String)>(
        "SELECT series_id, series_name FROM series WHERE anilist_media_id = $1",
    )
    .bind(media_id)
    .fetch_optional(&mut **tx)
    .await?
    {
        return Ok(existing);
    }

    for title in alt_titles {
        if let Some((series_id, series_name)) = sqlx::query_as::<_, (String, String)>(
            "SELECT series_id, series_name FROM series WHERE lower(series_name) = lower($1) LIMIT 1",
        )
        .bind(title)
        .fetch_optional(&mut **tx)
        .await?
        {
            sqlx::query(
                "UPDATE series SET anilist_media_id = $2 WHERE series_id = $1 AND anilist_media_id IS NULL",
            )
            .bind(&series_id)
            .bind(media_id)
            .execute(&mut **tx)
            .await?;
            return Ok((series_id, series_name));
        }
    }

    for salt in 0..32u32 {
        let candidate = series_id_for_media(media_id, salt);
        let inserted = sqlx::query(
            r#"
            INSERT INTO series (series_id, series_name, anilist_media_id)
            VALUES ($1, $2, $3)
            ON CONFLICT (series_id) DO NOTHING
            "#,
        )
        .bind(&candidate)
        .bind(primary_title)
        .bind(media_id)
        .execute(&mut **tx)
        .await?;
        if inserted.rows_affected() == 1 {
            return Ok((candidate, primary_title.to_string()));
        }
    }

    Err(BotError::user_message(format!(
        "could not allocate a series id for AniList media {media_id}"
    )))
}

#[allow(clippy::too_many_arguments)]
async fn upsert_character(
    tx: &mut Transaction<'_, Postgres>,
    anilist_char_id: i32,
    character_name: &str,
    series_id: &str,
    series_name: &str,
    base_image_url: Option<&str>,
    rarity_tier: &str,
    weight: i32,
) -> Result<(), BotError> {
    let updated = sqlx::query(
        r#"
        UPDATE card_templates
        SET base_image_url = COALESCE($2, base_image_url),
            rarity_tier = $3,
            weight = $4
        WHERE anilist_character_id = $1
        "#,
    )
    .bind(anilist_char_id)
    .bind(base_image_url)
    .bind(rarity_tier)
    .bind(weight)
    .execute(&mut **tx)
    .await?;
    if updated.rows_affected() > 0 {
        return Ok(());
    }

    sqlx::query(
        r#"
        INSERT INTO card_templates
            (character_name, series_id, series_name, base_image_url, rarity_tier, weight, anilist_character_id)
        VALUES ($1, $2, $3, $4, $5, $6, $7)
        ON CONFLICT (series_id, lower(character_name)) DO UPDATE
        SET base_image_url = COALESCE(EXCLUDED.base_image_url, card_templates.base_image_url),
            anilist_character_id = COALESCE(card_templates.anilist_character_id, EXCLUDED.anilist_character_id)
        "#,
    )
    .bind(character_name)
    .bind(series_id)
    .bind(series_name)
    .bind(base_image_url)
    .bind(rarity_tier)
    .bind(weight)
    .bind(anilist_char_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

fn pick_series_title(title: &MediaTitle) -> Option<String> {
    title
        .english
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            title
                .romaji
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .map(str::to_string)
}

fn candidate_titles(title: &MediaTitle) -> Vec<String> {
    let mut out = Vec::new();
    for raw in [title.english.as_deref(), title.romaji.as_deref()]
        .into_iter()
        .flatten()
    {
        let trimmed = raw.trim();
        if !trimmed.is_empty() && !out.iter().any(|s: &String| s.eq_ignore_ascii_case(trimmed)) {
            out.push(trimmed.to_string());
        }
    }
    out
}

pub fn sanitize_image_url(url: Option<String>) -> Option<String> {
    let url = url?.trim().to_string();
    if url.is_empty() || url.ends_with("/default.jpg") || url.ends_with("/default.png") {
        return None;
    }
    Some(url)
}

pub fn classify_character(favourites: i32, role: Option<&str>) -> (&'static str, i32) {
    if favourites >= 25_000 {
        ("event", 4)
    } else if favourites >= 8_000 {
        ("3d", 12)
    } else if favourites >= 1_500 {
        ("shiny", 40)
    } else if favourites >= 250 || role.is_some_and(|r| r.eq_ignore_ascii_case("MAIN")) {
        ("rare", 180)
    } else {
        ("standard", 1000)
    }
}

pub fn series_id_for_media(media_id: i32, salt: u32) -> String {
    let mut hash: u32 = 2166136261;
    let key = format!("anilist:{media_id}:{salt}");
    for byte in key.as_bytes() {
        hash ^= *byte as u32;
        hash = hash.wrapping_mul(16777619);
    }
    format!("{:06x}", hash & 0x00ff_ffff)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_rarity_tiers_by_favourites_and_role() {
        assert_eq!(classify_character(40_000, Some("MAIN")), ("event", 4));
        assert_eq!(classify_character(10_000, Some("MAIN")), ("3d", 12));
        assert_eq!(classify_character(2_000, Some("SUPPORTING")), ("shiny", 40));
        assert_eq!(classify_character(50, Some("MAIN")), ("rare", 180));
        assert_eq!(classify_character(300, Some("SUPPORTING")), ("rare", 180));
        assert_eq!(classify_character(20, Some("SUPPORTING")), ("standard", 1000));
    }

    #[test]
    fn generates_valid_deterministic_series_ids() {
        let id = series_id_for_media(20, 0);
        assert_eq!(id.len(), 6);
        assert!(id.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')));
        assert_eq!(id, series_id_for_media(20, 0));
        assert_ne!(id, series_id_for_media(20, 1));
    }

    #[test]
    fn filters_anilist_default_placeholder_images() {
        assert!(sanitize_image_url(Some(
            "https://s4.anilist.co/file/anilistcdn/character/large/default.jpg".into()
        ))
        .is_none());
        assert_eq!(
            sanitize_image_url(Some(
                "https://s4.anilist.co/file/anilistcdn/character/large/b17-IazhyjRCWTc6.png".into()
            ))
            .as_deref(),
            Some("https://s4.anilist.co/file/anilistcdn/character/large/b17-IazhyjRCWTc6.png")
        );
    }

    #[test]
    fn parses_anilist_graphql_payload() {
        let sample = r#"{
            "data": {
                "Page": {
                    "pageInfo": { "currentPage": 1, "lastPage": 100, "hasNextPage": true },
                    "media": [
                        {
                            "id": 20,
                            "title": { "english": "Naruto", "romaji": "NARUTO" },
                            "characters": {
                                "edges": [
                                    {
                                        "role": "MAIN",
                                        "node": {
                                            "id": 17,
                                            "name": { "full": "Naruto Uzumaki" },
                                            "image": { "large": "https://s4.anilist.co/file/anilistcdn/character/large/b17.png" },
                                            "favourites": 31000
                                        }
                                    }
                                ]
                            }
                        }
                    ]
                }
            }
        }"#;
        let parsed: GraphQlResponse = serde_json::from_str(sample).unwrap();
        let page = parsed.data.unwrap().page;
        assert_eq!(page.page_info.has_next_page, Some(true));
        assert_eq!(page.media.len(), 1);
        assert_eq!(page.media[0].id, 20);
        let title = page.media[0].title.as_ref().unwrap();
        assert_eq!(pick_series_title(title).as_deref(), Some("Naruto"));
        let edge = &page.media[0].characters.as_ref().unwrap().edges[0];
        assert_eq!(edge.role.as_deref(), Some("MAIN"));
        assert_eq!(edge.node.as_ref().unwrap().id, 17);
    }

    #[test]
    fn parses_sync_cli_options() {
        let opts = SyncOptions::parse_cli(&[
            "--pages".into(),
            "50".into(),
            "--start-page".into(),
            "3".into(),
            "--delay-ms".into(),
            "500".into(),
        ])
        .unwrap();
        assert_eq!(opts.max_pages, Some(50));
        assert_eq!(opts.start_page, 3);
        assert_eq!(opts.delay_ms, 500);

        let all = SyncOptions::parse_cli(&["--all".into()]).unwrap();
        assert_eq!(all.max_pages, None);
    }
}
