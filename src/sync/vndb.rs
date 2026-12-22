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

const VNDB_CHARACTER_ENDPOINT: &str = "https://api.vndb.org/kana/character";
const VNDB_RESULTS_PER_PAGE: u32 = 100;
const VNDB_FIELDS: &str = "id, name, original, image{id, url, dims, sexual, violence, votecount}, vns{id, title, alttitle, olang, role, popularity, rating, votecount}";
const VNDB_STATE_KEY: &str = "vndb";

#[derive(Debug, Deserialize)]
struct VndbResponse {
    results: Vec<VndbCharacter>,
    #[serde(default)]
    more: bool,
}

#[derive(Debug, Deserialize)]
struct VndbCharacter {
    id: String,
    name: Option<String>,
    #[allow(dead_code)]
    original: Option<String>,
    image: Option<VndbImage>,
    #[serde(default)]
    vns: Vec<VndbVn>,
}

#[derive(Debug, Deserialize)]
struct VndbImage {
    url: Option<String>,
    dims: Option<Vec<u32>>,
    sexual: Option<f64>,
    violence: Option<f64>,
    #[allow(dead_code)]
    votecount: Option<i32>,
}

#[derive(Debug, Deserialize, Clone)]
struct VndbVn {
    id: String,
    title: Option<String>,
    alttitle: Option<String>,
    role: Option<String>,
    popularity: Option<f64>,
    #[allow(dead_code)]
    rating: Option<f64>,
    votecount: Option<i32>,
}

pub fn classify_vndb_character(votecount: i32, role: Option<&str>) -> (&'static str, i32) {
    let is_main = is_main_role(role);
    if is_main && votecount >= 8_000 {
        ("3d", 12)
    } else if is_main && votecount >= 2_500 {
        ("shiny", 40)
    } else if (is_main && votecount >= 500) || votecount >= 8_000 {
        ("rare", 180)
    } else {
        ("standard", 1000)
    }
}

fn is_main_role(role: Option<&str>) -> bool {
    matches!(
        role.map(|r| r.to_ascii_lowercase()).as_deref(),
        Some("main" | "primary")
    )
}

fn role_priority(role: Option<&str>) -> u8 {
    match role.map(|r| r.to_ascii_lowercase()).as_deref() {
        Some("primary") => 3,
        Some("main") => 3,
        Some("side") => 2,
        Some("appears") => 1,
        _ => 0,
    }
}

fn select_best_vn(vns: &[VndbVn]) -> Option<&VndbVn> {
    vns.iter()
        .filter(|vn| vn.title.as_deref().and_then(clean_series_title).is_some())
        .max_by(|a, b| {
            let role_cmp = role_priority(a.role.as_deref()).cmp(&role_priority(b.role.as_deref()));
            if role_cmp != std::cmp::Ordering::Equal {
                return role_cmp;
            }
            let votes_cmp = a.votecount.unwrap_or(0).cmp(&b.votecount.unwrap_or(0));
            if votes_cmp != std::cmp::Ordering::Equal {
                return votes_cmp;
            }
            let pop_a = a.popularity.unwrap_or(0.0);
            let pop_b = b.popularity.unwrap_or(0.0);
            let pop_cmp = pop_a.total_cmp(&pop_b);
            if pop_cmp != std::cmp::Ordering::Equal {
                return pop_cmp;
            }
            // Deterministic tie-breaker: lower VN id preferred.
            b.id.cmp(&a.id)
        })
}

fn is_sfw_image(img: &VndbImage, best_vn_votes: i32) -> Option<String> {
    let url = sanitize_image_url(img.url.clone())?;
    if let Some(dims) = &img.dims {
        if dims.len() >= 2 && (dims[0] < 80 || dims[1] < 80) {
            return None;
        }
    }
    if let Some(sexual) = img.sexual {
        if sexual > 0.5 {
            return None;
        }
    } else if best_vn_votes < 50 {
        // Unvoted image on a low-vote VN: skip to avoid unflagged NSFW artwork.
        return None;
    }
    if let Some(violence) = img.violence {
        if violence > 1.0 {
            return None;
        }
    }
    Some(url)
}

