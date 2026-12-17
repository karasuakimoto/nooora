use std::collections::{HashMap, HashSet};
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
    pub include_games: bool,
    pub include_anime: bool,
}

impl SyncOptions {
    pub fn parse_cli(args: &[String]) -> Result<Self, BotError> {
        let mut start_page: u32 = 1;
        let mut max_pages: Option<u32> = Some(20);
        let mut delay_ms: u64 = 750;
        let mut include_games = true;
        let mut include_anime = true;
        let mut idx = 0;
        while idx < args.len() {
            match args[idx].as_str() {
                "--all" => {
                    max_pages = None;
                }
                "--games-only" => {
                    include_games = true;
                    include_anime = false;
                }
                "--anime-only" => {
                    include_games = false;
                    include_anime = true;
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
                        "unknown sync flag `{other}` (use --pages N, --start-page N, --all, --games-only, --anime-only, or --delay-ms N)"
                    )));
                }
            }
            idx += 1;
        }
        Ok(Self {
            start_page,
            max_pages,
            delay_ms,
            include_games,
            include_anime,
        })
    }
}

#[derive(Debug, Default, Clone)]
pub struct SyncSummary {
    pub pages_fetched: u32,
    pub series_touched: usize,
    pub characters_upserted: usize,
    pub game_characters_upserted: usize,
    pub pruned_unpictured: u64,
    pub skipped: usize,
}

#[derive(Debug, Clone)]
struct CharacterDraft {
    anilist_char_id: Option<i32>,
    character_name: String,
    series_id: String,
    series_name: String,
    image_url: String,
    rarity_tier: &'static str,
    weight: i32,
}

struct SeriesRegistry {
    by_anilist: HashMap<i32, (String, String)>,
    by_lower_name: HashMap<String, (String, String)>,
    used_ids: HashSet<String>,
}

impl SeriesRegistry {
    async fn load(pool: &PgPool) -> Result<Self, BotError> {
        let rows: Vec<(String, String, Option<i32>)> =
            sqlx::query_as("SELECT series_id, series_name, anilist_media_id FROM series")
                .fetch_all(pool)
                .await?;
        let mut by_anilist = HashMap::new();
        let mut by_lower_name = HashMap::new();
        let mut used_ids = HashSet::new();
        for (id, name, anilist_id) in rows {
            used_ids.insert(id.clone());
            by_lower_name.insert(name.to_ascii_lowercase(), (id.clone(), name.clone()));
            if let Some(aid) = anilist_id {
                by_anilist.insert(aid, (id, name));
            }
        }
        Ok(Self {
            by_anilist,
            by_lower_name,
            used_ids,
        })
    }

    fn resolve_or_queue(
        &mut self,
        namespace: &str,
        key: &str,
        primary_title: &str,
        alt_titles: &[String],
        anilist_media_id: Option<i32>,
        pending_inserts: &mut Vec<(String, String, Option<i32>)>,
        pending_links: &mut Vec<(String, i32)>,
    ) -> (String, String) {
        if let Some(aid) = anilist_media_id {
            if let Some(found) = self.by_anilist.get(&aid) {
                return found.clone();
            }
        }
        for title in alt_titles {
            if let Some((sid, sname)) = self.by_lower_name.get(&title.to_ascii_lowercase()).cloned()
            {
                if let Some(aid) = anilist_media_id {
                    self.by_anilist.insert(aid, (sid.clone(), sname.clone()));
                    pending_links.push((sid.clone(), aid));
                }
                return (sid, sname);
            }
        }
        let sid = self.allocate_id(namespace, key);
        let name = primary_title.to_string();
        self.used_ids.insert(sid.clone());
        self.by_lower_name
            .insert(name.to_ascii_lowercase(), (sid.clone(), name.clone()));
        if let Some(aid) = anilist_media_id {
            self.by_anilist.insert(aid, (sid.clone(), name.clone()));
        }
        pending_inserts.push((sid.clone(), name.clone(), anilist_media_id));
        (sid, name)
    }

    fn allocate_id(&self, namespace: &str, key: &str) -> String {
        for salt in 0..64u32 {
            let candidate = series_id_for_key(namespace, key, salt);
            if !self.used_ids.contains(&candidate) {
                return candidate;
            }
        }
        series_id_for_key(namespace, key, 999)
    }
}

pub fn build_sync_http() -> Result<reqwest::Client, BotError> {
    reqwest::Client::builder()
        .user_agent("NoooraBot/0.1 (https://github.com/karasuakimoto/nooora)")
        .timeout(Duration::from_secs(25))
        .build()
        .map_err(|err| BotError::user_message(format!("sync http client: {err}")))
}

pub async fn run_catalog_sync(
    pool: &PgPool,
    options: SyncOptions,
) -> Result<SyncSummary, BotError> {
    let http = build_sync_http()?;
    let mut summary = SyncSummary::default();
    let mut registry = SeriesRegistry::load(pool).await?;

    if options.include_games {
        sync_games_and_pop_culture(pool, &http, &mut registry, &mut summary).await;
        summary.pruned_unpictured += prune_unpictured_cards(pool).await?;
    }

    if options.include_anime {
        sync_anilist(pool, &http, &mut registry, &options, &mut summary).await?;
    }

    summary.pruned_unpictured += prune_unpictured_cards(pool).await?;
    tracing::info!(
        pages = summary.pages_fetched,
        series = summary.series_touched,
        game_characters = summary.game_characters_upserted,
        total_characters = summary.characters_upserted,
        pruned_unpictured = summary.pruned_unpictured,
        skipped = summary.skipped,
        "catalog sync finished"
    );
    Ok(summary)
}

