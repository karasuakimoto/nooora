use sqlx::PgPool;

use crate::db::{self, quests};
use crate::error::BotError;
use crate::models::{Cosmetics, OwnedCard, TemplateRow};

pub const PAGE_SIZE: i64 = 8;
pub const COSMETICS_PAGE_SIZE: i64 = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardSort {
    Newest,
    Rarest,
    Print,
}

impl CardSort {
    pub fn from_code(code: &str) -> Self {
        match code {
            "r" | "rarest" => Self::Rarest,
            "p" | "print" => Self::Print,
            _ => Self::Newest,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::Newest => "n",
            Self::Rarest => "r",
            Self::Print => "p",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Newest => "Newest",
            Self::Rarest => "Rarest",
            Self::Print => "Print #",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, sqlx::FromRow)]
pub struct RarityCounts {
    pub standard: i64,
    pub rare: i64,
    pub shiny: i64,
    pub three_d: i64,
    pub event: i64,
    pub total: i64,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct SearchHit {
    pub template_id: i64,
    pub character_name: String,
    pub series_name: String,
    pub series_id: String,
    pub rarity_tier: String,
    #[allow(dead_code)]
    pub base_image_url: Option<String>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct AlbumRow {
    pub album_id: i64,
    pub name: String,
    pub cards: i64,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct OwnedCosmetic {
    pub cosmetic_id: String,
    pub kind: String,
    pub name: String,
    pub rarity: String,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct CollectorLeaderRow {
    pub user_id: i64,
    pub cards: i64,
    pub score: i64,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct GoldLeaderRow {
    pub user_id: i64,
    pub gold: i64,
    pub total_drops: i32,
}

pub async fn inventory(
    pool: &PgPool,
    owner_id: i64,
    page: i64,
) -> Result<(Vec<OwnedCard>, i64), BotError> {
    inventory_filtered(pool, owner_id, page, CardSort::Newest, None).await
}

pub async fn inventory_filtered(
    pool: &PgPool,
    owner_id: i64,
    page: i64,
    sort: CardSort,
    rarity_filter: Option<&str>,
) -> Result<(Vec<OwnedCard>, i64), BotError> {
    let filter = rarity_filter.and_then(normalize_rarity_filter);
    let total: i64 = sqlx::query_scalar(
        r#"
        SELECT COUNT(*)
        FROM card_instances i
        JOIN card_templates t ON t.template_id = i.template_id
        WHERE i.owner_id = $1
          AND ($2::text IS NULL OR t.rarity_tier = $2)
        "#,
    )
    .bind(owner_id)
    .bind(filter)
    .fetch_one(pool)
    .await?;

    let total_pages = ((total.max(1) + PAGE_SIZE - 1) / PAGE_SIZE).max(1);
    let page = page.clamp(0, total_pages - 1);

    let sql = match sort {
        CardSort::Newest => {
            r#"
            SELECT i.card_uid, i.owner_id, i.template_id, i.print_number, i.variant, i.cosmetics,
                   i.hold_kind, i.hold_ref,
                   t.character_name, t.series_id, t.series_name, t.base_image_url, t.rarity_tier
            FROM card_instances i
            JOIN card_templates t ON t.template_id = i.template_id
            WHERE i.owner_id = $1
              AND ($4::text IS NULL OR t.rarity_tier = $4)
            ORDER BY i.created_at DESC, i.card_uid
            LIMIT $2 OFFSET $3
            "#
        }
        CardSort::Rarest => {
            r#"
            SELECT i.card_uid, i.owner_id, i.template_id, i.print_number, i.variant, i.cosmetics,
                   i.hold_kind, i.hold_ref,
                   t.character_name, t.series_id, t.series_name, t.base_image_url, t.rarity_tier
            FROM card_instances i
            JOIN card_templates t ON t.template_id = i.template_id
            WHERE i.owner_id = $1
              AND ($4::text IS NULL OR t.rarity_tier = $4)
            ORDER BY CASE t.rarity_tier
                WHEN 'event' THEN 5
                WHEN '3d' THEN 4
                WHEN 'shiny' THEN 3
                WHEN 'rare' THEN 2
                ELSE 1
            END DESC, i.print_number ASC, i.created_at DESC, i.card_uid
            LIMIT $2 OFFSET $3
            "#
        }
        CardSort::Print => {
            r#"
            SELECT i.card_uid, i.owner_id, i.template_id, i.print_number, i.variant, i.cosmetics,
                   i.hold_kind, i.hold_ref,
                   t.character_name, t.series_id, t.series_name, t.base_image_url, t.rarity_tier
            FROM card_instances i
            JOIN card_templates t ON t.template_id = i.template_id
            WHERE i.owner_id = $1
              AND ($4::text IS NULL OR t.rarity_tier = $4)
            ORDER BY i.print_number ASC, i.created_at DESC, i.card_uid
            LIMIT $2 OFFSET $3
            "#
        }
    };

    let cards = sqlx::query_as::<_, OwnedCard>(sql)
        .bind(owner_id)
        .bind(PAGE_SIZE)
        .bind(page * PAGE_SIZE)
        .bind(filter)
        .fetch_all(pool)
        .await?;
    Ok((cards, total))
}

fn normalize_rarity_filter(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "standard" => Some("standard"),
        "rare" => Some("rare"),
        "shiny" => Some("shiny"),
        "3d" => Some("3d"),
        "event" => Some("event"),
        _ => None,
    }
}

pub async fn rarity_breakdown(pool: &PgPool, owner_id: i64) -> Result<RarityCounts, BotError> {
    sqlx::query_as::<_, RarityCounts>(
        r#"
        SELECT
            COUNT(*) FILTER (WHERE t.rarity_tier = 'standard') AS standard,
            COUNT(*) FILTER (WHERE t.rarity_tier = 'rare') AS rare,
            COUNT(*) FILTER (WHERE t.rarity_tier = 'shiny') AS shiny,
            COUNT(*) FILTER (WHERE t.rarity_tier = '3d') AS three_d,
            COUNT(*) FILTER (WHERE t.rarity_tier = 'event') AS event,
            COUNT(*) AS total
        FROM card_instances i
        JOIN card_templates t ON t.template_id = i.template_id
        WHERE i.owner_id = $1
        "#,
    )
    .bind(owner_id)
    .fetch_one(pool)
    .await
    .map_err(BotError::from)
}

pub async fn find_card(pool: &PgPool, card_uid: &str) -> Result<Option<OwnedCard>, BotError> {
    sqlx::query_as::<_, OwnedCard>(
        r#"
        SELECT i.card_uid, i.owner_id, i.template_id, i.print_number, i.variant, i.cosmetics,
               i.hold_kind, i.hold_ref,
               t.character_name, t.series_id, t.series_name, t.base_image_url, t.rarity_tier
        FROM card_instances i
        JOIN card_templates t ON t.template_id = i.template_id
        WHERE i.card_uid = $1
        "#,
    )
    .bind(card_uid)
    .fetch_optional(pool)
    .await
    .map_err(BotError::from)
}

pub async fn find_template(
    pool: &PgPool,
    template_id: i64,
) -> Result<Option<TemplateRow>, BotError> {
    sqlx::query_as::<_, TemplateRow>(
        r#"
        SELECT template_id, character_name, series_id, series_name, base_image_url, rarity_tier, weight
        FROM card_templates
        WHERE template_id = $1
        "#,
    )
    .bind(template_id)
    .fetch_optional(pool)
    .await
    .map_err(BotError::from)
}

pub async fn search(pool: &PgPool, query: &str) -> Result<Vec<SearchHit>, BotError> {
    let trimmed = query.trim();
    let pattern = like_pattern(trimmed);
    let series_id = if trimmed.len() == 6 {
        trimmed.to_ascii_lowercase()
    } else {
        String::new()
    };
    let trgm = sqlx::query_as::<_, SearchHit>(
        r#"
        SELECT template_id, character_name, series_name, series_id, rarity_tier, base_image_url
        FROM card_templates
        WHERE series_id = $2
           OR character_name ILIKE $1 ESCAPE '\'
           OR series_name ILIKE $1 ESCAPE '\'
           OR similarity(character_name, $3) > 0.2
        ORDER BY (series_id = $2) DESC, (base_image_url IS NOT NULL) DESC, similarity(character_name, $3) DESC, weight DESC, character_name
        LIMIT 10
        "#,
    )
    .bind(&pattern)
    .bind(&series_id)
    .bind(trimmed)
    .fetch_all(pool)
    .await;
    match trgm {
        Ok(rows) => Ok(rows),
        Err(err) if missing_similarity(&err) => sqlx::query_as::<_, SearchHit>(
            r#"
            SELECT template_id, character_name, series_name, series_id, rarity_tier, base_image_url
            FROM card_templates
            WHERE character_name ILIKE $1 ESCAPE '\'
               OR series_name ILIKE $1 ESCAPE '\'
               OR series_id = $2
            ORDER BY (series_id = $2) DESC, (base_image_url IS NOT NULL) DESC, weight DESC, character_name
            LIMIT 10
            "#,
        )
        .bind(&pattern)
        .bind(&series_id)
        .fetch_all(pool)
        .await
        .map_err(BotError::from),
        Err(err) => Err(BotError::from(err)),
    }
}

pub async fn update_cosmetics(
    pool: &PgPool,
    owner_id: i64,
    card_uid: &str,
    cosmetics: Cosmetics,
    bump_quest: bool,
) -> Result<(), BotError> {
    let mut tx = db::begin(pool).await?;
    for id in [
        cosmetics.frame_id.as_deref(),
        cosmetics.filter_id.as_deref(),
        cosmetics.effect_3d_id.as_deref(),
        cosmetics.font_family.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        let owned: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM user_cosmetics WHERE user_id = $1 AND cosmetic_id = $2)",
        )
        .bind(owner_id)
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
        if !owned {
            return Err(BotError::user_message(format!(
                "you do not own cosmetic `{id}`"
            )));
        }
    }
    let updated = sqlx::query(
        r#"
        UPDATE card_instances
        SET cosmetics = $3
        WHERE card_uid = $1 AND owner_id = $2
        "#,
    )
    .bind(card_uid)
    .bind(owner_id)
    .bind(sqlx::types::Json(&cosmetics))
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() == 0 {
        return Err(BotError::user_message("that card is not in your inventory"));
    }
    if bump_quest {
        quests::bump(&mut tx, owner_id, "apply_cosmetic", 1, chrono::Utc::now()).await?;
    }
    tx.commit().await?;
    Ok(())
}

pub async fn user_cosmetics(
    pool: &PgPool,
    owner_id: i64,
    page: i64,
) -> Result<(Vec<OwnedCosmetic>, i64), BotError> {
    let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM user_cosmetics WHERE user_id = $1")
        .bind(owner_id)
        .fetch_one(pool)
        .await?;
    let total_pages = ((total.max(1) + COSMETICS_PAGE_SIZE - 1) / COSMETICS_PAGE_SIZE).max(1);
    let page = page.clamp(0, total_pages - 1);
    let rows = sqlx::query_as::<_, OwnedCosmetic>(
        r#"
        SELECT c.cosmetic_id, c.kind, c.name, c.rarity
        FROM user_cosmetics u
        JOIN cosmetics c ON c.cosmetic_id = u.cosmetic_id
        WHERE u.user_id = $1
        ORDER BY u.acquired_at DESC, c.cosmetic_id
        LIMIT $2 OFFSET $3
        "#,
    )
    .bind(owner_id)
    .bind(COSMETICS_PAGE_SIZE)
    .bind(page * COSMETICS_PAGE_SIZE)
    .fetch_all(pool)
    .await?;
    Ok((rows, total))
}

pub async fn owned_cosmetics_for_select(
    pool: &PgPool,
    owner_id: i64,
    limit: i64,
) -> Result<Vec<OwnedCosmetic>, BotError> {
    sqlx::query_as::<_, OwnedCosmetic>(
        r#"
        SELECT c.cosmetic_id, c.kind, c.name, c.rarity
        FROM user_cosmetics u
        JOIN cosmetics c ON c.cosmetic_id = u.cosmetic_id
        WHERE u.user_id = $1
        ORDER BY u.acquired_at DESC, c.cosmetic_id
        LIMIT $2
        "#,
    )
    .bind(owner_id)
    .bind(limit.clamp(1, 25))
    .fetch_all(pool)
    .await
    .map_err(BotError::from)
}

pub async fn find_owned_cosmetic(
    pool: &PgPool,
    owner_id: i64,
    cosmetic_id: &str,
) -> Result<Option<OwnedCosmetic>, BotError> {
    sqlx::query_as::<_, OwnedCosmetic>(
        r#"
        SELECT c.cosmetic_id, c.kind, c.name, c.rarity
        FROM user_cosmetics u
        JOIN cosmetics c ON c.cosmetic_id = u.cosmetic_id
        WHERE u.user_id = $1 AND u.cosmetic_id = $2
        "#,
    )
    .bind(owner_id)
    .bind(cosmetic_id)
    .fetch_optional(pool)
    .await
    .map_err(BotError::from)
}

pub async fn collector_leaderboard(pool: &PgPool) -> Result<Vec<CollectorLeaderRow>, BotError> {
    sqlx::query_as::<_, CollectorLeaderRow>(
        r#"
        SELECT
            i.owner_id AS user_id,
            COUNT(*)::bigint AS cards,
            COALESCE(SUM(CASE t.rarity_tier
                WHEN 'event' THEN 200
                WHEN '3d' THEN 120
                WHEN 'shiny' THEN 60
                WHEN 'rare' THEN 25
                ELSE 10
            END), 0)::bigint AS score
        FROM card_instances i
        JOIN card_templates t ON t.template_id = i.template_id
        GROUP BY i.owner_id
        ORDER BY score DESC, cards DESC, i.owner_id ASC
        LIMIT 10
        "#,
    )
    .fetch_all(pool)
    .await
    .map_err(BotError::from)
}

pub async fn gold_leaderboard(pool: &PgPool) -> Result<Vec<GoldLeaderRow>, BotError> {
    sqlx::query_as::<_, GoldLeaderRow>(
        r#"
        SELECT user_id, gold, total_drops
        FROM users
        WHERE gold > 0 OR total_drops > 0
        ORDER BY gold DESC, total_drops DESC, user_id ASC
        LIMIT 10
        "#,
    )
    .fetch_all(pool)
    .await
    .map_err(BotError::from)
}

pub async fn albums(pool: &PgPool, owner_id: i64) -> Result<Vec<AlbumRow>, BotError> {
    sqlx::query_as::<_, AlbumRow>(
        r#"
        SELECT a.album_id, a.name, COUNT(c.card_uid) AS cards
        FROM albums a
        LEFT JOIN album_cards c ON c.album_id = a.album_id
        WHERE a.owner_id = $1
        GROUP BY a.album_id, a.name
        ORDER BY a.name
        "#,
    )
    .bind(owner_id)
    .fetch_all(pool)
    .await
    .map_err(BotError::from)
}

pub async fn create_album(pool: &PgPool, owner_id: i64, name: &str) -> Result<i64, BotError> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 40 {
        return Err(BotError::user_message("album names must be 1 to 40 characters"));
    }
    sqlx::query("INSERT INTO users (user_id) VALUES ($1) ON CONFLICT DO NOTHING")
        .bind(owner_id)
        .execute(pool)
        .await?;
    sqlx::query_scalar("INSERT INTO albums (owner_id, name) VALUES ($1, $2) RETURNING album_id")
        .bind(owner_id)
        .bind(name)
        .fetch_one(pool)
        .await
        .map_err(|err| {
            if let sqlx::Error::Database(db) = &err {
                if db.constraint() == Some("albums_owner_name_unique") {
                    return BotError::user_message("you already have an album with that name");
                }
            }
            BotError::from(err)
        })
}

pub async fn add_to_album(
    pool: &PgPool,
    owner_id: i64,
    album_id: i64,
    card_uid: &str,
) -> Result<(), BotError> {
    let owns_album: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM albums WHERE album_id = $1 AND owner_id = $2)",
    )
    .bind(album_id)
    .bind(owner_id)
    .fetch_one(pool)
    .await?;
    if !owns_album {
        return Err(BotError::user_message("that album is not yours"));
    }
    let owns_card: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM card_instances WHERE card_uid = $1 AND owner_id = $2)",
    )
    .bind(card_uid)
    .bind(owner_id)
    .fetch_one(pool)
    .await?;
    if !owns_card {
        return Err(BotError::user_message("that card is not yours"));
    }
    let position: i32 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(position), 0) + 1 FROM album_cards WHERE album_id = $1",
    )
    .bind(album_id)
    .fetch_one(pool)
    .await?;
    sqlx::query(
        r#"
        INSERT INTO album_cards (album_id, card_uid, position)
        VALUES ($1, $2, $3)
        ON CONFLICT DO NOTHING
        "#,
    )
    .bind(album_id)
    .bind(card_uid)
    .bind(position)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn album_detail(
    pool: &PgPool,
    owner_id: i64,
    album_id: i64,
) -> Result<(String, Vec<OwnedCard>), BotError> {
    let name: Option<String> =
        sqlx::query_scalar("SELECT name FROM albums WHERE album_id = $1 AND owner_id = $2")
            .bind(album_id)
            .bind(owner_id)
            .fetch_optional(pool)
            .await?;
    let Some(name) = name else {
        return Err(BotError::user_message("that album is not yours"));
    };
    let cards = sqlx::query_as::<_, OwnedCard>(
        r#"
        SELECT i.card_uid, i.owner_id, i.template_id, i.print_number, i.variant, i.cosmetics,
               i.hold_kind, i.hold_ref,
               t.character_name, t.series_id, t.series_name, t.base_image_url, t.rarity_tier
        FROM album_cards ac
        JOIN card_instances i ON i.card_uid = ac.card_uid
        JOIN card_templates t ON t.template_id = i.template_id
        WHERE ac.album_id = $1 AND i.owner_id = $2
        ORDER BY ac.position ASC, ac.card_uid
        LIMIT 25
        "#,
    )
    .bind(album_id)
    .bind(owner_id)
    .fetch_all(pool)
    .await?;
    Ok((name, cards))
}

