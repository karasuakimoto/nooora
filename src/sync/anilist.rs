use std::collections::HashSet;
use std::time::Duration;

use serde::Deserialize;
use sqlx::PgPool;

use crate::error::BotError;
use crate::sync::db::{
    flush_batch, load_sync_cursor, save_sync_cursor, CatalogSource, CharacterDraft, PendingBatch,
    SeriesExtIds, SeriesRegistry,
};
use crate::sync::http::{
    clean_character_name, clean_series_title, retry_delay_secs, sanitize_image_url, RatePacer,
};
use crate::sync::{SyncOptions, SyncSummary};

const ANILIST_ENDPOINT: &str = "https://graphql.anilist.co";
const MEDIA_PER_PAGE: u32 = 50;
const CHARS_PER_MEDIA: u32 = 25;
const MAX_WINDOW_PAGE: u32 = 100; // AniList hard cap: 100 * 50 = 5,000 entries per Page query.

const ANILIST_MEDIA_QUERY: &str = r#"
query ($page: Int!, $perPage: Int!, $charPerPage: Int!, $mediaType: MediaType!) {
  Page(page: $page, perPage: $perPage) {
    pageInfo {
      currentPage
      lastPage
      hasNextPage
    }
    media(type: $mediaType, isAdult: false, sort: [POPULARITY_DESC, ID_DESC]) {
      id
      idMal
      popularity
      synonyms
      title {
        english
        romaji
      }
      characters(sort: [FAVOURITES_DESC, ROLE, ID], page: 1, perPage: $charPerPage) {
        pageInfo {
          hasNextPage
        }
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

const ANILIST_MEDIA_WINDOWED_QUERY: &str = r#"
query ($page: Int!, $perPage: Int!, $charPerPage: Int!, $mediaType: MediaType!, $popularityLesser: Int!) {
  Page(page: $page, perPage: $perPage) {
    pageInfo {
      currentPage
      lastPage
      hasNextPage
    }
    media(type: $mediaType, isAdult: false, popularity_lesser: $popularityLesser, sort: [POPULARITY_DESC, ID_DESC]) {
      id
      idMal
      popularity
      synonyms
      title {
        english
        romaji
      }
      characters(sort: [FAVOURITES_DESC, ROLE, ID], page: 1, perPage: $charPerPage) {
        pageInfo {
          hasNextPage
        }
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

const ANILIST_DEEP_CHARS_QUERY: &str = r#"
query ($mediaId: Int!, $charPage: Int!, $charPerPage: Int!) {
  Media(id: $mediaId) {
    id
    characters(sort: [FAVOURITES_DESC, ROLE, ID], page: $charPage, perPage: $charPerPage) {
      pageInfo {
        hasNextPage
      }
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
"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    Anime,
    Manga,
}

impl MediaKind {
    fn graphql_type(self) -> &'static str {
        match self {
            Self::Anime => "ANIME",
            Self::Manga => "MANGA",
        }
    }

    fn catalog_source(self) -> CatalogSource {
        match self {
            Self::Anime => CatalogSource::Anilist,
            Self::Manga => CatalogSource::AnilistManga,
        }
    }

    fn namespace(self) -> &'static str {
        match self {
            Self::Anime => "anilist",
            Self::Manga => "anilist_manga",
        }
    }

    fn ext_anilist_tag(self) -> &'static str {
        match self {
            Self::Anime => "anilist_anime",
            Self::Manga => "anilist_manga",
        }
    }

    fn ext_mal_tag(self) -> &'static str {
        match self {
            Self::Anime => "mal_anime",
            Self::Manga => "mal_manga",
        }
    }

    fn state_key(self) -> &'static str {
        match self {
            Self::Anime => "anilist_anime",
            Self::Manga => "anilist_manga",
        }
    }
}

#[derive(Debug, Deserialize)]
struct GraphQlResponse {
    data: Option<ResponseData>,
    errors: Option<Vec<GraphQlError>>,
}

#[derive(Debug, Deserialize)]
struct DeepCharsResponse {
    data: Option<DeepCharsData>,
    errors: Option<Vec<GraphQlError>>,
}

#[derive(Debug, Deserialize)]
struct DeepCharsData {
    #[serde(rename = "Media")]
    media: Option<DeepMediaNode>,
}

#[derive(Debug, Deserialize)]
struct DeepMediaNode {
    characters: Option<CharacterConnection>,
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
    #[serde(rename = "idMal", default)]
    id_mal: Option<i32>,
    #[serde(default)]
    popularity: Option<i32>,
    #[serde(default)]
    synonyms: Option<Vec<String>>,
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
    #[serde(rename = "pageInfo", default)]
    page_info: Option<CharPageInfo>,
    edges: Vec<CharacterEdge>,
}

#[derive(Debug, Deserialize)]
struct CharPageInfo {
    #[serde(rename = "hasNextPage", default)]
    has_next_page: Option<bool>,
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

struct DeepCharTarget {
    media_id: i32,
    media_pop: i32,
    series_id: String,
    series_name: String,
}

/// Computes the next `popularity_lesser` window cursor when reaching AniList's
/// 100-page (5,000-entry) depth cap. Guarantees strict progress and prevents
/// infinite loops on flat-popularity tails while recovering boundary ties.
pub fn next_popularity_cursor(
    first_pop: Option<i32>,
    last_pop: Option<i32>,
    prev_cursor: Option<i32>,
) -> Option<i32> {
    let last = last_pop?;
    if last <= 0 {
        return None;
    }
    let first = first_pop.unwrap_or(last);
    if first > last {
        let candidate = last.saturating_add(1);
        if prev_cursor.is_none_or(|prev| candidate < prev) {
            return Some(candidate);
        }
    }
    // Flat popularity plateau (all 5,000 entries share `last`): step strictly below `last`.
    if prev_cursor.is_none_or(|prev| last < prev) {
        Some(last)
    } else {
        None
    }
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

pub fn classify_manga_character(
    favourites: i32,
    role: Option<&str>,
    media_popularity: i32,
) -> (&'static str, i32) {
    if favourites >= 25_000 {
        ("event", 4)
    } else if favourites >= 8_000 {
        ("3d", 12)
    } else if favourites >= 1_500 {
        ("shiny", 40)
    } else if favourites >= 250
        || (media_popularity >= 10_000 && role.is_some_and(|r| r.eq_ignore_ascii_case("MAIN")))
    {
        ("rare", 180)
    } else {
        ("standard", 1000)
    }
}

pub async fn sync_anilist_media(
    pool: &PgPool,
    http: &reqwest::Client,
    registry: &mut SeriesRegistry,
    options: &SyncOptions,
    kind: MediaKind,
    max_pages: Option<u32>,
    summary: &mut SyncSummary,
) -> Result<(), BotError> {
    let mut pacer = RatePacer::new(options.effective_anilist_delay_ms());
    let mut popularity_lesser: Option<i32> = None;
    let mut window_page: u32 = if kind == MediaKind::Anime {
        options.start_page.max(1).min(MAX_WINDOW_PAGE)
    } else {
        1
    };

    if options.resume {
        if let Some(saved) = load_sync_cursor(pool, kind.state_key()).await? {
            if let Some((pop_opt, saved_page)) = parse_anilist_cursor(&saved) {
                popularity_lesser = pop_opt;
                window_page = saved_page.clamp(1, MAX_WINDOW_PAGE);
                tracing::info!(
                    kind = kind.graphql_type(),
                    popularity_lesser = ?popularity_lesser,
                    window_page,
                    "resuming AniList sync from saved cursor"
                );
            }
        }
    }

    let mut pages_done: u32 = 0;
    let mut seen_media_ids: HashSet<i32> = HashSet::new();
    let mut window_first_pop: Option<i32> = None;
    let mut window_last_pop: Option<i32> = None;
    let mut window_new_media: usize = 0;

    tracing::info!(
        kind = kind.graphql_type(),
        start_page = window_page,
        max_pages = ?max_pages,
        deep_char_pages = options.deep_char_pages,
        delay_ms = options.effective_anilist_delay_ms(),
        "starting batched AniList catalog sync"
    );

    loop {
        if let Some(limit) = max_pages {
            if pages_done >= limit {
                break;
            }
        }

        let fetched =
            fetch_anilist_page(http, &mut pacer, kind, window_page, popularity_lesser).await?;
        let has_next = fetched.page_info.has_next_page.unwrap_or(false);
        let last_page = fetched.page_info.last_page;

        if fetched.media.is_empty() {
            let _ = save_sync_cursor(pool, kind.state_key(), None).await;
            break;
        }

        if window_first_pop.is_none() {
            window_first_pop = fetched.media.first().and_then(|m| m.popularity);
        }
        if let Some(pop) = fetched.media.last().and_then(|m| m.popularity) {
            window_last_pop = Some(pop);
        }

        let mut pending = PendingBatch::new();
        let mut drafts = Vec::new();
        let mut deep_targets = Vec::new();

        for media in fetched.media {
            if !seen_media_ids.insert(media.id) {
                continue;
            }
            window_new_media += 1;
            let media_pop = media.popularity.unwrap_or(0);
            let title = media.title.unwrap_or(MediaTitle {
                english: None,
                romaji: None,
            });
            let Some(primary_title) = pick_series_title(&title) else {
                summary.skipped += 1;
                continue;
            };
            let Some(char_conn) = media.characters else {
                summary.skipped += 1;
                continue;
            };
            let has_more_chars = char_conn
                .page_info
                .as_ref()
                .and_then(|pi| pi.has_next_page)
                .unwrap_or(false);
            if char_conn.edges.is_empty() {
                summary.skipped += 1;
                continue;
            }

            let alt_titles = candidate_titles(&title, media.synonyms.as_deref());
            let mut media_drafts = Vec::new();
            for edge in char_conn.edges {
                if let Some(item) = extract_edge(edge, kind, media_pop) {
                    media_drafts.push(item);
                } else {
                    summary.skipped += 1;
                }
            }

            if media_drafts.is_empty() {
                continue;
            }

            let mut external_links = vec![(kind.ext_anilist_tag(), media.id.to_string())];
            if let Some(mal_id) = media.id_mal.filter(|&id| id > 0) {
                external_links.push((kind.ext_mal_tag(), mal_id.to_string()));
            }
            let ext_ids = SeriesExtIds {
                anilist_anime_media_id: if kind == MediaKind::Anime {
                    Some(media.id)
                } else {
                    None
                },
                external_links,
            };

            let (series_id, series_name) = registry.resolve_or_queue(
                kind.namespace(),
                &media.id.to_string(),
                &primary_title,
                &alt_titles,
                &ext_ids,
                &mut pending,
            );

            for (char_id, char_name, image_url, rarity, weight) in media_drafts {
                drafts.push(CharacterDraft {
                    source: kind.catalog_source(),
                    source_key: Some(char_id.to_string()),
                    anilist_char_id: Some(char_id),
                    character_name: char_name,
                    series_id: series_id.clone(),
                    series_name: series_name.clone(),
                    image_url,
                    rarity_tier: rarity,
                    weight,
                });
            }

            if options.deep_char_pages > 0
                && has_more_chars
                && media_pop >= options.deep_char_min_pop
            {
                deep_targets.push(DeepCharTarget {
                    media_id: media.id,
                    media_pop,
                    series_id,
                    series_name,
                });
            }
        }

        let mut page_upserted = flush_batch(pool, &pending, &drafts).await?;
        summary.series_touched += pending.series_inserts.len();

        // Optional follow-up character pagination beyond 25/media for popular titles.
        if !deep_targets.is_empty() {
            let mut deep_drafts = Vec::new();
            for target in deep_targets {
                let mut char_page = 2u32;
                let max_char_page = 1u32.saturating_add(options.deep_char_pages);
                while char_page <= max_char_page {
                    match fetch_deep_char_page(http, &mut pacer, target.media_id, char_page).await {
                        Ok(Some(conn)) => {
                            summary.deep_char_pages += 1;
                            let next_chars = conn
                                .page_info
                                .as_ref()
                                .and_then(|pi| pi.has_next_page)
                                .unwrap_or(false);
                            let mut added_on_page = 0usize;
                            let mut max_fav = 0i32;
                            for edge in conn.edges {
                                let fav = edge
                                    .node
                                    .as_ref()
                                    .and_then(|n| n.favourites)
                                    .unwrap_or(0);
                                if fav > max_fav {
                                    max_fav = fav;
                                }
                                if let Some((char_id, char_name, image_url, rarity, weight)) =
                                    extract_edge(edge, kind, target.media_pop)
                                {
                                    deep_drafts.push(CharacterDraft {
                                        source: kind.catalog_source(),
                                        source_key: Some(char_id.to_string()),
                                        anilist_char_id: Some(char_id),
                                        character_name: char_name,
                                        series_id: target.series_id.clone(),
                                        series_name: target.series_name.clone(),
                                        image_url,
                                        rarity_tier: rarity,
                                        weight,
                                    });
                                    added_on_page += 1;
                                } else {
                                    summary.skipped += 1;
                                }
                            }
                            if !next_chars || added_on_page == 0 || max_fav == 0 {
                                break;
                            }
                            char_page += 1;
                        }
                        Ok(None) => break,
                        Err(err) => {
                            tracing::warn!(
                                media_id = target.media_id,
                                char_page,
                                error = %err,
                                "AniList deep character page failed, skipping remaining pages for media"
                            );
                            break;
                        }
                    }
                }
            }
            if !deep_drafts.is_empty() {
                let empty = PendingBatch::new();
                page_upserted += flush_batch(pool, &empty, &deep_drafts).await?;
            }
        }

        pages_done += 1;
        summary.pages_fetched += 1;
        summary.characters_upserted += page_upserted;
        match kind {
            MediaKind::Anime => {
                summary.anilist_anime_upserted += page_upserted;
            }
            MediaKind::Manga => {
                summary.manga_pages += 1;
                summary.anilist_manga_upserted += page_upserted;
            }
        }

        let hit_depth_cap = window_page >= MAX_WINDOW_PAGE;
        let finished_window = !has_next || hit_depth_cap;

        if pages_done == 1
            || pages_done % 5 == 0
            || finished_window
            || max_pages == Some(pages_done)
        {
            tracing::info!(
                kind = kind.graphql_type(),
                window_page,
                popularity_lesser = ?popularity_lesser,
                pages_done,
                last_page = ?last_page,
                page_upserted,
                total_characters = summary.characters_upserted,
                total_series = summary.series_touched,
                "AniList sync progress"
            );
        }

        if finished_window {
            if !hit_depth_cap {
                // Reached true end of catalog before hitting 5,000-entry cap.
                let _ = save_sync_cursor(pool, kind.state_key(), None).await;
                break;
            }
            if window_new_media == 0 {
                let _ = save_sync_cursor(pool, kind.state_key(), None).await;
                break;
            }
            let Some(next_pop) =
                next_popularity_cursor(window_first_pop, window_last_pop, popularity_lesser)
            else {
                let _ = save_sync_cursor(pool, kind.state_key(), None).await;
                break;
            };
            tracing::info!(
                kind = kind.graphql_type(),
                prev_cursor = ?popularity_lesser,
                next_cursor = next_pop,
                "advancing AniList popularity_lesser window past 5,000-entry depth cap"
            );
            popularity_lesser = Some(next_pop);
            window_page = 1;
            window_first_pop = None;
            window_last_pop = None;
            window_new_media = 0;
        } else {
            window_page += 1;
        }

        let cursor_str = format_anilist_cursor(popularity_lesser, window_page);
        let _ = save_sync_cursor(pool, kind.state_key(), Some(&cursor_str)).await;
    }

    Ok(())
}

fn extract_edge(
    edge: CharacterEdge,
    kind: MediaKind,
    media_pop: i32,
) -> Option<(i32, String, String, &'static str, i32)> {
    let character = edge.node?;
    let raw_name = character.name.and_then(|n| n.full)?;
    let char_name = clean_character_name(&raw_name)?;
    let image_url = sanitize_image_url(character.image.and_then(|i| i.large))?;
    let fav = character.favourites.unwrap_or(0);
    let (rarity, weight) = match kind {
        MediaKind::Anime => classify_character(fav, edge.role.as_deref()),
        MediaKind::Manga => classify_manga_character(fav, edge.role.as_deref(), media_pop),
    };
    Some((character.id, char_name, image_url, rarity, weight))
}

fn format_anilist_cursor(popularity_lesser: Option<i32>, window_page: u32) -> String {
    match popularity_lesser {
        Some(pop) => format!("pop:{pop}:page:{window_page}"),
        None => format!("pop:none:page:{window_page}"),
    }
}

fn parse_anilist_cursor(raw: &str) -> Option<(Option<i32>, u32)> {
    let parts: Vec<&str> = raw.split(':').collect();
    if parts.len() != 4 || parts[0] != "pop" || parts[2] != "page" {
        return None;
    }
    let pop = if parts[1] == "none" {
        None
    } else {
        Some(parts[1].parse::<i32>().ok()?)
    };
    let page = parts[3].parse::<u32>().ok()?;
    Some((pop, page))
}

async fn fetch_anilist_page(
    http: &reqwest::Client,
    pacer: &mut RatePacer,
    kind: MediaKind,
    page: u32,
    popularity_lesser: Option<i32>,
) -> Result<MediaPage, BotError> {
    let payload = match popularity_lesser {
        Some(pop) => serde_json::json!({
            "query": ANILIST_MEDIA_WINDOWED_QUERY,
            "variables": {
                "page": page,
                "perPage": MEDIA_PER_PAGE,
                "charPerPage": CHARS_PER_MEDIA,
                "mediaType": kind.graphql_type(),
                "popularityLesser": pop
            }
        }),
        None => serde_json::json!({
            "query": ANILIST_MEDIA_QUERY,
            "variables": {
                "page": page,
                "perPage": MEDIA_PER_PAGE,
                "charPerPage": CHARS_PER_MEDIA,
                "mediaType": kind.graphql_type()
            }
        }),
    };

    let body: GraphQlResponse = post_anilist_json(http, pacer, &payload, page).await?;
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
    Ok(data.page)
}

async fn fetch_deep_char_page(
    http: &reqwest::Client,
    pacer: &mut RatePacer,
    media_id: i32,
    char_page: u32,
) -> Result<Option<CharacterConnection>, BotError> {
    let payload = serde_json::json!({
        "query": ANILIST_DEEP_CHARS_QUERY,
        "variables": {
            "mediaId": media_id,
            "charPage": char_page,
            "charPerPage": CHARS_PER_MEDIA
        }
    });
    let body: DeepCharsResponse = post_anilist_json(http, pacer, &payload, char_page).await?;
    if let Some(errors) = body.errors {
        let joined = errors
            .into_iter()
            .map(|e| e.message)
            .collect::<Vec<_>>()
            .join("; ");
        return Err(BotError::user_message(format!(
            "AniList deep character error on media {media_id} page {char_page}: {joined}"
        )));
    }
    Ok(body.data.and_then(|d| d.media).and_then(|m| m.characters))
}

async fn post_anilist_json<T: serde::de::DeserializeOwned>(
    http: &reqwest::Client,
    pacer: &mut RatePacer,
    payload: &serde_json::Value,
    page: u32,
) -> Result<T, BotError> {
    for attempt in 0..5u32 {
        pacer.wait().await;
        let response = http
            .post(ANILIST_ENDPOINT)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json")
            .json(payload)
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
        let headers = response.headers().clone();

        if status.as_u16() == 429 || status.is_server_error() {
            if attempt + 1 >= 5 {
                return Err(BotError::user_message(format!(
                    "AniList returned HTTP {} on page {page}",
                    status.as_u16()
                )));
            }
            let wait = retry_delay_secs(&headers, attempt);
            tracing::warn!(page, status = status.as_u16(), wait, "AniList rate-limited or busy, sleeping");
            tokio::time::sleep(Duration::from_secs(wait)).await;
            continue;
        }

        if !status.is_success() {
            return Err(BotError::user_message(format!(
                "AniList returned HTTP {} on page {page}",
                status.as_u16()
            )));
        }

        let parsed: T = response.json().await?;
        pacer.adapt_from_headers(&headers).await;
        return Ok(parsed);
    }

    Err(BotError::user_message("AniList sync exceeded retries"))
}

fn pick_series_title(title: &MediaTitle) -> Option<String> {
    title
        .english
        .as_deref()
        .and_then(clean_series_title)
        .or_else(|| title.romaji.as_deref().and_then(clean_series_title))
}

fn candidate_titles(title: &MediaTitle, synonyms: Option<&[String]>) -> Vec<String> {
    let mut out = Vec::new();
    for raw in [title.english.as_deref(), title.romaji.as_deref()]
        .into_iter()
        .flatten()
    {
        if let Some(cleaned) = clean_series_title(raw) {
            if !out.iter().any(|s: &String| s.eq_ignore_ascii_case(&cleaned)) {
                out.push(cleaned);
            }
        }
    }
    if let Some(syns) = synonyms {
        for syn in syns.iter().take(8) {
            if let Some(cleaned) = clean_series_title(syn) {
                if cleaned.chars().count() >= 3
                    && !out.iter().any(|s: &String| s.eq_ignore_ascii_case(&cleaned))
                {
                    out.push(cleaned);
                }
            }
        }
    }
    out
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
    fn classifies_manga_characters_with_popularity_guard() {
        assert_eq!(classify_manga_character(30_000, Some("MAIN"), 5_000), ("event", 4));
        assert_eq!(classify_manga_character(50, Some("MAIN"), 50_000), ("rare", 180));
        assert_eq!(classify_manga_character(50, Some("MAIN"), 2_000), ("standard", 1000));
        assert_eq!(classify_manga_character(400, Some("SUPPORTING"), 500), ("rare", 180));
    }

    #[test]
    fn anilist_popularity_window_cursor_strictly_decreases() {
        // Normal decreasing window: uses last + 1 to recover boundary ties.
        assert_eq!(next_popularity_cursor(Some(500_000), Some(1_500), None), Some(1_501));
        assert_eq!(next_popularity_cursor(Some(1_500), Some(200), Some(1_501)), Some(201));
        // Flat plateau where all 5,000 items have popularity == 100: steps strictly below 100.
        assert_eq!(next_popularity_cursor(Some(100), Some(100), Some(101)), Some(100));
        assert_eq!(next_popularity_cursor(Some(100), Some(100), Some(100)), None);
        // Zero tail terminates cleanly.
        assert_eq!(next_popularity_cursor(Some(5), Some(0), Some(10)), None);
        assert_eq!(next_popularity_cursor(None, None, None), None);
    }

    #[test]
    fn parses_anilist_graphql_payload_with_window_and_deep_chars() {
        let sample = r#"{
            "data": {
                "Page": {
                    "pageInfo": { "currentPage": 1, "lastPage": 100, "hasNextPage": true },
                    "media": [
                        {
                            "id": 20,
                            "idMal": 20,
                            "popularity": 512000,
                            "synonyms": ["NARUTO", "Naruto Part 1"],
                            "title": { "english": "Naruto", "romaji": "NARUTO" },
                            "characters": {
                                "pageInfo": { "hasNextPage": true },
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
        assert_eq!(page.media[0].id_mal, Some(20));
        assert_eq!(page.media[0].popularity, Some(512_000));
        let title = page.media[0].title.as_ref().unwrap();
        assert_eq!(pick_series_title(title).as_deref(), Some("Naruto"));
        let conn = page.media[0].characters.as_ref().unwrap();
        assert_eq!(conn.page_info.as_ref().unwrap().has_next_page, Some(true));
        assert_eq!(conn.edges[0].role.as_deref(), Some("MAIN"));
        assert_eq!(conn.edges[0].node.as_ref().unwrap().id, 17);
    }

    #[test]
    fn roundtrips_anilist_resume_cursor() {
        let c1 = format_anilist_cursor(None, 7);
        assert_eq!(parse_anilist_cursor(&c1), Some((None, 7)));
        let c2 = format_anilist_cursor(Some(1501), 12);
        assert_eq!(parse_anilist_cursor(&c2), Some((Some(1501), 12)));
        assert_eq!(parse_anilist_cursor("bad"), None);
    }
}
