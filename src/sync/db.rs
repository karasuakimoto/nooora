use std::collections::{HashMap, HashSet};

use sqlx::{PgPool, Postgres, Transaction};

use crate::error::BotError;
use crate::sync::http::normalize_series_key;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatalogSource {
    Anilist,
    AnilistManga,
    Game,
    Gbf,
    Shikimori,
    Vndb,
}

impl CatalogSource {
    pub fn db_name(self) -> &'static str {
        match self {
            Self::Anilist => "anilist",
            Self::AnilistManga => "anilist_manga",
            Self::Game => "game",
            Self::Gbf => "gbf",
            Self::Shikimori => "shikimori",
            Self::Vndb => "vndb",
        }
    }

    pub fn priority(self) -> i32 {
        source_priority(self.db_name())
    }
}

pub fn source_priority(source: &str) -> i32 {
    match source {
        "anilist" => 100,
        "anilist_manga" => 90,
        "game" | "gbf" => 80,
        "shikimori" => 50,
        "vndb" => 40,
        _ => 10,
    }
}

#[derive(Debug, Default, Clone)]
pub struct SeriesExtIds {
    pub anilist_anime_media_id: Option<i32>,
    pub external_links: Vec<(&'static str, String)>,
}

#[derive(Debug, Clone)]
pub struct CharacterDraft {
    pub source: CatalogSource,
    pub source_key: Option<String>,
    pub anilist_char_id: Option<i32>,
    pub character_name: String,
    pub series_id: String,
    pub series_name: String,
    pub image_url: String,
    pub rarity_tier: &'static str,
    pub weight: i32,
}

pub struct PendingBatch {
    pub series_inserts: Vec<(String, String, Option<i32>)>,
    pub anilist_links: Vec<(String, i32)>,
    pub external_links: Vec<(String, String, String)>, // (source, external_id, series_id)
}

impl PendingBatch {
    pub fn new() -> Self {
        Self {
            series_inserts: Vec::new(),
            anilist_links: Vec::new(),
            external_links: Vec::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.series_inserts.is_empty()
            && self.anilist_links.is_empty()
            && self.external_links.is_empty()
    }
}

pub struct SeriesRegistry {
    by_anilist: HashMap<i32, (String, String)>,
    by_external: HashMap<(String, String), (String, String)>,
    by_norm_title: HashMap<String, (String, String)>,
    used_ids: HashSet<String>,
}

impl SeriesRegistry {
    #[cfg(test)]
    pub(crate) fn new_empty() -> Self {
        Self {
            by_anilist: HashMap::new(),
            by_external: HashMap::new(),
            by_norm_title: HashMap::new(),
            used_ids: HashSet::new(),
        }
    }

    pub async fn load(pool: &PgPool) -> Result<Self, BotError> {
        let rows: Vec<(String, String, Option<i32>)> =
            sqlx::query_as("SELECT series_id, series_name, anilist_media_id FROM series")
                .fetch_all(pool)
                .await?;
        let ext_rows: Vec<(String, String, String, String)> = sqlx::query_as(
            r#"
            SELECT e.source, e.external_id, e.series_id, s.series_name
            FROM series_external_ids e
            JOIN series s ON s.series_id = e.series_id
            "#,
        )
        .fetch_all(pool)
        .await?;

        let mut by_anilist = HashMap::with_capacity(rows.len());
        let mut by_external = HashMap::with_capacity(ext_rows.len());
        let mut by_norm_title = HashMap::with_capacity(rows.len());
        let mut used_ids = HashSet::with_capacity(rows.len());

        for (id, name, anilist_id) in rows {
            used_ids.insert(id.clone());
            let norm = normalize_series_key(&name);
            if !norm.is_empty() {
                by_norm_title
                    .entry(norm)
                    .or_insert_with(|| (id.clone(), name.clone()));
            }
            if let Some(aid) = anilist_id {
                by_anilist.insert(aid, (id, name));
            }
        }
        for (source, ext_id, sid, sname) in ext_rows {
            by_external.insert((source, ext_id), (sid, sname));
        }

        Ok(Self {
            by_anilist,
            by_external,
            by_norm_title,
            used_ids,
        })
    }

