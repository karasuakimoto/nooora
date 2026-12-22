use std::collections::HashMap;
use std::time::Duration;

use serde::Deserialize;
use sqlx::PgPool;

use crate::error::BotError;
use crate::sync::db::{
    flush_batch, CatalogSource, CharacterDraft, PendingBatch, SeriesExtIds, SeriesRegistry,
};
use crate::sync::http::{clean_character_name, sanitize_image_url};
use crate::sync::SyncSummary;

type GameEntry = (
    String,
    String,
    String,
    &'static str,
    i32,
    CatalogSource,
    Option<String>,
);

pub async fn sync_games_and_pop_culture(
    pool: &PgPool,
    http: &reqwest::Client,
    registry: &mut SeriesRegistry,
    summary: &mut SyncSummary,
) {
    let sources: Vec<(&str, Result<Vec<GameEntry>, BotError>)> = vec![
        ("Genshin Impact", wrap_game(fetch_genshin(http).await)),
        ("Honkai: Star Rail", wrap_game(fetch_honkai_star_rail(http).await)),
        ("Zenless Zone Zero", wrap_game(fetch_zzz(http).await)),
        ("Wuthering Waves", wrap_game(fetch_wuthering_waves(http).await)),
        ("Blue Archive", wrap_game(fetch_blue_archive(http).await)),
        ("Fate/Grand Order", wrap_game(fetch_fgo(http).await)),
        ("Granblue Fantasy", fetch_granblue_fantasy(http).await),
        ("Umamusume: Pretty Derby", wrap_game(fetch_umamusume(http).await)),
        ("Arknights", wrap_game(fetch_arknights(http).await)),
        ("Azur Lane", wrap_game(fetch_azur_lane(http).await)),
        ("League of Legends", wrap_game(fetch_lol(http).await)),
        ("Valorant", wrap_game(fetch_valorant(http).await)),
        ("Overwatch", wrap_game(fetch_overwatch(http).await)),
        ("Dota 2", wrap_game(fetch_dota2(http).await)),
        ("Pokemon", wrap_game(fetch_pokemon(http).await)),
        ("Superheroes & Comics", wrap_game(fetch_superheroes(http).await)),
        ("Video Game Icons", wrap_game(fetch_wikipedia_game_icons(http).await)),
    ];

    for (label, outcome) in sources {
        match outcome {
            Ok(entries) => {
                let mut pending = PendingBatch::new();
                let mut drafts = Vec::with_capacity(entries.len());

                for (series_name, char_name, image_url, rarity, weight, source, source_key) in
                    entries
                {
                    let ext_ids = SeriesExtIds::default();
                    let (series_id, resolved_name) = registry.resolve_or_queue(
                        "game",
                        &series_name.to_ascii_lowercase(),
                        &series_name,
                        std::slice::from_ref(&series_name),
                        &ext_ids,
                        &mut pending,
                    );
                    drafts.push(CharacterDraft {
                        source,
                        source_key,
                        anilist_char_id: None,
                        character_name: char_name,
                        series_id,
                        series_name: resolved_name,
                        image_url,
                        rarity_tier: rarity,
                        weight,
                    });
                }

                match flush_batch(pool, &pending, &drafts).await {
                    Ok(count) => {
                        summary.series_touched += pending.series_inserts.len();
                        summary.game_characters_upserted += count;
                        if label == "Granblue Fantasy" {
                            summary.gbf_characters_upserted += count;
                        }
                        summary.characters_upserted += count;
                        tracing::info!(
                            source = label,
                            count,
                            "synced pictured game/pop-culture characters"
                        );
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

fn wrap_game(
    res: Result<Vec<(String, String, String, &'static str, i32)>, BotError>,
) -> Result<Vec<GameEntry>, BotError> {
    res.map(|items| {
        items
            .into_iter()
            .map(|(s, c, img, r, w)| (s, c, img, r, w, CatalogSource::Game, None))
            .collect()
    })
}

// ============================================================================
// Granblue Fantasy (gbf.wiki Cargo API + Cygames Portrait CDN)
// ============================================================================

#[derive(Debug, Deserialize)]
struct GbfCargoResponse {
    #[serde(default)]
    cargoquery: Vec<GbfCargoRow>,
}

#[derive(Debug, Deserialize)]
struct GbfCargoRow {
    title: Option<GbfCharacter>,
}

#[derive(Debug, Deserialize)]
struct GbfCharacter {
    id: Option<String>,
    name: Option<String>,
    rarity: Option<String>,
}

async fn fetch_granblue_fantasy(http: &reqwest::Client) -> Result<Vec<GameEntry>, BotError> {
    const LIMIT: usize = 500;
    const MAX_PAGES: usize = 12;
    let mut rows = Vec::new();

    for page in 0..MAX_PAGES {
        let offset = page * LIMIT;
        let resp: GbfCargoResponse = http
            .get("https://gbf.wiki/api.php")
            .query(&[
                ("action", "cargoquery"),
                ("tables", "characters"),
                ("fields", "id,name,rarity"),
                ("limit", "500"),
                ("offset", &offset.to_string()),
                ("format", "json"),
            ])
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;

        let count = resp.cargoquery.len();
        rows.extend(resp.cargoquery);
        if count < LIMIT {
            break;
        }
        tokio::time::sleep(Duration::from_millis(400)).await;
    }

    Ok(build_gbf_entries(rows))
}

fn build_gbf_entries(rows: Vec<GbfCargoRow>) -> Vec<GameEntry> {
    // Same-name characters often have R, SR, and SSR versions; aggregate by
    // lowercase display name keeping the rarest (lowest weight) variant.
    let mut best_by_name: HashMap<String, GameEntry> = HashMap::new();

    for row in rows {
        let Some(ch) = row.title else {
            continue;
        };
        let Some(id) = ch
            .id
            .as_deref()
            .map(str::trim)
            .filter(|s| (8..=12).contains(&s.len()) && s.chars().all(|c| c.is_ascii_digit()))
            .map(str::to_string)
        else {
            continue;
        };
        let Some(name) = ch.name.as_deref().and_then(clean_character_name) else {
            continue;
        };
        let img = format!(
            "https://prd-game-a-granbluefantasy.akamaized.net/assets_en/img/sp/assets/npc/m/{id}_01.jpg"
        );
        let (rarity, weight) = classify_gbf_character(&name, ch.rarity.as_deref());
        let key = name.to_lowercase();
        let entry = (
            "Granblue Fantasy".to_string(),
            name,
            img,
            rarity,
            weight,
            CatalogSource::Gbf,
            Some(id),
        );
        match best_by_name.get(&key) {
            Some(existing) if existing.4 <= weight => {}
            _ => {
                best_by_name.insert(key, entry);
            }
        }
    }

    best_by_name.into_values().collect()
}

fn classify_gbf_character(name: &str, rarity: Option<&str>) -> (&'static str, i32) {
    let is_flagship = matches!(
        name,
        "Sandalphon"
            | "Narmaya"
            | "Belial"
            | "Lucilius"
            | "Cagliostro"
            | "Vira"
            | "Gran"
            | "Djeeta"
            | "Vikala"
            | "Seofon"
            | "Seox"
            | "Zeta"
            | "Percival"
            | "Lancelot"
            | "Siegfried"
            | "Fediel"
            | "Galleon"
            | "Payila"
            | "Beelzebub"
            | "Lyria"
    );
    match rarity.map(|r| r.trim().to_ascii_uppercase()).as_deref() {
        Some("SSR") if is_flagship => ("3d", 12),
        Some("SSR") => ("shiny", 40),
        Some("SR") => ("rare", 180),
        _ => ("standard", 1000),
    }
}

// ============================================================================
// Existing 16 Video Game & Pop-Culture Sources
// ============================================================================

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
            _ if champ
                .tags
                .as_deref()
                .unwrap_or(&[])
                .iter()
                .any(|t| t == "Assassin") =>
            {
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
            "Invoker" | "Pudge" | "Juggernaut" | "Anti-Mage" | "Phantom Assassin"
            | "Shadow Fiend" => ("shiny", 40),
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
        let img = format!("https://raw.githubusercontent.com/Mar-7th/StarRailRes/master/{portrait}");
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
struct GenshinResponse {
    data: Option<GenshinData>,
}

#[derive(Deserialize)]
struct GenshinData {
    items: HashMap<String, GenshinAvatar>,
}

#[derive(Deserialize)]
struct GenshinAvatar {
    name: String,
    rank: Option<u8>,
    icon: Option<String>,
}

async fn fetch_genshin(
    http: &reqwest::Client,
) -> Result<Vec<(String, String, String, &'static str, i32)>, BotError> {
    let resp: GenshinResponse = http
        .get("https://gi.yatta.moe/api/v2/en/avatar")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let Some(data) = resp.data else {
        return Ok(Vec::new());
    };
    let mut out = Vec::with_capacity(data.items.len());
    for av in data.items.into_values() {
        let name = av.name.trim().to_string();
        let Some(icon) = av.icon.filter(|s| !s.trim().is_empty()) else {
            continue;
        };
        if name.is_empty() {
            continue;
        }
        let img = if let Some(suffix) = icon.strip_prefix("UI_AvatarIcon_") {
            format!("https://gi.yatta.moe/assets/UI/UI_Gacha_AvatarImg_{suffix}.png")
        } else {
            format!("https://gi.yatta.moe/assets/UI/{icon}.png")
        };
        let (rarity, weight) = match name.as_str() {
            "Raiden Shogun" | "Furina" | "Hu Tao" | "Zhongli" | "Nahida" | "Arlecchino"
            | "Neuvillette" | "Mavuika" | "Kazuha" | "Kaedehara Kazuha" => ("3d", 12),
            _ => match av.rank.unwrap_or(4) {
                5 => ("shiny", 40),
                _ => ("rare", 180),
            },
        };
        out.push(("Genshin Impact".to_string(), name, img, rarity, weight));
    }
    Ok(out)
}

#[derive(Deserialize)]
struct ZzzAvatar {
    #[serde(rename = "Name")]
    name_key: String,
    #[serde(rename = "Rarity")]
    rarity: Option<u8>,
    #[serde(rename = "Image")]
    image: Option<String>,
}

async fn fetch_zzz(
    http: &reqwest::Client,
) -> Result<Vec<(String, String, String, &'static str, i32)>, BotError> {
    let avatars: HashMap<String, ZzzAvatar> = http
        .get("https://cdn.jsdelivr.net/gh/EnkaNetwork/API-docs@master/store/zzz/avatars.json")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let locs: HashMap<String, HashMap<String, String>> = http
        .get("https://cdn.jsdelivr.net/gh/EnkaNetwork/API-docs@master/store/zzz/locs.json")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let en = locs.get("en");

    let mut out = Vec::with_capacity(avatars.len());
    for av in avatars.into_values() {
        let Some(img_path) = av.image.filter(|s| !s.trim().is_empty()) else {
            continue;
        };
        let display_name = en
            .and_then(|map| map.get(&av.name_key))
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                av.name_key
                    .rsplit('_')
                    .next()
                    .unwrap_or(&av.name_key)
                    .to_string()
            });
        let img = if img_path.starts_with("http") {
            img_path
        } else {
            format!("https://enka.network{img_path}")
        };
        let (rarity, weight) = match av.rarity.unwrap_or(3) {
            4.. => ("shiny", 40),
            _ => ("rare", 180),
        };
        out.push(("Zenless Zone Zero".to_string(), display_name, img, rarity, weight));
    }
    Ok(out)
}

#[derive(Deserialize)]
struct WuWaResponse {
    #[serde(rename = "roleList")]
    role_list: Vec<WuWaRole>,
}

#[derive(Deserialize)]
struct WuWaRole {
    #[serde(rename = "Name")]
    name: String,
    #[serde(rename = "QualityId")]
    quality_id: Option<u8>,
    #[serde(rename = "RoleHeadIcon")]
    icon: Option<String>,
}

async fn fetch_wuthering_waves(
    http: &reqwest::Client,
) -> Result<Vec<(String, String, String, &'static str, i32)>, BotError> {
    let resp: WuWaResponse = http
        .get("https://api-v2.encore.moe/api/en/character")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let mut out = Vec::with_capacity(resp.role_list.len());
    for role in resp.role_list {
        let name = role.name.trim().to_string();
        if name.is_empty() || name.contains("{PlayerName}") {
            continue;
        }
        let Some(img) = sanitize_image_url(role.icon) else {
            continue;
        };
        let (rarity, weight) = match role.quality_id.unwrap_or(4) {
            5.. => ("shiny", 40),
            _ => ("rare", 180),
        };
        out.push(("Wuthering Waves".to_string(), name, img, rarity, weight));
    }
    Ok(out)
}

#[derive(Deserialize)]
struct BlueArchiveStudent {
    #[serde(rename = "Id")]
    id: i64,
    #[serde(rename = "Name")]
    name: String,
    #[serde(rename = "StarGrade")]
    star_grade: Option<u8>,
}

async fn fetch_blue_archive(
    http: &reqwest::Client,
) -> Result<Vec<(String, String, String, &'static str, i32)>, BotError> {
    let map: HashMap<String, BlueArchiveStudent> = http
        .get("https://schaledb.com/data/en/students.min.json")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let mut out = Vec::with_capacity(map.len());
    for st in map.into_values() {
        let name = st.name.trim().to_string();
        if name.is_empty() {
            continue;
        }
        let img = format!("https://schaledb.com/images/student/portrait/{}.webp", st.id);
        let (rarity, weight) = match st.star_grade.unwrap_or(2) {
            3.. => ("shiny", 40),
            2 => ("rare", 180),
            _ => ("standard", 1000),
        };
        out.push(("Blue Archive".to_string(), name, img, rarity, weight));
    }
    Ok(out)
}

#[derive(Deserialize)]
struct FgoServant {
    id: i64,
    name: String,
    rarity: Option<u8>,
    #[serde(rename = "type")]
    kind: Option<String>,
}

async fn fetch_fgo(
    http: &reqwest::Client,
) -> Result<Vec<(String, String, String, &'static str, i32)>, BotError> {
    let servants: Vec<FgoServant> = http
        .get("https://api.atlasacademy.io/export/NA/basic_servant.json")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let mut out = Vec::with_capacity(servants.len());
    for sv in servants {
        if matches!(
            sv.kind.as_deref(),
            Some("enemy" | "enemyCollection" | "enemyCollectionDetail")
        ) {
            continue;
        }
        let name = sv.name.trim().to_string();
        if name.is_empty() {
            continue;
        }
        let img = format!(
            "https://static.atlasacademy.io/NA/CharaGraph/{0}/{0}a@1.png",
            sv.id
        );
        let (rarity, weight) = match sv.rarity.unwrap_or(3) {
            5.. => ("shiny", 40),
            4 => ("rare", 180),
            _ => ("standard", 1000),
        };
        out.push(("Fate/Grand Order".to_string(), name, img, rarity, weight));
    }
    Ok(out)
}

#[derive(Deserialize)]
struct UmaCharacter {
    name_en: Option<String>,
    thumb_img: Option<String>,
}

async fn fetch_umamusume(
    http: &reqwest::Client,
) -> Result<Vec<(String, String, String, &'static str, i32)>, BotError> {
    let list: Vec<UmaCharacter> = http
        .get("https://umapyoi.net/api/v1/character/list")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let mut out = Vec::with_capacity(list.len());
    for uma in list {
        let Some(name) = uma
            .name_en
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let Some(img) = sanitize_image_url(uma.thumb_img) else {
            continue;
        };
        let (rarity, weight) = match name.as_str() {
            "Special Week" | "Silence Suzuka" | "Tokai Teio" | "Gold Ship" | "Oguri Cap"
            | "Symboli Rudolf" | "Kitasan Black" | "Rice Shower" => ("shiny", 40),
            _ => ("rare", 180),
        };
        out.push(("Umamusume: Pretty Derby".to_string(), name, img, rarity, weight));
    }
    Ok(out)
}

#[derive(Deserialize)]
struct ArknightsOperator {
    name: Option<String>,
    rarity: Option<String>,
    profession: Option<String>,
    #[serde(rename = "isNotObtainable")]
    is_not_obtainable: Option<bool>,
}

async fn fetch_arknights(
    http: &reqwest::Client,
) -> Result<Vec<(String, String, String, &'static str, i32)>, BotError> {
    let map: HashMap<String, ArknightsOperator> = http
        .get("https://cdn.jsdelivr.net/gh/Kengxxiao/ArknightsGameData_YoStar@main/en_US/gamedata/excel/character_table.json")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let mut out = Vec::new();
    for (id, op) in map {
        if !id.starts_with("char_") || op.is_not_obtainable.unwrap_or(false) {
            continue;
        }
        if matches!(op.profession.as_deref(), Some("TOKEN" | "TRAP")) {
            continue;
        }
        let Some(name) = op
            .name
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let img = format!(
            "https://cdn.jsdelivr.net/gh/yuanyan3060/ArknightsGameResource@main/portrait/{id}_1.png"
        );
        let (rarity, weight) = match op.rarity.as_deref() {
            Some("TIER_6") => ("shiny", 40),
            Some("TIER_5") => ("rare", 180),
            _ => ("standard", 1000),
        };
        out.push(("Arknights".to_string(), name, img, rarity, weight));
    }
    Ok(out)
}

#[derive(Deserialize)]
struct AzurShip {
    names: Option<AzurNames>,
    rarity: Option<String>,
    skins: Option<Vec<AzurSkin>>,
}

#[derive(Deserialize)]
struct AzurNames {
    en: Option<String>,
}

#[derive(Deserialize)]
struct AzurSkin {
    image: Option<String>,
}

async fn fetch_azur_lane(
    http: &reqwest::Client,
) -> Result<Vec<(String, String, String, &'static str, i32)>, BotError> {
    let ships: Vec<AzurShip> = http
        .get("https://cdn.jsdelivr.net/gh/AzurAPI/azurapi-js-setup@master/ships.json")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let mut out = Vec::with_capacity(ships.len());
    for ship in ships {
        let Some(name) = ship
            .names
            .and_then(|n| n.en)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let raw_img = ship
            .skins
            .and_then(|mut s| s.drain(..).find_map(|sk| sanitize_image_url(sk.image)));
        let Some(raw_img) = raw_img else {
            continue;
        };
        let img = raw_img.replace(
            "https://raw.githubusercontent.com/AzurAPI/azurapi-js-setup/master/",
            "https://cdn.jsdelivr.net/gh/AzurAPI/azurapi-js-setup@master/",
        );
        let (rarity, weight) = match ship.rarity.as_deref() {
            Some("Ultra Rare" | "Decisive") => ("3d", 12),
            Some("Super Rare" | "Priority") => ("shiny", 40),
            Some("Elite") => ("rare", 180),
            _ => ("standard", 1000),
        };
        out.push(("Azur Lane".to_string(), name, img, rarity, weight));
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
    ("Jin Kazama", "Jin Kazama", "Tekken", "shiny", 40),
    ("Heihachi Mishima", "Heihachi Mishima", "Tekken", "rare", 180),
    ("Alucard (Castlevania)", "Alucard", "Castlevania", "shiny", 40),
    ("Morgana (Persona)", "Morgana", "Persona 5", "rare", 180),
    ("Ann Takamaki", "Ann Takamaki", "Persona 5", "rare", 180),
    ("Makoto Niijima", "Makoto Niijima", "Persona 5", "shiny", 40),
    ("Futaba Sakura", "Futaba Sakura", "Persona 5", "shiny", 40),
    ("Goro Akechi", "Goro Akechi", "Persona 5", "shiny", 40),
    ("Yu Narukami", "Yu Narukami", "Persona 4", "3d", 12),
    ("Aigis (Persona)", "Aigis", "Persona 3", "shiny", 40),
    ("Marth (Fire Emblem)", "Marth", "Fire Emblem", "3d", 12),
    ("Lucina (Fire Emblem)", "Lucina", "Fire Emblem", "shiny", 40),
    ("Ike (Fire Emblem)", "Ike", "Fire Emblem", "shiny", 40),
    ("Byleth", "Byleth", "Fire Emblem: Three Houses", "shiny", 40),
    ("Edelgard von Hresvelg", "Edelgard", "Fire Emblem: Three Houses", "3d", 12),
    ("Dimitri Alexandre Blaiddyd", "Dimitri", "Fire Emblem: Three Houses", "shiny", 40),
    ("Chrom (Fire Emblem)", "Chrom", "Fire Emblem", "rare", 180),
    ("Shulk", "Shulk", "Xenoblade Chronicles", "3d", 12),
    ("Pyra and Mythra", "Pyra & Mythra", "Xenoblade Chronicles 2", "3d", 12),
    ("Noctis Lucis Caelum", "Noctis", "Final Fantasy XV", "3d", 12),
    ("Lightning (Final Fantasy)", "Lightning", "Final Fantasy XIII", "shiny", 40),
    ("Tidus", "Tidus", "Final Fantasy X", "shiny", 40),
    ("Yuna (Final Fantasy)", "Yuna", "Final Fantasy X", "shiny", 40),
    ("Squall Leonhart", "Squall Leonhart", "Final Fantasy VIII", "shiny", 40),
    ("Vivi Ornitier", "Vivi Ornitier", "Final Fantasy IX", "shiny", 40),
    ("Zack Fair", "Zack Fair", "Final Fantasy VII", "shiny", 40),
    ("Vincent Valentine", "Vincent Valentine", "Final Fantasy VII", "shiny", 40),
    ("Clive Rosfield", "Clive Rosfield", "Final Fantasy XVI", "shiny", 40),
    ("Ranni the Witch", "Ranni the Witch", "Elden Ring", "3d", 12),
    ("Solaire of Astora", "Solaire of Astora", "Dark Souls", "shiny", 40),
    ("Hornet (Hollow Knight)", "Hornet", "Hollow Knight", "shiny", 40),
    ("Papyrus (Undertale)", "Papyrus", "Undertale", "rare", 180),
    ("Undyne", "Undyne", "Undertale", "rare", 180),
    ("Toriel", "Toriel", "Undertale", "rare", 180),
    ("Cammy", "Cammy", "Street Fighter", "shiny", 40),
    ("Juri (Street Fighter)", "Juri Han", "Street Fighter", "shiny", 40),
    ("Guile (Street Fighter)", "Guile", "Street Fighter", "rare", 180),
    ("Sol Badguy", "Sol Badguy", "Guilty Gear", "shiny", 40),
    ("Bridget (Guilty Gear)", "Bridget", "Guilty Gear", "shiny", 40),
    ("Riku (Kingdom Hearts)", "Riku", "Kingdom Hearts", "shiny", 40),
    ("Roxas (Kingdom Hearts)", "Roxas", "Kingdom Hearts", "shiny", 40),
    ("Nero (Devil May Cry)", "Nero", "Devil May Cry", "shiny", 40),
    ("Chris Redfield", "Chris Redfield", "Resident Evil", "shiny", 40),
    ("Lady Dimitrescu", "Lady Dimitrescu", "Resident Evil", "3d", 12),
    ("9S (Nier: Automata)", "9S", "NieR: Automata", "shiny", 40),
    ("A2 (Nier: Automata)", "A2", "NieR: Automata", "shiny", 40),
    ("Astarion", "Astarion", "Baldur's Gate 3", "3d", 12),
    ("Shadowheart", "Shadowheart", "Baldur's Gate 3", "3d", 12),
    ("Karlach", "Karlach", "Baldur's Gate 3", "shiny", 40),
    ("Johnny Silverhand", "Johnny Silverhand", "Cyberpunk 2077", "3d", 12),
    ("Freddy Fazbear", "Freddy Fazbear", "Five Nights at Freddy's", "shiny", 40),
    ("William Afton", "Springtrap", "Five Nights at Freddy's", "shiny", 40),
    ("Revolver Ocelot", "Revolver Ocelot", "Metal Gear Solid", "shiny", 40),
    ("Midna", "Midna", "The Legend of Zelda", "shiny", 40),
    ("Rosalina (Mario)", "Rosalina", "Super Mario", "shiny", 40),
    ("Princess Daisy", "Princess Daisy", "Super Mario", "rare", 180),
    ("Toad (Nintendo)", "Toad", "Super Mario", "standard", 1000),
    ("Amy Rose", "Amy Rose", "Sonic the Hedgehog", "rare", 180),
    ("Rouge the Bat", "Rouge the Bat", "Sonic the Hedgehog", "rare", 180),
    ("Metal Sonic", "Metal Sonic", "Sonic the Hedgehog", "shiny", 40),
    ("Ridley (Metroid)", "Ridley", "Metroid", "shiny", 40),
    ("King Dedede", "King Dedede", "Kirby", "rare", 180),
    ("James Sunderland", "James Sunderland", "Silent Hill", "shiny", 40),
    ("Heather Mason", "Heather Mason", "Silent Hill", "rare", 180),
    ("Shovel Knight (character)", "Shovel Knight", "Shovel Knight", "rare", 180),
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

pub(crate) fn title_case_slug(slug: &str) -> String {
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
    fn formats_pokemon_slugs() {
        assert_eq!(title_case_slug("mr-mime"), "Mr Mime");
        assert_eq!(title_case_slug("pikachu"), "Pikachu");
    }

    #[test]
    fn parses_gbf_cargo_and_keeps_highest_rarity_duplicate() {
        let sample = r#"{
            "cargoquery": [
                { "title": { "id": "3020001000", "name": "Vira", "rarity": "SR" } },
                { "title": { "id": "3040035000", "name": "Vira", "rarity": "SSR" } },
                { "title": { "id": "3040099000", "name": "Jeanne d&#039;Arc &amp; Dark", "rarity": "SSR" } },
                { "title": { "id": "bad", "name": "Invalid", "rarity": "R" } }
            ]
        }"#;
        let parsed: GbfCargoResponse = serde_json::from_str(sample).unwrap();
        let entries = build_gbf_entries(parsed.cargoquery);
        assert_eq!(entries.len(), 2);

        let vira = entries.iter().find(|e| e.1 == "Vira").unwrap();
        assert_eq!(vira.0, "Granblue Fantasy");
        assert_eq!(vira.3, "3d");
        assert_eq!(vira.4, 12);
        assert_eq!(
            vira.2,
            "https://prd-game-a-granbluefantasy.akamaized.net/assets_en/img/sp/assets/npc/m/3040035000_01.jpg"
        );
        assert_eq!(vira.6.as_deref(), Some("3040035000"));

        let jeanne = entries
            .iter()
            .find(|e| e.1 == "Jeanne d'Arc & Dark")
            .unwrap();
        assert_eq!(jeanne.3, "shiny");
        assert_eq!(jeanne.4, 40);
    }
}