async fn flush_batch(
    pool: &PgPool,
    pending_series: &[(String, String, Option<i32>)],
    pending_links: &[(String, i32)],
    drafts: &[CharacterDraft],
) -> Result<usize, BotError> {
    if pending_series.is_empty() && pending_links.is_empty() && drafts.is_empty() {
        return Ok(0);
    }

    let mut tx = crate::db::begin(pool).await?;

    if !pending_series.is_empty() {
        let mut s_ids = Vec::with_capacity(pending_series.len());
        let mut s_names = Vec::with_capacity(pending_series.len());
        let mut s_aids = Vec::with_capacity(pending_series.len());
        for (id, name, aid) in pending_series {
            s_ids.push(id.clone());
            s_names.push(name.clone());
            s_aids.push(*aid);
        }
        sqlx::query(
            r#"
            INSERT INTO series (series_id, series_name, anilist_media_id)
            SELECT id, name, aid
            FROM UNNEST($1::text[], $2::text[], $3::int4[]) AS v(id, name, aid)
            ON CONFLICT (series_id) DO NOTHING
            "#,
        )
        .bind(&s_ids)
        .bind(&s_names)
        .bind(&s_aids)
        .execute(&mut *tx)
        .await?;
    }

    if !pending_links.is_empty() {
        let mut l_ids = Vec::with_capacity(pending_links.len());
        let mut l_aids = Vec::with_capacity(pending_links.len());
        for (id, aid) in pending_links {
            l_ids.push(id.clone());
            l_aids.push(*aid);
        }
        sqlx::query(
            r#"
            UPDATE series AS s
            SET anilist_media_id = v.aid
            FROM UNNEST($1::text[], $2::int4[]) AS v(id, aid)
            WHERE s.series_id = v.id
              AND s.anilist_media_id IS NULL
              AND NOT EXISTS (SELECT 1 FROM series x WHERE x.anilist_media_id = v.aid)
            "#,
        )
        .bind(&l_ids)
        .bind(&l_aids)
        .execute(&mut *tx)
        .await?;
    }

    let mut seen_pair: HashSet<(String, String)> = HashSet::new();
    let mut seen_anilist: HashSet<i32> = HashSet::new();
    let mut anilist_batch = Vec::new();
    let mut generic_batch = Vec::new();

    for d in drafts {
        let pair_key = (d.series_id.clone(), d.character_name.to_ascii_lowercase());
        if !seen_pair.insert(pair_key) {
            continue;
        }
        if let Some(aid) = d.anilist_char_id {
            if !seen_anilist.insert(aid) {
                continue;
            }
            anilist_batch.push(d);
        } else {
            generic_batch.push(d);
        }
    }

    let upserted = anilist_batch.len() + generic_batch.len();

    if !anilist_batch.is_empty() {
        flush_anilist_chars(&mut tx, &anilist_batch).await?;
    }
    if !generic_batch.is_empty() {
        flush_generic_chars(&mut tx, &generic_batch).await?;
    }

    tx.commit().await?;
    Ok(upserted)
}

async fn flush_anilist_chars(
    tx: &mut Transaction<'_, Postgres>,
    batch: &[&CharacterDraft],
) -> Result<(), BotError> {
    let mut aids = Vec::with_capacity(batch.len());
    let mut names = Vec::with_capacity(batch.len());
    let mut sids = Vec::with_capacity(batch.len());
    let mut snames = Vec::with_capacity(batch.len());
    let mut imgs = Vec::with_capacity(batch.len());
    let mut rarities = Vec::with_capacity(batch.len());
    let mut weights = Vec::with_capacity(batch.len());

    for d in batch {
        aids.push(d.anilist_char_id.unwrap_or(0));
        names.push(d.character_name.clone());
        sids.push(d.series_id.clone());
        snames.push(d.series_name.clone());
        imgs.push(d.image_url.clone());
        rarities.push(d.rarity_tier.to_string());
        weights.push(d.weight);
    }

    sqlx::query(
        r#"
        UPDATE card_templates AS t
        SET base_image_url = v.img,
            rarity_tier = v.rarity,
            weight = v.weight
        FROM UNNEST($1::int4[], $2::text[], $3::text[], $4::int4[]) AS v(aid, img, rarity, weight)
        WHERE t.anilist_character_id = v.aid
        "#,
    )
    .bind(&aids)
    .bind(&imgs)
    .bind(&rarities)
    .bind(&weights)
    .execute(&mut **tx)
    .await?;

    sqlx::query(
        r#"
        INSERT INTO card_templates
            (character_name, series_id, series_name, base_image_url, rarity_tier, weight, anilist_character_id)
        SELECT v.name, v.sid, v.sname, v.img, v.rarity, v.weight, v.aid
        FROM UNNEST(
            $1::text[], $2::text[], $3::text[], $4::text[], $5::text[], $6::int4[], $7::int4[]
        ) AS v(name, sid, sname, img, rarity, weight, aid)
        WHERE NOT EXISTS (
            SELECT 1 FROM card_templates c WHERE c.anilist_character_id = v.aid
        )
        ON CONFLICT (series_id, lower(character_name)) DO UPDATE
        SET base_image_url = EXCLUDED.base_image_url,
            rarity_tier = EXCLUDED.rarity_tier,
            weight = EXCLUDED.weight,
            anilist_character_id = COALESCE(card_templates.anilist_character_id, EXCLUDED.anilist_character_id)
        "#,
    )
    .bind(&names)
    .bind(&sids)
    .bind(&snames)
    .bind(&imgs)
    .bind(&rarities)
    .bind(&weights)
    .bind(&aids)
    .execute(&mut **tx)
    .await?;

    Ok(())
}