    pub fn resolve_or_queue(
        &mut self,
        namespace: &str,
        key: &str,
        primary_title: &str,
        alt_titles: &[String],
        ext_ids: &SeriesExtIds,
        pending: &mut PendingBatch,
    ) -> (String, String) {
        // 1. Check cross-source external IDs first.
        for (src, ext) in &ext_ids.external_links {
            if let Some(found) = self
                .by_external
                .get(&((*src).to_string(), ext.clone()))
                .cloned()
            {
                self.attach_missing_links(&found.0, &found.1, alt_titles, ext_ids, pending);
                return found;
            }
        }

        // 2. Check legacy anime-only anilist_media_id.
        if let Some(aid) = ext_ids.anilist_anime_media_id {
            if let Some(found) = self.by_anilist.get(&aid).cloned() {
                self.attach_missing_links(&found.0, &found.1, alt_titles, ext_ids, pending);
                return found;
            }
        }

        // 3. Check normalized title variants (English, Romaji, synonyms, alttitle).
        for title in alt_titles {
            let norm = normalize_series_key(title);
            if norm.is_empty() {
                continue;
            }
            if let Some(found) = self.by_norm_title.get(&norm).cloned() {
                self.attach_missing_links(&found.0, &found.1, alt_titles, ext_ids, pending);
                return found;
            }
        }

        // 4. Allocate a brand new series_id.
        let sid = self.allocate_id(namespace, key);
        let name = primary_title.to_string();
        self.used_ids.insert(sid.clone());
        let primary_norm = normalize_series_key(&name);
        if !primary_norm.is_empty() {
            self.by_norm_title
                .entry(primary_norm)
                .or_insert_with(|| (sid.clone(), name.clone()));
        }
        for title in alt_titles {
            let norm = normalize_series_key(title);
            if !norm.is_empty() {
                self.by_norm_title
                    .entry(norm)
                    .or_insert_with(|| (sid.clone(), name.clone()));
            }
        }
        if let Some(aid) = ext_ids.anilist_anime_media_id {
            self.by_anilist.insert(aid, (sid.clone(), name.clone()));
        }
        pending
            .series_inserts
            .push((sid.clone(), name.clone(), ext_ids.anilist_anime_media_id));
        for (src, ext) in &ext_ids.external_links {
            let k = ((*src).to_string(), ext.clone());
            if !self.by_external.contains_key(&k) {
                self.by_external.insert(k, (sid.clone(), name.clone()));
                pending
                    .external_links
                    .push(((*src).to_string(), ext.clone(), sid.clone()));
            }
        }
        (sid, name)
    }

    fn attach_missing_links(
        &mut self,
        sid: &str,
        sname: &str,
        alt_titles: &[String],
        ext_ids: &SeriesExtIds,
        pending: &mut PendingBatch,
    ) {
        if let Some(aid) = ext_ids.anilist_anime_media_id {
            if !self.by_anilist.contains_key(&aid) {
                self.by_anilist
                    .insert(aid, (sid.to_string(), sname.to_string()));
                pending.anilist_links.push((sid.to_string(), aid));
            }
        }
        for (src, ext) in &ext_ids.external_links {
            let k = ((*src).to_string(), ext.clone());
            if !self.by_external.contains_key(&k) {
                self.by_external
                    .insert(k, (sid.to_string(), sname.to_string()));
                pending
                    .external_links
                    .push(((*src).to_string(), ext.clone(), sid.to_string()));
            }
        }
        for title in alt_titles {
            let norm = normalize_series_key(title);
            if !norm.is_empty() {
                self.by_norm_title
                    .entry(norm)
                    .or_insert_with(|| (sid.to_string(), sname.to_string()));
            }
        }
    }