pub async fn sync_vndb(
    pool: &PgPool,
    http: &reqwest::Client,
    registry: &mut SeriesRegistry,
    options: &SyncOptions,
    summary: &mut SyncSummary,
) -> Result<(), BotError> {
    let mut pacer = RatePacer::new(options.effective_vndb_delay_ms());
    let mut cursor: Option<String> = if let Some(ref manual) = options.vndb_after {
        normalize_vndb_cursor(manual)
    } else if options.resume {
        load_sync_cursor(pool, VNDB_STATE_KEY)
            .await?
            .and_then(|c| normalize_vndb_cursor(&c))
    } else if options.start_page > 1 {
        let offset = (options.start_page - 1).saturating_mul(VNDB_RESULTS_PER_PAGE);
        if offset > 0 {
            Some(format!("c{offset}"))
        } else {
            None
        }
    } else {
        None
    };

    let max_pages = options.vndb_pages;
    let min_votes = options.vndb_min_votes;
    let mut pages_done: u32 = 0;

    tracing::info!(
        cursor = %cursor.as_deref().unwrap_or("start"),
        max_pages = ?max_pages,
        min_votes,
        delay_ms = options.effective_vndb_delay_ms(),
        "starting VNDB Kana API v2 character sync"
    );

    loop {
        if let Some(limit) = max_pages {
            if pages_done >= limit {
                break;
            }
        }

        let resp = fetch_vndb_page(http, &mut pacer, cursor.as_deref()).await?;
        if resp.results.is_empty() {
            let _ = save_sync_cursor(pool, VNDB_STATE_KEY, None).await;
            break;
        }

        let Some(last_id) = resp.results.last().map(|c| c.id.clone()) else {
            break;
        };
        let has_more = resp.more;

        let mut pending = PendingBatch::new();
        let mut drafts = Vec::new();

        for ch in resp.results {
            let Some(best_vn) = select_best_vn(&ch.vns).cloned() else {
                summary.skipped += 1;
                continue;
            };
            let vn_votes = best_vn.votecount.unwrap_or(0);
            let is_appears = best_vn
                .role
                .as_deref()
                .is_some_and(|r| r.eq_ignore_ascii_case("appears"));
            if vn_votes < min_votes || (is_appears && vn_votes < 200) {
                summary.skipped += 1;
                continue;
            }
            let Some(char_name) = ch.name.as_deref().and_then(clean_character_name) else {
                summary.skipped += 1;
                continue;
            };
            let Some(img) = ch.image.as_ref().and_then(|i| is_sfw_image(i, vn_votes)) else {
                summary.skipped += 1;
                continue;
            };
            let Some(primary_title) = best_vn.title.as_deref().and_then(clean_series_title) else {
                summary.skipped += 1;
                continue;
            };
            let mut alt_titles = vec![primary_title.clone()];
            if let Some(alt) = best_vn.alttitle.as_deref().and_then(clean_series_title) {
                if !alt.eq_ignore_ascii_case(&primary_title) {
                    alt_titles.push(alt);
                }
            }
            let ext_ids = SeriesExtIds {
                anilist_anime_media_id: None,
                external_links: vec![("vndb", best_vn.id.clone())],
            };
            let (series_id, series_name) = registry.resolve_or_queue(
                "vndb",
                &best_vn.id,
                &primary_title,
                &alt_titles,
                &ext_ids,
                &mut pending,
            );
            let (rarity, weight) = classify_vndb_character(vn_votes, best_vn.role.as_deref());
            drafts.push(CharacterDraft {
                source: CatalogSource::Vndb,
                source_key: Some(ch.id),
                anilist_char_id: None,
                character_name: char_name,
                series_id,
                series_name,
                image_url: img,
                rarity_tier: rarity,
                weight,
            });
        }

        let page_upserted = flush_batch(pool, &pending, &drafts).await?;
        pages_done += 1;
        summary.pages_fetched += 1;
        summary.vndb_pages += 1;
        summary.series_touched += pending.series_inserts.len();
        summary.vndb_upserted += page_upserted;
        summary.characters_upserted += page_upserted;

        if cursor.as_deref() == Some(last_id.as_str()) {
            break;
        }
        cursor = Some(last_id.clone());
        let _ = save_sync_cursor(
            pool,
            VNDB_STATE_KEY,
            if has_more { Some(&last_id) } else { None },
        )
        .await;

        if pages_done == 1 || pages_done % 10 == 0 || !has_more || max_pages == Some(pages_done) {
            tracing::info!(
                pages_done,
                cursor = %last_id,
                page_upserted,
                vndb_total = summary.vndb_upserted,
                "VNDB sync progress"
            );
        }

        if !has_more {
            break;
        }
    }

    Ok(())
}

pub(crate) fn normalize_vndb_cursor(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let digits = trimmed
        .strip_prefix('c')
        .or_else(|| trimmed.strip_prefix('C'))
        .unwrap_or(trimmed);
    if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let num: u64 = digits.parse().ok()?;
    if num == 0 {
        return None;
    }
    Some(format!("c{num}"))
}

fn build_vndb_filter(after_id: Option<&str>) -> serde_json::Value {
    match after_id {
        Some(id) => serde_json::json!(["id", ">", id]),
        None => serde_json::json!(["id", ">=", "c1"]),
    }
}