async fn flush_generic_chars(
    tx: &mut Transaction<'_, Postgres>,
    batch: &[&CharacterDraft],
) -> Result<(), BotError> {
    let mut names = Vec::with_capacity(batch.len());
    let mut sids = Vec::with_capacity(batch.len());
    let mut snames = Vec::with_capacity(batch.len());
    let mut imgs = Vec::with_capacity(batch.len());
    let mut rarities = Vec::with_capacity(batch.len());
    let mut weights = Vec::with_capacity(batch.len());

    for d in batch {
        names.push(d.character_name.clone());
        sids.push(d.series_id.clone());
        snames.push(d.series_name.clone());
        imgs.push(d.image_url.clone());
        rarities.push(d.rarity_tier.to_string());
        weights.push(d.weight);
    }

    sqlx::query(
        r#"
        INSERT INTO card_templates
            (character_name, series_id, series_name, base_image_url, rarity_tier, weight)
        SELECT v.name, v.sid, v.sname, v.img, v.rarity, v.weight
        FROM UNNEST(
            $1::text[], $2::text[], $3::text[], $4::text[], $5::text[], $6::int4[]
        ) AS v(name, sid, sname, img, rarity, weight)
        ON CONFLICT (series_id, lower(character_name)) DO UPDATE
        SET base_image_url = EXCLUDED.base_image_url,
            rarity_tier = EXCLUDED.rarity_tier,
            weight = EXCLUDED.weight
        "#,
    )
    .bind(&names)
    .bind(&sids)
    .bind(&snames)
    .bind(&imgs)
    .bind(&rarities)
    .bind(&weights)
    .execute(&mut **tx)
    .await?;

    Ok(())
}

pub async fn prune_unpictured_cards(pool: &PgPool) -> Result<u64, BotError> {
    let pictured: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM card_templates WHERE base_image_url IS NOT NULL AND base_image_url <> ''",
    )
    .fetch_one(pool)
    .await?;
    if pictured < 100 {
        return Ok(0);
    }
    let deleted = sqlx::query(
        r#"
        DELETE FROM card_templates t
        WHERE (t.base_image_url IS NULL OR t.base_image_url = '')
          AND NOT EXISTS (SELECT 1 FROM card_instances i WHERE i.template_id = t.template_id)
          AND NOT EXISTS (SELECT 1 FROM drop_slots d WHERE d.template_id = t.template_id)
        "#,
    )
    .execute(pool)
    .await?
    .rows_affected();

    let _ = sqlx::query(
        r#"
        DELETE FROM series s
        WHERE NOT EXISTS (SELECT 1 FROM card_templates t WHERE t.series_id = s.series_id)
          AND NOT EXISTS (SELECT 1 FROM guild_settings g WHERE g.linked_series_id = s.series_id)
          AND NOT EXISTS (SELECT 1 FROM events e WHERE e.series_id = s.series_id)
        "#,
    )
    .execute(pool)
    .await;

    Ok(deleted)
}

// ============================================================================
// Video Game & Pop-Culture Sources (all with verified real artwork!)
// ============================================================================