pub async fn remove_from_album(
    pool: &PgPool,
    owner_id: i64,
    album_id: i64,
    card_uid: &str,
) -> Result<(), BotError> {
    let owns_album: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM albums WHERE album_id = $1 AND owner_id = $2)",
    )
    .bind(album_id)
    .bind(owner_id)
    .fetch_one(pool)
    .await?;
    if !owns_album {
        return Err(BotError::user_message("that album is not yours"));
    }
    let deleted = sqlx::query("DELETE FROM album_cards WHERE album_id = $1 AND card_uid = $2")
        .bind(album_id)
        .bind(card_uid)
        .execute(pool)
        .await?;
    if deleted.rows_affected() == 0 {
        return Err(BotError::user_message("that card is not in this album"));
    }
    Ok(())
}

pub async fn delete_album(pool: &PgPool, owner_id: i64, album_id: i64) -> Result<(), BotError> {
    let deleted = sqlx::query("DELETE FROM albums WHERE album_id = $1 AND owner_id = $2")
        .bind(album_id)
        .bind(owner_id)
        .execute(pool)
        .await?;
    if deleted.rows_affected() == 0 {
        return Err(BotError::user_message("that album is not yours"));
    }
    Ok(())
}

fn missing_similarity(err: &sqlx::Error) -> bool {
    match err {
        sqlx::Error::Database(db) => db.code().as_deref() == Some("42883"),
        _ => false,
    }
}

pub fn like_pattern(query: &str) -> String {
    let escaped = query
        .trim()
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    format!("%{escaped}%")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn card_sort_codes_round_trip() {
        assert_eq!(CardSort::from_code("n"), CardSort::Newest);
        assert_eq!(CardSort::from_code("r"), CardSort::Rarest);
        assert_eq!(CardSort::from_code("p"), CardSort::Print);
        assert_eq!(CardSort::from_code("unknown"), CardSort::Newest);
        assert_eq!(CardSort::Rarest.code(), "r");
        assert_eq!(CardSort::Print.label(), "Print #");
    }

    #[test]
    fn rarity_filter_normalizes_known_tiers() {
        assert_eq!(normalize_rarity_filter("rare"), Some("rare"));
        assert_eq!(normalize_rarity_filter("3D"), Some("3d"));
        assert_eq!(normalize_rarity_filter("all"), None);
        assert_eq!(normalize_rarity_filter(""), None);
    }
}