    fn allocate_id(&self, namespace: &str, key: &str) -> String {
        for salt in 0..512u32 {
            let candidate = series_id_for_key(namespace, key, salt);
            if !self.used_ids.contains(&candidate) {
                return candidate;
            }
        }
        // Deterministic base-36 fallback matching ^[0-9a-z]{6}$ (2.17 billion space).
        for salt in 512..8192u32 {
            let candidate = base36_series_id_for_key(namespace, key, salt);
            if !self.used_ids.contains(&candidate) {
                return candidate;
            }
        }
        base36_series_id_for_key(namespace, key, 99_999)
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

fn base36_series_id_for_key(namespace: &str, key: &str, salt: u32) -> String {
    const ALPHABET: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut hash: u64 = 14695981039346656037;
    let full = format!("{namespace}:{key}:{salt}");
    for byte in full.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(1099511628211);
    }
    let mut chars = [b'0'; 6];
    let mut rem = hash;
    for slot in chars.iter_mut().rev() {
        *slot = ALPHABET[(rem % 36) as usize];
        rem /= 36;
    }
    String::from_utf8(chars.to_vec()).unwrap_or_else(|_| "000000".to_string())
}

/// Deduplicates a slice of drafts in-memory using Unicode `.to_lowercase()`
/// (matching PostgreSQL's `lower(character_name)`), keeping the highest-precedence
/// and lowest-weight (rarest) entry when two drafts collide.
pub(crate) fn dedup_drafts(drafts: &[CharacterDraft]) -> Vec<CharacterDraft> {
    let mut by_pair: HashMap<(String, String), CharacterDraft> = HashMap::with_capacity(drafts.len());
    let mut order: Vec<(String, String)> = Vec::with_capacity(drafts.len());

    for draft in drafts {
        let pair = (draft.series_id.clone(), draft.character_name.to_lowercase());
        match by_pair.get_mut(&pair) {
            Some(existing) => {
                let incoming_prio = draft.source.priority();
                let existing_prio = existing.source.priority();
                let should_replace = incoming_prio > existing_prio
                    || (incoming_prio == existing_prio && draft.weight < existing.weight);
                if should_replace {
                    let preserved_anilist = existing.anilist_char_id;
                    *existing = draft.clone();
                    if existing.anilist_char_id.is_none() {
                        existing.anilist_char_id = preserved_anilist;
                    }
                } else if existing.anilist_char_id.is_none() && draft.anilist_char_id.is_some() {
                    existing.anilist_char_id = draft.anilist_char_id;
                }
            }
            None => {
                order.push(pair.clone());
                by_pair.insert(pair, draft.clone());
            }
        }
    }

    let draft_beats = |incoming: &CharacterDraft, existing: &CharacterDraft| -> bool {
        let incoming_prio = incoming.source.priority();
        let existing_prio = existing.source.priority();
        incoming_prio > existing_prio
            || (incoming_prio == existing_prio && incoming.weight < existing.weight)
    };

    // Pass 2: deduplicate by anilist_char_id, keeping the highest-priority / rarest entry.
    let mut after_anilist: Vec<CharacterDraft> = Vec::with_capacity(order.len());
    let mut anilist_idx: HashMap<i32, usize> = HashMap::new();
    for pair in order {
        let Some(draft) = by_pair.remove(&pair) else {
            continue;
        };
        if let Some(aid) = draft.anilist_char_id {
            if let Some(&idx) = anilist_idx.get(&aid) {
                if draft_beats(&draft, &after_anilist[idx]) {
                    after_anilist[idx] = draft;
                }
                continue;
            }
            anilist_idx.insert(aid, after_anilist.len());
        }
        after_anilist.push(draft);
    }

    // Pass 3: deduplicate by (source, source_key), keeping the highest-priority / rarest entry
    // and preserving any anilist_char_id from the loser when the winner lacks one.
    let mut out: Vec<CharacterDraft> = Vec::with_capacity(after_anilist.len());
    let mut skey_idx: HashMap<(&'static str, String), usize> = HashMap::new();
    for draft in after_anilist {
        if let Some(ref skey) = draft.source_key {
            let key = (draft.source.db_name(), skey.clone());
            if let Some(&idx) = skey_idx.get(&key) {
                if draft_beats(&draft, &out[idx]) {
                    let preserved_anilist = out[idx].anilist_char_id;
                    out[idx] = draft;
                    if out[idx].anilist_char_id.is_none() {
                        out[idx].anilist_char_id = preserved_anilist;
                    }
                } else if out[idx].anilist_char_id.is_none() && draft.anilist_char_id.is_some() {
                    out[idx].anilist_char_id = draft.anilist_char_id;
                }
                continue;
            }
            skey_idx.insert(key, out.len());
        }
        out.push(draft);
    }

    out
}

pub async fn flush_batch(
    pool: &PgPool,
    pending: &PendingBatch,
    drafts: &[CharacterDraft],
) -> Result<usize, BotError> {
    if pending.is_empty() && drafts.is_empty() {
        return Ok(0);
    }

    let mut tx = crate::db::begin(pool).await?;

    if !pending.series_inserts.is_empty() {
        let mut s_ids = Vec::with_capacity(pending.series_inserts.len());
        let mut s_names = Vec::with_capacity(pending.series_inserts.len());
        let mut s_aids = Vec::with_capacity(pending.series_inserts.len());
        for (id, name, aid) in &pending.series_inserts {
            s_ids.push(id.clone());
            s_names.push(name.clone());
            s_aids.push(*aid);
        }
        sqlx::query(
            r#"
            INSERT INTO series (series_id, series_name, anilist_media_id)
            SELECT id, name, aid
            FROM UNNEST($1::text[], $2::text[], $3::int4[]) AS v(id, name, aid)
            ON CONFLICT DO NOTHING
            "#,
        )
        .bind(&s_ids)
        .bind(&s_names)
        .bind(&s_aids)
        .execute(&mut *tx)
        .await?;
    }

    if !pending.anilist_links.is_empty() {
        let mut l_ids = Vec::with_capacity(pending.anilist_links.len());
        let mut l_aids = Vec::with_capacity(pending.anilist_links.len());
        for (id, aid) in &pending.anilist_links {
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

    if !pending.external_links.is_empty() {
        let mut e_sources = Vec::with_capacity(pending.external_links.len());
        let mut e_ids = Vec::with_capacity(pending.external_links.len());
        let mut e_sids = Vec::with_capacity(pending.external_links.len());
        for (src, ext, sid) in &pending.external_links {
            e_sources.push(src.clone());
            e_ids.push(ext.clone());
            e_sids.push(sid.clone());
        }
        sqlx::query(
            r#"
            INSERT INTO series_external_ids (source, external_id, series_id)
            SELECT src, ext, sid
            FROM UNNEST($1::text[], $2::text[], $3::text[]) AS v(src, ext, sid)
            WHERE EXISTS (SELECT 1 FROM series s WHERE s.series_id = v.sid)
            ON CONFLICT (source, external_id) DO NOTHING
            "#,
        )
        .bind(&e_sources)
        .bind(&e_ids)
        .bind(&e_sids)
        .execute(&mut *tx)
        .await?;
    }

    let deduped = dedup_drafts(drafts);
    let mut anilist_batch = Vec::new();
    let mut generic_batch = Vec::new();

    for d in &deduped {
        if d.anilist_char_id.is_some() {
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
    let mut sources = Vec::with_capacity(batch.len());
    let mut source_keys = Vec::with_capacity(batch.len());

    for d in batch {
        aids.push(d.anilist_char_id.unwrap_or(0));
        names.push(d.character_name.clone());
        sids.push(d.series_id.clone());
        snames.push(d.series_name.clone());
        imgs.push(d.image_url.clone());
        rarities.push(d.rarity_tier.to_string());
        weights.push(d.weight);
        sources.push(d.source.db_name().to_string());
        source_keys.push(d.source_key.clone());
    }

    // Update rows already matched by anilist_character_id without downgrading
    // higher-precedence source provenance or rarer tiers.
    sqlx::query(
        r#"
        UPDATE card_templates AS t
        SET base_image_url = CASE
                WHEN (CASE v.src WHEN 'anilist' THEN 100 WHEN 'anilist_manga' THEN 90 WHEN 'game' THEN 80 WHEN 'gbf' THEN 80 WHEN 'shikimori' THEN 50 WHEN 'vndb' THEN 40 ELSE 10 END)
                     >= (CASE t.source WHEN 'anilist' THEN 100 WHEN 'anilist_manga' THEN 90 WHEN 'game' THEN 80 WHEN 'gbf' THEN 80 WHEN 'shikimori' THEN 50 WHEN 'vndb' THEN 40 ELSE 10 END)
                     OR t.base_image_url IS NULL OR t.base_image_url = ''
                THEN v.img
                ELSE t.base_image_url
            END,
            rarity_tier = CASE WHEN v.weight <= t.weight THEN v.rarity ELSE t.rarity_tier END,
            weight = LEAST(t.weight, v.weight),
            source = CASE
                WHEN (CASE v.src WHEN 'anilist' THEN 100 WHEN 'anilist_manga' THEN 90 WHEN 'game' THEN 80 WHEN 'gbf' THEN 80 WHEN 'shikimori' THEN 50 WHEN 'vndb' THEN 40 ELSE 10 END)
                     > (CASE t.source WHEN 'anilist' THEN 100 WHEN 'anilist_manga' THEN 90 WHEN 'game' THEN 80 WHEN 'gbf' THEN 80 WHEN 'shikimori' THEN 50 WHEN 'vndb' THEN 40 ELSE 10 END)
                     AND (
                         v.skey IS NULL
                         OR NOT EXISTS (
                             SELECT 1 FROM card_templates c
                             WHERE c.source = v.src
                               AND c.source_key = v.skey
                               AND c.template_id <> t.template_id
                         )
                     )
                THEN v.src
                ELSE t.source
            END,
            source_key = CASE
                WHEN (
                    (CASE v.src WHEN 'anilist' THEN 100 WHEN 'anilist_manga' THEN 90 WHEN 'game' THEN 80 WHEN 'gbf' THEN 80 WHEN 'shikimori' THEN 50 WHEN 'vndb' THEN 40 ELSE 10 END)
                     > (CASE t.source WHEN 'anilist' THEN 100 WHEN 'anilist_manga' THEN 90 WHEN 'game' THEN 80 WHEN 'gbf' THEN 80 WHEN 'shikimori' THEN 50 WHEN 'vndb' THEN 40 ELSE 10 END)
                    OR (t.source = v.src AND t.source_key IS NULL)
                )
                     AND (
                         v.skey IS NULL
                         OR NOT EXISTS (
                             SELECT 1 FROM card_templates c
                             WHERE c.source = v.src
                               AND c.source_key = v.skey
                               AND c.template_id <> t.template_id
                         )
                     )
                THEN v.skey
                ELSE t.source_key
            END
        FROM UNNEST($1::int4[], $2::text[], $3::text[], $4::int4[], $5::text[], $6::text[])
            AS v(aid, img, rarity, weight, src, skey)
        WHERE t.anilist_character_id = v.aid
        "#,
    )
    .bind(&aids)
    .bind(&imgs)
    .bind(&rarities)
    .bind(&weights)
    .bind(&sources)
    .bind(&source_keys)
    .execute(&mut **tx)
    .await?;

    sqlx::query(
        r#"
        INSERT INTO card_templates
            (character_name, series_id, series_name, base_image_url, rarity_tier, weight, anilist_character_id, source, source_key)
        SELECT DISTINCT ON (v.sid, lower(v.name))
            v.name, v.sid, v.sname, v.img, v.rarity, v.weight, v.aid, v.src, v.skey
        FROM UNNEST(
            $1::text[], $2::text[], $3::text[], $4::text[], $5::text[], $6::int4[], $7::int4[], $8::text[], $9::text[]
        ) AS v(name, sid, sname, img, rarity, weight, aid, src, skey)
        WHERE EXISTS (SELECT 1 FROM series s WHERE s.series_id = v.sid)
          AND NOT EXISTS (
            SELECT 1 FROM card_templates c WHERE c.anilist_character_id = v.aid
        )
          AND NOT EXISTS (
            SELECT 1 FROM card_templates c
            WHERE v.skey IS NOT NULL AND c.source = v.src AND c.source_key = v.skey
        )
        ORDER BY v.sid, lower(v.name), v.weight ASC
        ON CONFLICT (series_id, lower(character_name)) DO UPDATE
        SET base_image_url = CASE
                WHEN (CASE EXCLUDED.source WHEN 'anilist' THEN 100 WHEN 'anilist_manga' THEN 90 ELSE 80 END)
                     >= (CASE card_templates.source WHEN 'anilist' THEN 100 WHEN 'anilist_manga' THEN 90 WHEN 'game' THEN 80 WHEN 'gbf' THEN 80 WHEN 'shikimori' THEN 50 WHEN 'vndb' THEN 40 ELSE 10 END)
                     OR card_templates.base_image_url IS NULL OR card_templates.base_image_url = ''
                THEN EXCLUDED.base_image_url
                ELSE card_templates.base_image_url
            END,
            rarity_tier = CASE WHEN EXCLUDED.weight <= card_templates.weight THEN EXCLUDED.rarity_tier ELSE card_templates.rarity_tier END,
            weight = LEAST(card_templates.weight, EXCLUDED.weight),
            anilist_character_id = COALESCE(card_templates.anilist_character_id, EXCLUDED.anilist_character_id),
            source = CASE
                WHEN (CASE EXCLUDED.source WHEN 'anilist' THEN 100 WHEN 'anilist_manga' THEN 90 ELSE 80 END)
                     > (CASE card_templates.source WHEN 'anilist' THEN 100 WHEN 'anilist_manga' THEN 90 WHEN 'game' THEN 80 WHEN 'gbf' THEN 80 WHEN 'shikimori' THEN 50 WHEN 'vndb' THEN 40 ELSE 10 END)
                THEN EXCLUDED.source
                ELSE card_templates.source
            END,
            source_key = CASE
                WHEN (CASE EXCLUDED.source WHEN 'anilist' THEN 100 WHEN 'anilist_manga' THEN 90 ELSE 80 END)
                     > (CASE card_templates.source WHEN 'anilist' THEN 100 WHEN 'anilist_manga' THEN 90 WHEN 'game' THEN 80 WHEN 'gbf' THEN 80 WHEN 'shikimori' THEN 50 WHEN 'vndb' THEN 40 ELSE 10 END)
                THEN EXCLUDED.source_key
                ELSE card_templates.source_key
            END
        "#,
    )
    .bind(&names)
    .bind(&sids)
    .bind(&snames)
    .bind(&imgs)
    .bind(&rarities)
    .bind(&weights)
    .bind(&aids)
    .bind(&sources)
    .bind(&source_keys)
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
    let mut sources = Vec::with_capacity(batch.len());
    let mut source_keys = Vec::with_capacity(batch.len());

    for d in batch {
        names.push(d.character_name.clone());
        sids.push(d.series_id.clone());
        snames.push(d.series_name.clone());
        imgs.push(d.image_url.clone());
        rarities.push(d.rarity_tier.to_string());
        weights.push(d.weight);
        sources.push(d.source.db_name().to_string());
        source_keys.push(d.source_key.clone());
    }

    // 1. Update rows already owned by the exact same (source, source_key).
    sqlx::query(
        r#"
        UPDATE card_templates AS t
        SET base_image_url = CASE
                WHEN t.base_image_url IS NULL OR t.base_image_url = '' OR t.anilist_character_id IS NULL
                THEN v.img
                ELSE t.base_image_url
            END,
            rarity_tier = CASE WHEN v.weight <= t.weight THEN v.rarity ELSE t.rarity_tier END,
            weight = LEAST(t.weight, v.weight)
        FROM UNNEST($1::text[], $2::text[], $3::text[], $4::text[], $5::int4[])
            AS v(src, skey, img, rarity, weight)
        WHERE v.skey IS NOT NULL
          AND t.source = v.src
          AND t.source_key = v.skey
        "#,
    )
    .bind(&sources)
    .bind(&source_keys)
    .bind(&imgs)
    .bind(&rarities)
    .bind(&weights)
    .execute(&mut **tx)
    .await?;

    // 2. Insert new rows; on conflict with (series_id, lower(character_name)),
    // enforce strict source-precedence so lower-confidence sources (Shikimori/VNDB)
    // never overwrite AniList/game portraits or rarities.
    sqlx::query(
        r#"
        INSERT INTO card_templates
            (character_name, series_id, series_name, base_image_url, rarity_tier, weight, source, source_key)
        SELECT DISTINCT ON (v.sid, lower(v.name))
            v.name, v.sid, v.sname, v.img, v.rarity, v.weight, v.src, v.skey
        FROM UNNEST(
            $1::text[], $2::text[], $3::text[], $4::text[], $5::text[], $6::int4[], $7::text[], $8::text[]
        ) AS v(name, sid, sname, img, rarity, weight, src, skey)
        WHERE EXISTS (SELECT 1 FROM series s WHERE s.series_id = v.sid)
          AND NOT EXISTS (
            SELECT 1 FROM card_templates c
            WHERE v.skey IS NOT NULL AND c.source = v.src AND c.source_key = v.skey
        )
        ORDER BY v.sid, lower(v.name), v.weight ASC
        ON CONFLICT (series_id, lower(character_name)) DO UPDATE
        SET base_image_url = CASE
                WHEN card_templates.base_image_url IS NULL OR card_templates.base_image_url = ''
                THEN EXCLUDED.base_image_url
                WHEN (CASE EXCLUDED.source WHEN 'anilist' THEN 100 WHEN 'anilist_manga' THEN 90 WHEN 'game' THEN 80 WHEN 'gbf' THEN 80 WHEN 'shikimori' THEN 50 WHEN 'vndb' THEN 40 ELSE 10 END)
                     >= (CASE card_templates.source WHEN 'anilist' THEN 100 WHEN 'anilist_manga' THEN 90 WHEN 'game' THEN 80 WHEN 'gbf' THEN 80 WHEN 'shikimori' THEN 50 WHEN 'vndb' THEN 40 ELSE 10 END)
                     AND card_templates.anilist_character_id IS NULL
                THEN EXCLUDED.base_image_url
                ELSE card_templates.base_image_url
            END,
            rarity_tier = CASE
                WHEN (CASE EXCLUDED.source WHEN 'anilist' THEN 100 WHEN 'anilist_manga' THEN 90 WHEN 'game' THEN 80 WHEN 'gbf' THEN 80 WHEN 'shikimori' THEN 50 WHEN 'vndb' THEN 40 ELSE 10 END)
                     >= (CASE card_templates.source WHEN 'anilist' THEN 100 WHEN 'anilist_manga' THEN 90 WHEN 'game' THEN 80 WHEN 'gbf' THEN 80 WHEN 'shikimori' THEN 50 WHEN 'vndb' THEN 40 ELSE 10 END)
                     AND EXCLUDED.weight <= card_templates.weight
                THEN EXCLUDED.rarity_tier
                ELSE card_templates.rarity_tier
            END,
            weight = CASE
                WHEN (CASE EXCLUDED.source WHEN 'anilist' THEN 100 WHEN 'anilist_manga' THEN 90 WHEN 'game' THEN 80 WHEN 'gbf' THEN 80 WHEN 'shikimori' THEN 50 WHEN 'vndb' THEN 40 ELSE 10 END)
                     >= (CASE card_templates.source WHEN 'anilist' THEN 100 WHEN 'anilist_manga' THEN 90 WHEN 'game' THEN 80 WHEN 'gbf' THEN 80 WHEN 'shikimori' THEN 50 WHEN 'vndb' THEN 40 ELSE 10 END)
                THEN LEAST(card_templates.weight, EXCLUDED.weight)
                ELSE card_templates.weight
            END,
            source = CASE
                WHEN (CASE EXCLUDED.source WHEN 'anilist' THEN 100 WHEN 'anilist_manga' THEN 90 WHEN 'game' THEN 80 WHEN 'gbf' THEN 80 WHEN 'shikimori' THEN 50 WHEN 'vndb' THEN 40 ELSE 10 END)
                     > (CASE card_templates.source WHEN 'anilist' THEN 100 WHEN 'anilist_manga' THEN 90 WHEN 'game' THEN 80 WHEN 'gbf' THEN 80 WHEN 'shikimori' THEN 50 WHEN 'vndb' THEN 40 ELSE 10 END)
                THEN EXCLUDED.source
                ELSE card_templates.source
            END,
            source_key = CASE
                WHEN (CASE EXCLUDED.source WHEN 'anilist' THEN 100 WHEN 'anilist_manga' THEN 90 WHEN 'game' THEN 80 WHEN 'gbf' THEN 80 WHEN 'shikimori' THEN 50 WHEN 'vndb' THEN 40 ELSE 10 END)
                     > (CASE card_templates.source WHEN 'anilist' THEN 100 WHEN 'anilist_manga' THEN 90 WHEN 'game' THEN 80 WHEN 'gbf' THEN 80 WHEN 'shikimori' THEN 50 WHEN 'vndb' THEN 40 ELSE 10 END)
                THEN EXCLUDED.source_key
                ELSE card_templates.source_key
            END
        "#,
    )
    .bind(&names)
    .bind(&sids)
    .bind(&snames)
    .bind(&imgs)
    .bind(&rarities)
    .bind(&weights)
    .bind(&sources)
    .bind(&source_keys)
    .execute(&mut **tx)
    .await?;

    Ok(())
}

pub async fn load_sync_cursor(pool: &PgPool, source: &str) -> Result<Option<String>, BotError> {
    let cursor: Option<Option<String>> =
        sqlx::query_scalar("SELECT cursor FROM sync_state WHERE source = $1")
            .bind(source)
            .fetch_optional(pool)
            .await?;
    Ok(cursor.flatten().filter(|s| !s.trim().is_empty()))
}

pub async fn save_sync_cursor(
    pool: &PgPool,
    source: &str,
    cursor: Option<&str>,
) -> Result<(), BotError> {
    sqlx::query(
        r#"
        INSERT INTO sync_state (source, cursor, updated_at)
        VALUES ($1, $2, now())
        ON CONFLICT (source) DO UPDATE
        SET cursor = EXCLUDED.cursor,
            updated_at = now()
        "#,
    )
    .bind(source)
    .bind(cursor)
    .execute(pool)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_valid_deterministic_series_ids() {
        let id = series_id_for_key("anilist", "20", 0);
        assert_eq!(id.len(), 6);
        assert!(id.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')));
        assert_eq!(id, series_id_for_key("anilist", "20", 0));
        assert_ne!(id, series_id_for_key("anilist", "20", 1));

        let b36 = base36_series_id_for_key("vndb", "v123", 600);
        assert_eq!(b36.len(), 6);
        assert!(b36.chars().all(|c| matches!(c, '0'..='9' | 'a'..='z')));
    }

    #[test]
    fn source_precedence_orders_authoritative_sources_first() {
        assert!(source_priority("anilist") > source_priority("anilist_manga"));
        assert!(source_priority("anilist_manga") > source_priority("game"));
        assert!(source_priority("game") >= source_priority("gbf"));
        assert!(source_priority("gbf") > source_priority("shikimori"));
        assert!(source_priority("shikimori") > source_priority("vndb"));
        assert!(source_priority("vndb") > source_priority("seed"));
    }

    #[test]
    fn registry_deduplicates_across_anime_manga_and_mal_without_colliding_anilist_id() {
        let mut reg = SeriesRegistry::new_empty();
        let mut pending = PendingBatch::new();

        let anime_ext = SeriesExtIds {
            anilist_anime_media_id: Some(20),
            external_links: vec![
                ("anilist_anime", "20".into()),
                ("mal_anime", "20".into()),
            ],
        };
        let (sid1, sname1) = reg.resolve_or_queue(
            "anilist",
            "20",
            "Naruto",
            &["Naruto".into(), "NARUTO".into()],
            &anime_ext,
            &mut pending,
        );
        assert_eq!(sname1, "Naruto");
        assert_eq!(pending.series_inserts.len(), 1);

        // Manga with a different AniList media ID should reuse the exact same series_id
        // and must NOT overwrite series.anilist_media_id.
        let manga_ext = SeriesExtIds {
            anilist_anime_media_id: None,
            external_links: vec![
                ("anilist_manga", "30011".into()),
                ("mal_manga", "11".into()),
            ],
        };
        let (sid2, sname2) = reg.resolve_or_queue(
            "anilist_manga",
            "30011",
            "Naruto",
            &["Naruto".into()],
            &manga_ext,
            &mut pending,
        );
        assert_eq!(sid2, sid1);
        assert_eq!(sname2, "Naruto");
        assert_eq!(pending.series_inserts.len(), 1);
        assert!(pending.anilist_links.is_empty());

        // Shikimori anime matches via mal_anime even if title differs.
        let shiki_ext = SeriesExtIds {
            anilist_anime_media_id: None,
            external_links: vec![
                ("shikimori_anime", "20".into()),
                ("mal_anime", "20".into()),
            ],
        };
        let (sid3, _) = reg.resolve_or_queue(
            "shikimori_anime",
            "20",
            "Naruto JP Variant",
            &["Naruto JP Variant".into()],
            &shiki_ext,
            &mut pending,
        );
        assert_eq!(sid3, sid1);
    }

    #[test]
    fn dedup_drafts_merges_unicode_case_variants_keeping_highest_priority_and_rarest() {
        let drafts = vec![
            CharacterDraft {
                source: CatalogSource::Shikimori,
                source_key: Some("999".into()),
                anilist_char_id: None,
                character_name: "éclair".into(),
                series_id: "abcdef".into(),
                series_name: "Test".into(),
                image_url: "https://shikimori.io/uploads/poster/characters/999/a.jpg".into(),
                rarity_tier: "standard",
                weight: 1000,
            },
            CharacterDraft {
                source: CatalogSource::Anilist,
                source_key: Some("42".into()),
                anilist_char_id: Some(42),
                character_name: "Éclair".into(),
                series_id: "abcdef".into(),
                series_name: "Test".into(),
                image_url: "https://s4.anilist.co/file/anilistcdn/character/large/b42.png".into(),
                rarity_tier: "shiny",
                weight: 40,
            },
        ];
        let deduped = dedup_drafts(&drafts);
        assert_eq!(deduped.len(), 1);
        assert_eq!(deduped[0].source, CatalogSource::Anilist);
        assert_eq!(deduped[0].weight, 40);
        assert_eq!(deduped[0].anilist_char_id, Some(42));
    }

    #[test]
    fn dedup_drafts_keeps_best_entry_on_anilist_id_and_source_key_collisions() {
        let anilist_collision = vec![
            CharacterDraft {
                source: CatalogSource::AnilistManga,
                source_key: Some("77".into()),
                anilist_char_id: Some(77),
                character_name: "Support Form".into(),
                series_id: "aaaaaa".into(),
                series_name: "Series A".into(),
                image_url: "https://s4.anilist.co/a.png".into(),
                rarity_tier: "standard",
                weight: 1000,
            },
            CharacterDraft {
                source: CatalogSource::Anilist,
                source_key: Some("77".into()),
                anilist_char_id: Some(77),
                character_name: "Main Form".into(),
                series_id: "bbbbbb".into(),
                series_name: "Series B".into(),
                image_url: "https://s4.anilist.co/b.png".into(),
                rarity_tier: "shiny",
                weight: 40,
            },
        ];
        let res = dedup_drafts(&anilist_collision);
        assert_eq!(res.len(), 1);
        assert_eq!(res[0].source, CatalogSource::Anilist);
        assert_eq!(res[0].weight, 40);
        assert_eq!(res[0].character_name, "Main Form");

        let source_key_collision = vec![
            CharacterDraft {
                source: CatalogSource::Shikimori,
                source_key: Some("500".into()),
                anilist_char_id: None,
                character_name: "Side Entry".into(),
                series_id: "cccccc".into(),
                series_name: "Series C".into(),
                image_url: "https://shikimori.io/uploads/poster/characters/500/a.jpeg".into(),
                rarity_tier: "standard",
                weight: 1000,
            },
            CharacterDraft {
                source: CatalogSource::Shikimori,
                source_key: Some("500".into()),
                anilist_char_id: None,
                character_name: "Main Entry".into(),
                series_id: "dddddd".into(),
                series_name: "Series D".into(),
                image_url: "https://shikimori.io/uploads/poster/characters/500/a.jpeg".into(),
                rarity_tier: "rare",
                weight: 180,
            },
        ];
        let res2 = dedup_drafts(&source_key_collision);
        assert_eq!(res2.len(), 1);
        assert_eq!(res2[0].weight, 180);
        assert_eq!(res2[0].character_name, "Main Entry");
    }
}