async fn fetch_vndb_page(
    http: &reqwest::Client,
    pacer: &mut RatePacer,
    after_id: Option<&str>,
) -> Result<VndbResponse, BotError> {
    let cursor_label = after_id.unwrap_or("start");
    let payload = serde_json::json!({
        "filters": build_vndb_filter(after_id),
        "fields": VNDB_FIELDS,
        "sort": "id",
        "results": VNDB_RESULTS_PER_PAGE
    });

    for attempt in 0..5u32 {
        pacer.wait().await;
        let response = http
            .post(VNDB_CHARACTER_ENDPOINT)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json")
            .json(&payload)
            .send()
            .await;

        let response = match response {
            Ok(resp) => resp,
            Err(err) if attempt + 1 < 5 => {
                let wait = 2u64 << attempt;
                tracing::warn!(cursor = cursor_label, attempt = attempt + 1, wait, error = %err, "VNDB request failed, retrying");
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
                    "VNDB returned HTTP {} at cursor {cursor_label}",
                    status.as_u16()
                )));
            }
            let wait = retry_delay_secs(&headers, attempt);
            tracing::warn!(cursor = cursor_label, status = status.as_u16(), wait, "VNDB throttled or busy, sleeping");
            tokio::time::sleep(Duration::from_secs(wait)).await;
            continue;
        }

        if !status.is_success() {
            return Err(BotError::user_message(format!(
                "VNDB returned HTTP {} at cursor {cursor_label}",
                status.as_u16()
            )));
        }

        return response.json::<VndbResponse>().await.map_err(BotError::from);
    }

    Err(BotError::user_message("VNDB sync exceeded retries"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_vndb_nsfw_and_picks_primary_high_vote_vn() {
        let sample = r#"{
            "more": true,
            "results": [
                {
                    "id": "c1",
                    "name": "Saber",
                    "original": "セイバー",
                    "image": {
                        "url": "https://t.vndb.org/ch/52/175652.jpg",
                        "dims": [256, 384],
                        "sexual": 0.0,
                        "violence": 0.0,
                        "votecount": 12
                    },
                    "vns": [
                        {
                            "id": "v999",
                            "title": "Fate/hollow ataraxia Fan Disc",
                            "alttitle": null,
                            "role": "side",
                            "popularity": 12.5,
                            "rating": 75.0,
                            "votecount": 300
                        },
                        {
                            "id": "v11",
                            "title": "Fate/stay night",
                            "alttitle": "フェイト/ステイナイト",
                            "role": "primary",
                            "popularity": 94.12,
                            "rating": 86.4,
                            "votecount": 16400
                        }
                    ]
                },
                {
                    "id": "c2",
                    "name": "NSFW Char",
                    "image": {
                        "url": "https://t.vndb.org/ch/01/1.jpg",
                        "dims": [200, 300],
                        "sexual": 1.2,
                        "violence": 0.0,
                        "votecount": 3
                    },
                    "vns": [
                        { "id": "v2", "title": "Test VN", "role": "main", "popularity": 10.0, "rating": 70.0, "votecount": 500 }
                    ]
                },
                {
                    "id": "c3",
                    "name": "Orphan Char",
                    "image": {
                        "url": "https://t.vndb.org/ch/02/2.jpg",
                        "dims": [200, 300],
                        "sexual": 0.0,
                        "violence": 0.0,
                        "votecount": 1
                    },
                    "vns": []
                }
            ]
        }"#;
        let parsed: VndbResponse = serde_json::from_str(sample).unwrap();
        assert!(parsed.more);
        assert_eq!(parsed.results.len(), 3);

        let saber = &parsed.results[0];
        let best = select_best_vn(&saber.vns).unwrap();
        assert_eq!(best.id, "v11");
        assert_eq!(best.title.as_deref(), Some("Fate/stay night"));
        assert!(is_sfw_image(saber.image.as_ref().unwrap(), best.votecount.unwrap()).is_some());
        assert_eq!(classify_vndb_character(16_400, best.role.as_deref()), ("3d", 12));

        let nsfw = &parsed.results[1];
        assert!(is_sfw_image(nsfw.image.as_ref().unwrap(), 500).is_none());

        let orphan = &parsed.results[2];
        assert!(select_best_vn(&orphan.vns).is_none());
    }

    #[test]
    fn vndb_rarity_never_emits_event_and_respects_boundaries() {
        assert_eq!(classify_vndb_character(12_000, Some("main")), ("3d", 12));
        assert_eq!(classify_vndb_character(3_000, Some("primary")), ("shiny", 40));
        assert_eq!(classify_vndb_character(600, Some("main")), ("rare", 180));
        assert_eq!(classify_vndb_character(9_000, Some("side")), ("rare", 180));
        assert_eq!(classify_vndb_character(100, Some("side")), ("standard", 1000));
    }

    #[test]
    fn normalizes_vndb_manual_cursors_and_builds_valid_filters() {
        assert_eq!(normalize_vndb_cursor("c5000").as_deref(), Some("c5000"));
        assert_eq!(normalize_vndb_cursor("5000").as_deref(), Some("c5000"));
        assert_eq!(normalize_vndb_cursor("c0005").as_deref(), Some("c5"));
        assert_eq!(normalize_vndb_cursor("c0"), None);
        assert_eq!(normalize_vndb_cursor("0"), None);
        assert_eq!(normalize_vndb_cursor("cabc"), None);
        assert_eq!(normalize_vndb_cursor("bad"), None);

        assert_eq!(build_vndb_filter(None), serde_json::json!(["id", ">=", "c1"]));
        assert_eq!(
            build_vndb_filter(Some("c500")),
            serde_json::json!(["id", ">", "c500"])
        );
    }
}