async fn sync_games_and_pop_culture(
    pool: &PgPool,
    http: &reqwest::Client,
    registry: &mut SeriesRegistry,
    summary: &mut SyncSummary,
) {
    let sources: [(&str, Result<Vec<(String, String, String, &'static str, i32)>, BotError>); 8] = [
        ("League of Legends", fetch_lol(http).await),
        ("Valorant", fetch_valorant(http).await),
        ("Overwatch", fetch_overwatch(http).await),
        ("Dota 2", fetch_dota2(http).await),
        ("Honkai: Star Rail", fetch_honkai_star_rail(http).await),
        ("Pokemon", fetch_pokemon(http).await),
        ("Superheroes & Comics", fetch_superheroes(http).await),
        ("Video Game Icons", fetch_wikipedia_game_icons(http).await),
    ];

    for (label, outcome) in sources {
        match outcome {
            Ok(entries) => {
                let mut pending_series = Vec::new();
                let mut pending_links = Vec::new();
                let mut drafts = Vec::with_capacity(entries.len());

                for (series_name, char_name, image_url, rarity, weight) in entries {
                    let (series_id, resolved_name) = registry.resolve_or_queue(
                        "game",
                        &series_name.to_ascii_lowercase(),
                        &series_name,
                        std::slice::from_ref(&series_name),
                        None,
                        &mut pending_series,
                        &mut pending_links,
                    );
                    drafts.push(CharacterDraft {
                        anilist_char_id: None,
                        character_name: char_name,
                        series_id,
                        series_name: resolved_name,
                        image_url,
                        rarity_tier: rarity,
                        weight,
                    });
                }

                match flush_batch(pool, &pending_series, &pending_links, &drafts).await {
                    Ok(count) => {
                        summary.series_touched += pending_series.len();
                        summary.game_characters_upserted += count;
                        summary.characters_upserted += count;
                        tracing::info!(source = label, count, "synced pictured game/pop-culture characters");
                    }
                    Err(err) => {
                        tracing::warn!(source = label, error = %err, "failed saving source batch");
                    }
                }
            }
            Err(err) => {
                tracing::warn!(source = label, error = %err, "failed fetching source");
            }
        }
    }
}

#[derive(Deserialize)]
struct LolChampionList {
    data: HashMap<String, LolChampion>,
}

#[derive(Deserialize)]
struct LolChampion {
    id: String,
    name: String,
    tags: Option<Vec<String>>,
}

async fn fetch_lol(
    http: &reqwest::Client,
) -> Result<Vec<(String, String, String, &'static str, i32)>, BotError> {
    let versions: Vec<String> = http
        .get("https://ddragon.leagueoflegends.com/api/versions.json")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let Some(version) = versions.first() else {
        return Ok(Vec::new());
    };
    let list: LolChampionList = http
        .get(format!(
            "https://ddragon.leagueoflegends.com/cdn/{version}/data/en_US/champion.json"
        ))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;

    let mut out = Vec::with_capacity(list.data.len());
    for champ in list.data.into_values() {
        let name = champ.name.trim().to_string();
        if name.is_empty() {
            continue;
        }
        let img = format!(
            "https://ddragon.leagueoflegends.com/cdn/img/champion/loading/{}_0.jpg",
            champ.id
        );
        let (rarity, weight) = match name.as_str() {
            "Ahri" | "Jinx" | "Yasuo" | "Lux" | "Zed" | "Vi" | "Lee Sin" | "Thresh" | "Ekko" => {
                ("3d", 12)
            }
            "Akali" | "Ezreal" | "Kai'Sa" | "Aatrox" | "Jhin" | "Viego" | "Sylas" | "Yone"
            | "Caitlyn" | "Mordekaiser" | "Riven" | "Katarina" => ("shiny", 40),
            _ if champ.tags.as_deref().unwrap_or(&[]).iter().any(|t| t == "Assassin") => {
                ("rare", 180)
            }
            _ => ("standard", 1000),
        };
        out.push(("League of Legends".to_string(), name, img, rarity, weight));
    }
    Ok(out)
}

#[derive(Deserialize)]
struct ValorantResponse {
    data: Vec<ValorantAgent>,
}

#[derive(Deserialize)]
struct ValorantAgent {
    #[serde(rename = "displayName")]
    display_name: String,
    #[serde(rename = "fullPortrait")]
    full_portrait: Option<String>,
}

async fn fetch_valorant(
    http: &reqwest::Client,
) -> Result<Vec<(String, String, String, &'static str, i32)>, BotError> {
    let resp: ValorantResponse = http
        .get("https://valorant-api.com/v1/agents?isPlayableCharacter=true")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;

    let mut out = Vec::new();
    for agent in resp.data {
        let Some(img) = sanitize_image_url(agent.full_portrait) else {
            continue;
        };
        let name = agent.display_name.trim().to_string();
        if name.is_empty() {
            continue;
        }
        let (rarity, weight) = match name.as_str() {
            "Jett" | "Reyna" | "Sage" | "Omen" | "Viper" => ("shiny", 40),
            "Phoenix" | "Sova" | "Cypher" | "Chamber" | "Clove" | "Raze" | "Killjoy" => {
                ("rare", 180)
            }
            _ => ("standard", 1000),
        };
        out.push(("Valorant".to_string(), name, img, rarity, weight));
    }
    Ok(out)
}

#[derive(Deserialize)]
struct OverwatchHero {
    name: String,
    portrait: Option<String>,
}

async fn fetch_overwatch(
    http: &reqwest::Client,
) -> Result<Vec<(String, String, String, &'static str, i32)>, BotError> {
    let heroes: Vec<OverwatchHero> = http
        .get("https://overfast-api.tekrop.fr/heroes")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;

    let mut out = Vec::new();
    for hero in heroes {
        let Some(img) = sanitize_image_url(hero.portrait) else {
            continue;
        };
        let name = hero.name.trim().to_string();
        if name.is_empty() {
            continue;
        }
        let (rarity, weight) = match name.as_str() {
            "Tracer" | "D.Va" | "Genji" | "Mercy" | "Kiriko" => ("shiny", 40),
            "Reaper" | "Widowmaker" | "Hanzo" | "Reinhardt" | "Ana" | "Cassidy" | "Soldier: 76" => {
                ("rare", 180)
            }
            _ => ("standard", 1000),
        };
        out.push(("Overwatch".to_string(), name, img, rarity, weight));
    }
    Ok(out)
}

#[derive(Deserialize)]
struct DotaHero {
    localized_name: String,
    img: Option<String>,
}

async fn fetch_dota2(
    http: &reqwest::Client,
) -> Result<Vec<(String, String, String, &'static str, i32)>, BotError> {
    let heroes: Vec<DotaHero> = http
        .get("https://api.opendota.com/api/heroStats")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;

    let mut out = Vec::new();
    for hero in heroes {
        let Some(path) = hero.img.map(|s| s.trim_end_matches('?').to_string()) else {
            continue;
        };
        if path.is_empty() {
            continue;
        }
        let img = if path.starts_with("http") {
            path
        } else {
            format!("https://cdn.cloudflare.steamstatic.com{path}")
        };
        let name = hero.localized_name.trim().to_string();
        if name.is_empty() {
            continue;
        }
        let (rarity, weight) = match name.as_str() {
            "Invoker" | "Pudge" | "Juggernaut" | "Anti-Mage" | "Phantom Assassin" | "Shadow Fiend" => {
                ("shiny", 40)
            }
            "Crystal Maiden" | "Axe" | "Rubick" | "Storm Spirit" | "Drow Ranger" => ("rare", 180),
            _ => ("standard", 1000),
        };
        out.push(("Dota 2".to_string(), name, img, rarity, weight));
    }
    Ok(out)
}

#[derive(Deserialize)]
struct HsrCharacter {
    name: String,
    rarity: Option<u8>,
    portrait: Option<String>,
}

async fn fetch_honkai_star_rail(
    http: &reqwest::Client,
) -> Result<Vec<(String, String, String, &'static str, i32)>, BotError> {
    let map: HashMap<String, HsrCharacter> = http
        .get("https://raw.githubusercontent.com/Mar-7th/StarRailRes/master/index_new/en/characters.json")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;

    let mut out = Vec::new();
    for ch in map.into_values() {
        let Some(portrait) = ch.portrait.filter(|p| !p.trim().is_empty()) else {
            continue;
        };
        let raw_name = ch.name.trim();
        if raw_name.is_empty() || raw_name.contains("{NICKNAME}") {
            continue;
        }
        let img = format!(
            "https://raw.githubusercontent.com/Mar-7th/StarRailRes/master/{portrait}"
        );
        let (rarity, weight) = match ch.rarity.unwrap_or(4) {
            5 => ("shiny", 40),
            _ => ("rare", 180),
        };
        out.push((
            "Honkai: Star Rail".to_string(),
            raw_name.to_string(),
            img,
            rarity,
            weight,
        ));
    }
    Ok(out)
}

#[derive(Deserialize)]
struct PokeList {
    results: Vec<PokeEntry>,
}

#[derive(Deserialize)]
struct PokeEntry {
    name: String,
    url: String,
}

async fn fetch_pokemon(
    http: &reqwest::Client,
) -> Result<Vec<(String, String, String, &'static str, i32)>, BotError> {
    let list: PokeList = http
        .get("https://pokeapi.co/api/v2/pokemon?limit=1025")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;

    let mut out = Vec::with_capacity(list.results.len());
    for entry in list.results {
        let Some(id) = entry
            .url
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .and_then(|s| s.parse::<u32>().ok())
        else {
            continue;
        };
        let name = title_case_slug(&entry.name);
        let img = format!(
            "https://raw.githubusercontent.com/PokeAPI/sprites/master/sprites/pokemon/other/official-artwork/{id}.png"
        );
        let (rarity, weight) = match id {
            25 | 150 | 384 | 493 => ("event", 4),
            6 | 94 | 133 | 149 | 151 | 249 | 250 | 448 | 658 | 778 => ("3d", 12),
            1 | 4 | 7 | 9 | 3 | 130 | 131 | 143 | 144 | 145 | 146 | 196 | 197 | 248 | 282 | 376
            | 445 | 483 | 484 | 487 => ("shiny", 40),
            _ if id <= 151 => ("rare", 180),
            _ => ("standard", 1000),
        };
        out.push(("Pokemon".to_string(), name, img, rarity, weight));
    }
    Ok(out)
}

#[derive(Deserialize)]
struct SuperHeroItem {
    name: String,
    biography: Option<SuperHeroBio>,
    images: Option<SuperHeroImages>,
    powerstats: Option<SuperHeroStats>,
}

#[derive(Deserialize)]
struct SuperHeroBio {
    publisher: Option<String>,
}

#[derive(Deserialize)]
struct SuperHeroImages {
    lg: Option<String>,
}

#[derive(Deserialize)]
struct SuperHeroStats {
    power: Option<i32>,
    combat: Option<i32>,
}

async fn fetch_superheroes(
    http: &reqwest::Client,
) -> Result<Vec<(String, String, String, &'static str, i32)>, BotError> {
    let heroes: Vec<SuperHeroItem> = http
        .get("https://cdn.jsdelivr.net/gh/akabab/superhero-api@0.3.0/api/all.json")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;

    let mut out = Vec::with_capacity(heroes.len());
    for hero in heroes {
        let Some(img) = sanitize_image_url(hero.images.and_then(|i| i.lg)) else {
            continue;
        };
        let name = hero.name.trim().to_string();
        if name.is_empty() {
            continue;
        }
        let series = hero
            .biography
            .and_then(|b| b.publisher)
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty() && p != "null" && p != "-")
            .unwrap_or_else(|| "Comics & Heroes".to_string());
        let score = hero
            .powerstats
            .map(|s| s.power.unwrap_or(0) + s.combat.unwrap_or(0))
            .unwrap_or(0);
        let (rarity, weight) = match name.as_str() {
            "Spider-Man" | "Batman" | "Superman" | "Iron Man" | "Darth Vader" | "Deadpool"
            | "Wolverine" | "Thanos" | "Joker" => ("3d", 12),
            "Captain America" | "Thor" | "Hulk" | "Wonder Woman" | "Flash" | "Venom"
            | "Harley Quinn" | "Doctor Strange" | "Scarlet Witch" | "Luke Skywalker" | "Yoda" => {
                ("shiny", 40)
            }
            _ if score >= 165 => ("rare", 180),
            _ => ("standard", 1000),
        };
        out.push((series, name, img, rarity, weight));
    }
    Ok(out)
}

#[derive(Deserialize)]
struct WikiResponse {
    query: Option<WikiQuery>,
}

#[derive(Deserialize)]
struct WikiQuery {
    normalized: Option<Vec<WikiMap>>,
    redirects: Option<Vec<WikiMap>>,
    pages: Option<HashMap<String, WikiPage>>,
}

#[derive(Deserialize)]
struct WikiMap {
    from: String,
    to: String,
}

#[derive(Deserialize)]
struct WikiPage {
    title: Option<String>,
    thumbnail: Option<WikiThumb>,
}

#[derive(Deserialize)]
struct WikiThumb {
    source: Option<String>,
}

const GAME_ICONS: &[(&str, &str, &str, &str, i32)] = &[
    // (Wikipedia page title, Display name, Series name, rarity, weight)
    ("Mario", "Mario", "Super Mario", "event", 4),
    ("Luigi", "Luigi", "Super Mario", "shiny", 40),
    ("Princess Peach", "Princess Peach", "Super Mario", "rare", 180),
    ("Bowser", "Bowser", "Super Mario", "shiny", 40),
    ("Yoshi", "Yoshi", "Super Mario", "rare", 180),
    ("Wario", "Wario", "Super Mario", "rare", 180),
    ("Waluigi", "Waluigi", "Super Mario", "rare", 180),
    ("Donkey Kong", "Donkey Kong", "Donkey Kong", "shiny", 40),
    ("Link (The Legend of Zelda)", "Link", "The Legend of Zelda", "event", 4),
    ("Princess Zelda", "Princess Zelda", "The Legend of Zelda", "3d", 12),
    ("Ganon", "Ganondorf", "The Legend of Zelda", "shiny", 40),
    ("Samus Aran", "Samus Aran", "Metroid", "3d", 12),
    ("Kirby (character)", "Kirby", "Kirby", "3d", 12),
    ("Meta Knight", "Meta Knight", "Kirby", "shiny", 40),
    ("Sonic the Hedgehog (character)", "Sonic the Hedgehog", "Sonic the Hedgehog", "event", 4),
    ("Shadow the Hedgehog", "Shadow the Hedgehog", "Sonic the Hedgehog", "3d", 12),
    ("Tails (Sonic the Hedgehog)", "Tails", "Sonic the Hedgehog", "rare", 180),
    ("Knuckles the Echidna", "Knuckles the Echidna", "Sonic the Hedgehog", "rare", 180),
    ("Doctor Eggman", "Dr. Eggman", "Sonic the Hedgehog", "rare", 180),
    ("Kratos (God of War)", "Kratos", "God of War", "event", 4),
    ("Atreus (God of War)", "Atreus", "God of War", "rare", 180),
    ("Master Chief (Halo)", "Master Chief", "Halo", "event", 4),
    ("Cortana (Halo)", "Cortana", "Halo", "shiny", 40),
    ("Cloud Strife", "Cloud Strife", "Final Fantasy VII", "event", 4),
    ("Sephiroth", "Sephiroth", "Final Fantasy VII", "event", 4),
    ("Tifa Lockhart", "Tifa Lockhart", "Final Fantasy VII", "3d", 12),
    ("Aerith Gainsborough", "Aerith Gainsborough", "Final Fantasy VII", "3d", 12),
    ("Solid Snake", "Solid Snake", "Metal Gear Solid", "3d", 12),
    ("Big Boss (Metal Gear)", "Big Boss", "Metal Gear Solid", "shiny", 40),
    ("Raiden (Metal Gear)", "Raiden", "Metal Gear Solid", "shiny", 40),
    ("Lara Croft", "Lara Croft", "Tomb Raider", "3d", 12),
    ("Geralt of Rivia", "Geralt of Rivia", "The Witcher", "3d", 12),
    ("Ciri (The Witcher)", "Ciri", "The Witcher", "shiny", 40),
    ("Yennefer of Vengerberg", "Yennefer", "The Witcher", "rare", 180),
    ("Arthur Morgan", "Arthur Morgan", "Red Dead Redemption", "event", 4),
    ("John Marston", "John Marston", "Red Dead Redemption", "shiny", 40),
    ("Leon S. Kennedy", "Leon S. Kennedy", "Resident Evil", "3d", 12),
    ("Jill Valentine", "Jill Valentine", "Resident Evil", "shiny", 40),
    ("Claire Redfield", "Claire Redfield", "Resident Evil", "rare", 180),
    ("Ada Wong", "Ada Wong", "Resident Evil", "shiny", 40),
    ("Albert Wesker", "Albert Wesker", "Resident Evil", "shiny", 40),
    ("Doomguy", "Doom Slayer", "DOOM", "3d", 12),
    ("Dante (Devil May Cry)", "Dante", "Devil May Cry", "3d", 12),
    ("Vergil (Devil May Cry)", "Vergil", "Devil May Cry", "3d", 12),
    ("2B (Nier: Automata)", "2B", "NieR: Automata", "3d", 12),
    ("Joker (Persona)", "Joker", "Persona 5", "3d", 12),
    ("Ryu (Street Fighter)", "Ryu", "Street Fighter", "3d", 12),
    ("Chun-Li", "Chun-Li", "Street Fighter", "shiny", 40),
    ("Ken Masters", "Ken Masters", "Street Fighter", "rare", 180),
    ("Akuma (Street Fighter)", "Akuma", "Street Fighter", "shiny", 40),
    ("Scorpion (Mortal Kombat)", "Scorpion", "Mortal Kombat", "3d", 12),
    ("Sub-Zero (Mortal Kombat)", "Sub-Zero", "Mortal Kombat", "3d", 12),
    ("Sora (Kingdom Hearts)", "Sora", "Kingdom Hearts", "3d", 12),
    ("Bayonetta (character)", "Bayonetta", "Bayonetta", "shiny", 40),
    ("Mega Man (character)", "Mega Man", "Mega Man", "shiny", 40),
    ("Pac-Man (character)", "Pac-Man", "Pac-Man", "shiny", 40),
    ("Crash Bandicoot (character)", "Crash Bandicoot", "Crash Bandicoot", "rare", 180),
    ("Spyro (character)", "Spyro", "Spyro the Dragon", "rare", 180),
    ("Ellie (The Last of Us)", "Ellie", "The Last of Us", "3d", 12),
    ("Joel (The Last of Us)", "Joel Miller", "The Last of Us", "shiny", 40),
    ("Nathan Drake (character)", "Nathan Drake", "Uncharted", "shiny", 40),
    ("Ezio Auditore da Firenze", "Ezio Auditore", "Assassin's Creed", "3d", 12),
    ("Gordon Freeman", "Gordon Freeman", "Half-Life", "3d", 12),
    ("GLaDOS", "GLaDOS", "Portal", "shiny", 40),
    ("Sans (Undertale)", "Sans", "Undertale", "3d", 12),
    ("Steve (Minecraft)", "Steve", "Minecraft", "3d", 12),
    ("Creeper (Minecraft)", "Creeper", "Minecraft", "rare", 180),
    ("Aloy", "Aloy", "Horizon", "shiny", 40),
    ("Malenia, Blade of Miquella", "Malenia", "Elden Ring", "3d", 12),
    ("Commander Shepard", "Commander Shepard", "Mass Effect", "shiny", 40),
    ("Pyramid Head", "Pyramid Head", "Silent Hill", "shiny", 40),
    ("Trevor Philips", "Trevor Philips", "Grand Theft Auto V", "shiny", 40),
    ("Carl Johnson", "CJ", "Grand Theft Auto: San Andreas", "3d", 12),
    ("Kazuya Mishima", "Kazuya Mishima", "Tekken", "shiny", 40),
    ("Alucard (Castlevania)", "Alucard", "Castlevania", "shiny", 40),
];

async fn fetch_wikipedia_game_icons(
    http: &reqwest::Client,
) -> Result<Vec<(String, String, String, &'static str, i32)>, BotError> {
    let mut out = Vec::new();
    for chunk in GAME_ICONS.chunks(25) {
        let titles = chunk
            .iter()
            .map(|(title, _, _, _, _)| *title)
            .collect::<Vec<_>>()
            .join("|");
        let resp: WikiResponse = http
            .get("https://en.wikipedia.org/w/api.php")
            .query(&[
                ("action", "query"),
                ("prop", "pageimages"),
                ("pilicense", "any"),
                ("pithumbsize", "500"),
                ("format", "json"),
                ("redirects", "1"),
                ("titles", titles.as_str()),
            ])
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;

        let Some(query) = resp.query else {
            continue;
        };
        let norm_map: HashMap<String, String> = query
            .normalized
            .unwrap_or_default()
            .into_iter()
            .map(|m| (m.from, m.to))
            .collect();
        let redir_map: HashMap<String, String> = query
            .redirects
            .unwrap_or_default()
            .into_iter()
            .map(|m| (m.from, m.to))
            .collect();
        let mut thumbs: HashMap<String, String> = HashMap::new();
        for page in query.pages.unwrap_or_default().into_values() {
            if let (Some(title), Some(src)) = (page.title, page.thumbnail.and_then(|t| t.source)) {
                if let Some(clean) = sanitize_image_url(Some(src)) {
                    thumbs.insert(title, clean);
                }
            }
        }

        for &(wiki_title, display_name, series_name, rarity, weight) in chunk {
            let step1 = norm_map
                .get(wiki_title)
                .map(String::as_str)
                .unwrap_or(wiki_title);
            let final_title = redir_map.get(step1).map(String::as_str).unwrap_or(step1);
            if let Some(img) = thumbs.get(final_title) {
                out.push((
                    series_name.to_string(),
                    display_name.to_string(),
                    img.clone(),
                    rarity,
                    weight,
                ));
            }
        }
    }
    Ok(out)
}

// ============================================================================
// AniList Anime Source (Top 5,000 SFW Anime x 25 characters = ~50,000+ cards)
// ============================================================================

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

async fn sync_anilist(
    pool: &PgPool,
    http: &reqwest::Client,
    registry: &mut SeriesRegistry,
    options: &SyncOptions,
    summary: &mut SyncSummary,
) -> Result<(), BotError> {
    let mut page = options.start_page.max(1);
    let end_page = options
        .max_pages
        .map(|count| page.saturating_add(count).saturating_sub(1));

    tracing::info!(
        start_page = page,
        max_pages = ?options.max_pages,
        "starting fast batched AniList anime catalog sync"
    );

    loop {
        if let Some(limit) = end_page {
            if page > limit {
                break;
            }
        }

        let (fetched, rate_remaining) = fetch_anilist_page(http, page).await?;
        let has_next = fetched.page_info.has_next_page.unwrap_or(false);
        let last_page = fetched.page_info.last_page;

        let mut pending_series = Vec::new();
        let mut pending_links = Vec::new();
        let mut drafts = Vec::new();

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

            let mut media_drafts = Vec::new();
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
                // Only import characters that have a real non-default picture!
                let Some(image_url) = sanitize_image_url(character.image.and_then(|i| i.large))
                else {
                    summary.skipped += 1;
                    continue;
                };
                let (rarity, weight) =
                    classify_character(character.favourites.unwrap_or(0), edge.role.as_deref());
                media_drafts.push((character.id, char_name, image_url, rarity, weight));
            }

            if media_drafts.is_empty() {
                continue;
            }

            let (series_id, series_name) = registry.resolve_or_queue(
                "anilist",
                &media.id.to_string(),
                &primary_title,
                &alt_titles,
                Some(media.id),
                &mut pending_series,
                &mut pending_links,
            );

            for (char_id, char_name, image_url, rarity, weight) in media_drafts {
                drafts.push(CharacterDraft {
                    anilist_char_id: Some(char_id),
                    character_name: char_name,
                    series_id: series_id.clone(),
                    series_name: series_name.clone(),
                    image_url,
                    rarity_tier: rarity,
                    weight,
                });
            }
        }

        let page_upserted = flush_batch(pool, &pending_series, &pending_links, &drafts).await?;
        summary.pages_fetched += 1;
        summary.series_touched += pending_series.len();
        summary.characters_upserted += page_upserted;

        if summary.pages_fetched == 1
            || summary.pages_fetched % 5 == 0
            || !has_next
            || end_page == Some(page)
        {
            tracing::info!(
                page,
                last_page = ?last_page,
                page_upserted,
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

    Ok(())
}

async fn fetch_anilist_page(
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
    if url.is_empty()
        || !url.starts_with("http")
        || url.ends_with("/default.jpg")
        || url.ends_with("/default.png")
        || url.contains("/no-portrait")
    {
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

pub fn series_id_for_key(namespace: &str, key: &str, salt: u32) -> String {
    let mut hash: u32 = 2166136261;
    let full = format!("{namespace}:{key}:{salt}");
    for byte in full.as_bytes() {
        hash ^= *byte as u32;
        hash = hash.wrapping_mul(16777619);
    }
    format!("{:06x}", hash & 0x00ff_ffff)
}

fn title_case_slug(slug: &str) -> String {
    slug.split('-')
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => {
                    let mut out = first.to_uppercase().to_string();
                    out.push_str(chars.as_str());
                    out
                }
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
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
        let id = series_id_for_key("anilist", "20", 0);
        assert_eq!(id.len(), 6);
        assert!(id.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')));
        assert_eq!(id, series_id_for_key("anilist", "20", 0));
        assert_ne!(id, series_id_for_key("anilist", "20", 1));
    }

    #[test]
    fn filters_placeholder_images_and_formats_slugs() {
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
        assert_eq!(title_case_slug("mr-mime"), "Mr Mime");
        assert_eq!(title_case_slug("pikachu"), "Pikachu");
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
        assert!(opts.include_games && opts.include_anime);

        let games = SyncOptions::parse_cli(&["--games-only".into()]).unwrap();
        assert!(games.include_games && !games.include_anime);

        let all = SyncOptions::parse_cli(&["--all".into()]).unwrap();
        assert_eq!(all.max_pages, None);
    }
}
