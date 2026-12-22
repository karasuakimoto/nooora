pub mod anilist;
pub mod db;
pub mod games;
pub mod http;
pub mod shikimori;
pub mod vndb;

use sqlx::PgPool;

use crate::config::Config;
use crate::error::BotError;
use crate::sync::anilist::MediaKind;
use crate::sync::db::SeriesRegistry;

use crate::sync::db::prune_unpictured_cards;
use crate::sync::http::build_sync_http;

pub const DEFAULT_ANILIST_DELAY_MS: u64 = 2_100;
pub const DEFAULT_VNDB_DELAY_MS: u64 = 1_550;
pub const DEFAULT_SHIKIMORI_DELAY_MS: u64 = 900;

#[derive(Debug, Clone)]
pub struct SyncOptions {
    pub start_page: u32,
    pub max_pages: Option<u32>,
    pub manga_pages: Option<u32>,
    pub vndb_pages: Option<u32>,
    pub shikimori_pages: Option<u32>,
    pub deep_char_pages: u32,
    pub deep_char_min_pop: i32,
    pub vndb_min_votes: i32,
    pub vndb_after: Option<String>,
    pub delay_ms: u64,
    pub delay_override: bool,
    pub vndb_delay_ms: u64,
    pub shikimori_delay_ms: u64,
    pub include_games: bool,
    pub include_anime: bool,
    pub include_manga: bool,
    pub include_vndb: bool,
    pub include_shikimori: bool,
    pub explicit_no_manga: bool,
    pub resume: bool,
    pub show_help: bool,
}

impl Default for SyncOptions {
    fn default() -> Self {
        Self {
            start_page: 1,
            max_pages: Some(20),
            manga_pages: Some(10),
            vndb_pages: Some(20),
            shikimori_pages: Some(10),
            deep_char_pages: 0,
            deep_char_min_pop: 15_000,
            vndb_min_votes: 15,
            vndb_after: None,
            delay_ms: DEFAULT_ANILIST_DELAY_MS,
            delay_override: false,
            vndb_delay_ms: DEFAULT_VNDB_DELAY_MS,
            shikimori_delay_ms: DEFAULT_SHIKIMORI_DELAY_MS,
            include_games: true,
            include_anime: true,
            include_manga: true,
            include_vndb: true,
            include_shikimori: true,
            explicit_no_manga: false,
            resume: false,
            show_help: false,
        }
    }
}

impl SyncOptions {
    pub fn effective_anilist_delay_ms(&self) -> u64 {
        if self.delay_override {
            self.delay_ms
        } else {
            self.delay_ms.max(DEFAULT_ANILIST_DELAY_MS)
        }
    }

    pub fn effective_vndb_delay_ms(&self) -> u64 {
        if self.delay_override {
            self.delay_ms
        } else {
            self.vndb_delay_ms
        }
    }

    pub fn effective_shikimori_delay_ms(&self) -> u64 {
        if self.delay_override {
            self.delay_ms
        } else {
            self.shikimori_delay_ms
        }
    }

    pub fn any_source_enabled(&self) -> bool {
        self.include_games
            || self.include_anime
            || self.include_manga
            || self.include_vndb
            || self.include_shikimori
    }

    #[cfg(test)]
    pub fn parse_cli(args: &[String]) -> Result<Self, BotError> {
        Self::parse_cli_for_command("sync", args)
    }

    pub fn parse_cli_for_command(command: &str, args: &[String]) -> Result<Self, BotError> {
        let mut opts = Self::default();
        if command == "sync-anilist" {
            opts.include_games = false;
            opts.include_anime = true;
            opts.include_manga = false;
            opts.include_vndb = false;
            opts.include_shikimori = false;
        }

        let mut explicit_pages = false;
        let mut explicit_manga_pages = false;
        let mut explicit_vndb_pages = false;
        let mut explicit_shikimori_pages = false;
        let mut explicit_deep_chars = false;
        let mut explicit_vndb_min_votes = false;

        let mut idx = 0;
        while idx < args.len() {
            match args[idx].as_str() {
                "-h" | "--help" => {
                    opts.show_help = true;
                    return Ok(opts);
                }
                "--all" => {
                    if !explicit_pages {
                        opts.max_pages = None;
                    }
                    if !explicit_manga_pages {
                        opts.manga_pages = None;
                    }
                    if !explicit_vndb_pages {
                        opts.vndb_pages = None;
                    }
                    if !explicit_shikimori_pages {
                        opts.shikimori_pages = None;
                    }
                    if !explicit_deep_chars {
                        opts.deep_char_pages = 3;
                    }
                    if !explicit_vndb_min_votes {
                        opts.vndb_min_votes = 5;
                    }
                }
                "--all-sources" => {
                    opts.include_games = true;
                    opts.include_anime = true;
                    opts.include_manga = true;
                    opts.include_vndb = true;
                    opts.include_shikimori = true;
                    opts.explicit_no_manga = false;
                }
                "--sources" => {
                    idx += 1;
                    let raw = args.get(idx).ok_or_else(|| {
                        BotError::user_message("--sources requires a comma-separated source list")
                    })?;
                    opts.apply_source_list(raw)?;
                    if opts.include_manga {
                        opts.explicit_no_manga = false;
                    }
                }
                "--games-only" => {
                    opts.disable_all_sources();
                    opts.include_games = true;
                }
                "--anime-only" => {
                    opts.disable_all_sources();
                    opts.include_anime = true;
                }
                "--manga-only" => {
                    opts.disable_all_sources();
                    opts.include_manga = true;
                    opts.explicit_no_manga = false;
                }
                "--vndb-only" => {
                    opts.disable_all_sources();
                    opts.include_vndb = true;
                }
                "--shikimori-only" => {
                    opts.disable_all_sources();
                    opts.include_shikimori = true;
                }
                "--manga" => {
                    opts.include_manga = true;
                    opts.explicit_no_manga = false;
                }
                "--no-manga" => {
                    opts.include_manga = false;
                    opts.explicit_no_manga = true;
                }
                "--vndb" => {
                    opts.include_vndb = true;
                }
                "--no-vndb" => {
                    opts.include_vndb = false;
                }
                "--shikimori" => {
                    opts.include_shikimori = true;
                }
                "--no-shikimori" => {
                    opts.include_shikimori = false;
                }
                "--deep-chars" => {
                    explicit_deep_chars = true;
                    if opts.deep_char_pages == 0 {
                        opts.deep_char_pages = 3;
                    }
                }
                "--no-deep-chars" => {
                    explicit_deep_chars = true;
                    opts.deep_char_pages = 0;
                }
                "--deep-char-pages" | "--max-char-pages" => {
                    idx += 1;
                    let raw = args.get(idx).ok_or_else(|| {
                        BotError::user_message("--deep-char-pages requires a non-negative integer")
                    })?;
                    let parsed: u32 = raw.parse().map_err(|_| {
                        BotError::user_message("--deep-char-pages must be an integer")
                    })?;
                    explicit_deep_chars = true;
                    opts.deep_char_pages = parsed;
                }
                "--deep-char-min-pop" => {
                    idx += 1;
                    let raw = args.get(idx).ok_or_else(|| {
                        BotError::user_message("--deep-char-min-pop requires a non-negative integer")
                    })?;
                    let parsed: i32 = raw.parse().map_err(|_| {
                        BotError::user_message("--deep-char-min-pop must be a non-negative integer")
                    })?;
                    if parsed < 0 {
                        return Err(BotError::user_message(
                            "--deep-char-min-pop must be a non-negative integer",
                        ));
                    }
                    opts.deep_char_min_pop = parsed;
                }
                "--pages" => {
                    idx += 1;
                    let raw = args.get(idx).ok_or_else(|| {
                        BotError::user_message("--pages requires a positive integer")
                    })?;
                    let parsed: u32 = raw.parse().map_err(|_| {
                        BotError::user_message("--pages must be a positive integer")
                    })?;
                    explicit_pages = true;
                    opts.max_pages = Some(parsed.max(1));
                }
                "--manga-pages" => {
                    idx += 1;
                    let raw = args.get(idx).ok_or_else(|| {
                        BotError::user_message("--manga-pages requires a positive integer")
                    })?;
                    let parsed: u32 = raw.parse().map_err(|_| {
                        BotError::user_message("--manga-pages must be a positive integer")
                    })?;
                    explicit_manga_pages = true;
                    opts.manga_pages = Some(parsed.max(1));
                }
                "--vndb-pages" => {
                    idx += 1;
                    let raw = args.get(idx).ok_or_else(|| {
                        BotError::user_message("--vndb-pages requires a positive integer")
                    })?;
                    let parsed: u32 = raw.parse().map_err(|_| {
                        BotError::user_message("--vndb-pages must be a positive integer")
                    })?;
                    explicit_vndb_pages = true;
                    opts.vndb_pages = Some(parsed.max(1));
                }
                "--vndb-min-votes" => {
                    idx += 1;
                    let raw = args.get(idx).ok_or_else(|| {
                        BotError::user_message("--vndb-min-votes requires a non-negative integer")
                    })?;
                    let parsed: i32 = raw.parse().map_err(|_| {
                        BotError::user_message("--vndb-min-votes must be a non-negative integer")
                    })?;
                    if parsed < 0 {
                        return Err(BotError::user_message(
                            "--vndb-min-votes must be a non-negative integer",
                        ));
                    }
                    explicit_vndb_min_votes = true;
                    opts.vndb_min_votes = parsed;
                }
                "--vndb-after" => {
                    idx += 1;
                    let raw = args.get(idx).ok_or_else(|| {
                        BotError::user_message("--vndb-after requires a character id (e.g. c5000)")
                    })?;
                    let normalized = vndb::normalize_vndb_cursor(raw).ok_or_else(|| {
                        BotError::user_message(format!(
                            "invalid --vndb-after id `{raw}` (expected a positive VNDB character id like c1 or c5000)"
                        ))
                    })?;
                    opts.vndb_after = Some(normalized);
                }
                "--shikimori-pages" => {
                    idx += 1;
                    let raw = args.get(idx).ok_or_else(|| {
                        BotError::user_message("--shikimori-pages requires a positive integer")
                    })?;
                    let parsed: u32 = raw.parse().map_err(|_| {
                        BotError::user_message("--shikimori-pages must be a positive integer")
                    })?;
                    explicit_shikimori_pages = true;
                    opts.shikimori_pages = Some(parsed.max(1));
                }
                "--start-page" => {
                    idx += 1;
                    let raw = args.get(idx).ok_or_else(|| {
                        BotError::user_message("--start-page requires a positive integer")
                    })?;
                    let parsed: u32 = raw.parse().map_err(|_| {
                        BotError::user_message("--start-page must be a positive integer")
                    })?;
                    opts.start_page = parsed.max(1);
                }
                "--delay-ms" => {
                    idx += 1;
                    let raw = args.get(idx).ok_or_else(|| {
                        BotError::user_message("--delay-ms requires a number")
                    })?;
                    opts.delay_ms = raw.parse().map_err(|_| {
                        BotError::user_message("--delay-ms must be an integer")
                    })?;
                    opts.delay_override = true;
                }
                "--vndb-delay-ms" => {
                    idx += 1;
                    let raw = args.get(idx).ok_or_else(|| {
                        BotError::user_message("--vndb-delay-ms requires a number")
                    })?;
                    opts.vndb_delay_ms = raw.parse().map_err(|_| {
                        BotError::user_message("--vndb-delay-ms must be an integer")
                    })?;
                }
                "--shikimori-delay-ms" => {
                    idx += 1;
                    let raw = args.get(idx).ok_or_else(|| {
                        BotError::user_message("--shikimori-delay-ms requires a number")
                    })?;
                    opts.shikimori_delay_ms = raw.parse().map_err(|_| {
                        BotError::user_message("--shikimori-delay-ms must be an integer")
                    })?;
                }
                "--resume" => {
                    opts.resume = true;
                }
                other => {
                    return Err(BotError::user_message(format!(
                        "unknown sync flag `{other}` (run `nooora sync --help` for usage)"
                    )));
                }
            }
            idx += 1;
        }

        Ok(opts)
    }

    pub fn from_startup_config(
        config: &Config,
        with_art: i64,
        need_games: bool,
        need_anime: bool,
        need_manga: bool,
        need_vndb: bool,
        need_shikimori: bool,
    ) -> Result<Self, BotError> {
        let mut opts = Self::default();
        if let Some(ref raw) = config.sync_sources {
            opts.apply_source_list(raw)?;
        }
        let bootstrap = with_art < 100;
        let anime_pages = if config.sync_pages > 0 {
            config.sync_pages
        } else if bootstrap {
            20
        } else {
            0
        };
        let manga_pages = if config.sync_manga_pages > 0 {
            config.sync_manga_pages
        } else if bootstrap {
            10
        } else {
            0
        };
        let vndb_pages = if config.sync_vndb_pages > 0 {
            config.sync_vndb_pages
        } else if bootstrap {
            15
        } else {
            0
        };
        let shikimori_pages = if config.sync_shikimori_pages > 0 {
            config.sync_shikimori_pages
        } else if bootstrap {
            5
        } else {
            0
        };

        opts.include_games = opts.include_games && need_games;
        opts.include_anime = opts.include_anime && anime_pages > 0 && need_anime;
        opts.include_manga = opts.include_manga && manga_pages > 0 && need_manga;
        opts.include_vndb = opts.include_vndb && vndb_pages > 0 && need_vndb;
        opts.include_shikimori = opts.include_shikimori && shikimori_pages > 0 && need_shikimori;

        opts.max_pages = Some(anime_pages.max(1));
        opts.manga_pages = Some(manga_pages.max(1));
        opts.vndb_pages = Some(vndb_pages.max(1));
        opts.shikimori_pages = Some(shikimori_pages.max(1));
        opts.deep_char_pages = if config.sync_deep_chars { 2 } else { 0 };
        opts.delay_ms = config.sync_delay_ms.max(DEFAULT_ANILIST_DELAY_MS);
        opts.resume = true;
        Ok(opts)
    }

    fn disable_all_sources(&mut self) {
        self.include_games = false;
        self.include_anime = false;
        self.include_manga = false;
        self.include_vndb = false;
        self.include_shikimori = false;
    }

    pub fn apply_source_list(&mut self, raw: &str) -> Result<(), BotError> {
        self.disable_all_sources();
        let mut any = false;
        for token in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            any = true;
            match token.to_ascii_lowercase().as_str() {
                "all" => {
                    self.include_games = true;
                    self.include_anime = true;
                    self.include_manga = true;
                    self.include_vndb = true;
                    self.include_shikimori = true;
                }
                "games" | "game" | "gbf" => {
                    self.include_games = true;
                }
                "anilist" => {
                    self.include_anime = true;
                    self.include_manga = true;
                }
                "anilist-anime" | "anime" => {
                    self.include_anime = true;
                }
                "anilist-manga" | "manga" => {
                    self.include_manga = true;
                }
                "vndb" => {
                    self.include_vndb = true;
                }
                "shikimori" => {
                    self.include_shikimori = true;
                }
                other => {
                    return Err(BotError::user_message(format!(
                        "unknown sync source `{other}` (valid: games, anilist, anilist-anime, anilist-manga, vndb, shikimori, all)"
                    )));
                }
            }
        }
        if !any {
            return Err(BotError::user_message("--sources must name at least one source"));
        }
        Ok(())
    }
}

pub fn usage_text() -> &'static str {
    r#"Usage: nooora sync [FLAGS]
       nooora sync-anilist [FLAGS]

Imports SFW pictured characters from AniList (Anime & Manga/LN/Manhwa), VNDB,
Shikimori (Anime & Manga full casts), and 17 game/pop-culture sources (incl.
Granblue Fantasy).

Source selection:
  --sources LIST          Comma-separated: games, anilist, anilist-anime,
                          anilist-manga, vndb, shikimori, all
  --all-sources           Enable all sources (games, anime, manga, vndb, shikimori)
  --games-only            Only sync games & pop-culture (incl. Granblue Fantasy)
  --anime-only            Only sync AniList Anime
  --manga-only            Only sync AniList Manga/Manhwa/Light Novels
  --vndb-only             Only sync VNDB visual novel characters
  --shikimori-only        Only sync Shikimori anime & manga full casts
  --manga / --no-manga    Toggle AniList Manga
  --vndb / --no-vndb      Toggle VNDB
  --shikimori / --no-shikimori  Toggle Shikimori

Depth, pagination & pacing:
  --all                   Full catalog walk across enabled sources (bypasses AniList
                          5,000-entry page cap via popularity_lesser windowing)
  --pages N               Max AniList Anime pages (50 media/page; default 20)
  --manga-pages N         Max AniList Manga pages (50 media/page; default 10)
  --deep-chars            Fetch extra character pages (>25/media) on popular AniList titles
  --no-deep-chars         Disable deep character pagination
  --deep-char-pages N     Extra 25-char pages per popular media (alias --max-char-pages)
  --deep-char-min-pop N   Min AniList media popularity for deep chars (default 15000)
  --vndb-pages N          Max VNDB cursor pages (100 chars/page; default 20)
  --vndb-min-votes N      Min primary VN vote count to import (default 15; 5 on --all)
  --vndb-after ID         Start VNDB cursor after character ID (e.g. c50000)
  --shikimori-pages N     Max Shikimori pages per anime/manga (50/page; default 10)
  --start-page N          Starting 1-indexed page (default 1)
  --resume                Resume from saved cursors in sync_state
  --delay-ms N            Override inter-request delay in ms (default: 2100 AniList)
  --vndb-delay-ms N       VNDB inter-request delay in ms (default: 1550)
  --shikimori-delay-ms N  Shikimori inter-request delay in ms (default: 900)
  -h, --help              Show this help and exit

Recipes:
  nooora sync                                            Quick balanced multi-source sync
  nooora sync --sources games                            Fast games + Granblue Fantasy (~5s)
  nooora sync --sources anilist,shikimori --deep-chars   Deep anime & manga casts
  nooora sync --all --resume                             Full 150k+ resumable catalog crawl"#
}

#[derive(Debug, Default, Clone)]
pub struct SyncSummary {
    pub pages_fetched: u32,
    pub manga_pages: u32,
    pub deep_char_pages: u32,
    pub vndb_pages: u32,
    pub shikimori_pages: u32,
    pub series_touched: usize,
    pub characters_upserted: usize,
    pub game_characters_upserted: usize,
    pub gbf_characters_upserted: usize,
    pub anilist_anime_upserted: usize,
    pub anilist_manga_upserted: usize,
    pub vndb_upserted: usize,
    pub shikimori_upserted: usize,
    pub pruned_unpictured: u64,
    pub skipped: usize,
}

pub async fn run_catalog_sync(
    pool: &PgPool,
    options: SyncOptions,
) -> Result<SyncSummary, BotError> {
    let http = build_sync_http()?;
    let mut summary = SyncSummary::default();
    let mut registry = SeriesRegistry::load(pool).await?;

    // Run games first (~5s) so a fresh database immediately has ~4,500+ pictured cards.
    if options.include_games {
        games::sync_games_and_pop_culture(pool, &http, &mut registry, &mut summary).await;
        summary.pruned_unpictured += prune_unpictured_cards(pool).await?;
    }

    // Run authoritative anime/manga sources before gap-filling sources so
    // SeriesRegistry locks canonical English titles & MAL links first.
    if options.include_anime {
        anilist::sync_anilist_media(
            pool,
            &http,
            &mut registry,
            &options,
            MediaKind::Anime,
            options.max_pages,
            &mut summary,
        )
        .await?;
    }

    if options.include_manga {
        anilist::sync_anilist_media(
            pool,
            &http,
            &mut registry,
            &options,
            MediaKind::Manga,
            options.manga_pages,
            &mut summary,
        )
        .await?;
    }

    if options.include_shikimori {
        if let Err(err) =
            shikimori::sync_shikimori(pool, &http, &mut registry, &options, &mut summary).await
        {
            tracing::warn!(error = %err, "Shikimori sync ended with error");
        }
    }

    if options.include_vndb {
        if let Err(err) = vndb::sync_vndb(pool, &http, &mut registry, &options, &mut summary).await {
            tracing::warn!(error = %err, "VNDB sync ended with error");
        }
    }

    summary.pruned_unpictured += prune_unpictured_cards(pool).await?;
    tracing::info!(
        pages = summary.pages_fetched,
        manga_pages = summary.manga_pages,
        deep_char_pages = summary.deep_char_pages,
        vndb_pages = summary.vndb_pages,
        shikimori_pages = summary.shikimori_pages,
        series = summary.series_touched,
        game_characters = summary.game_characters_upserted,
        gbf_characters = summary.gbf_characters_upserted,
        anilist_anime = summary.anilist_anime_upserted,
        anilist_manga = summary.anilist_manga_upserted,
        shikimori_characters = summary.shikimori_upserted,
        vndb_characters = summary.vndb_upserted,
        total_characters = summary.characters_upserted,
        pruned_unpictured = summary.pruned_unpictured,
        skipped = summary.skipped,
        "catalog sync finished"
    );
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(opts.delay_override);
        assert!(opts.include_games && opts.include_anime);

        let games = SyncOptions::parse_cli(&["--games-only".into()]).unwrap();
        assert!(games.include_games && !games.include_anime && !games.include_vndb);

        let all = SyncOptions::parse_cli(&["--all".into()]).unwrap();
        assert_eq!(all.max_pages, None);
        assert_eq!(all.manga_pages, None);
        assert_eq!(all.vndb_pages, None);
        assert_eq!(all.shikimori_pages, None);
        assert_eq!(all.deep_char_pages, 3);
        assert_eq!(all.vndb_min_votes, 5);
    }

    #[test]
    fn parses_extended_multi_source_cli_options() {
        let opts = SyncOptions::parse_cli(&[
            "--sources".into(),
            "anilist,vndb,shikimori".into(),
            "--manga-pages".into(),
            "35".into(),
            "--vndb-pages".into(),
            "40".into(),
            "--vndb-after".into(),
            "c5000".into(),
            "--shikimori-pages".into(),
            "15".into(),
            "--deep-chars".into(),
            "--max-char-pages".into(),
            "5".into(),
            "--resume".into(),
        ])
        .unwrap();
        assert!(!opts.include_games);
        assert!(opts.include_anime && opts.include_manga && opts.include_vndb && opts.include_shikimori);
        assert_eq!(opts.manga_pages, Some(35));
        assert_eq!(opts.vndb_pages, Some(40));
        assert_eq!(opts.vndb_after.as_deref(), Some("c5000"));
        assert_eq!(opts.shikimori_pages, Some(15));
        assert_eq!(opts.deep_char_pages, 5);
        assert!(opts.resume);

        let help = SyncOptions::parse_cli(&["--help".into()]).unwrap();
        assert!(help.show_help);

        assert!(SyncOptions::parse_cli(&["--sources".into(), "jikan".into()]).is_err());
        assert!(SyncOptions::parse_cli(&["--unknown-flag".into()]).is_err());
    }

    #[test]
    fn sync_anilist_command_defaults_to_anilist_anime_only() {
        let opts = SyncOptions::parse_cli_for_command("sync-anilist", &[]).unwrap();
        assert!(opts.include_anime);
        assert!(!opts.include_games);
        assert!(!opts.include_manga);
        assert!(!opts.include_vndb);
        assert!(!opts.include_shikimori);
    }

    #[test]
    fn cli_respects_all_with_explicit_pages_and_validates_bounds() {
        let after = SyncOptions::parse_cli(&["--all".into(), "--pages".into(), "5".into()]).unwrap();
        assert_eq!(after.max_pages, Some(5));
        assert_eq!(after.manga_pages, None);

        let before = SyncOptions::parse_cli(&["--pages".into(), "5".into(), "--all".into()]).unwrap();
        assert_eq!(before.max_pages, Some(5));
        assert_eq!(before.manga_pages, None);

        let shiki_no_manga =
            SyncOptions::parse_cli(&["--shikimori-only".into(), "--no-manga".into()]).unwrap();
        assert!(shiki_no_manga.include_shikimori);
        assert!(!shiki_no_manga.include_manga);
        assert!(shiki_no_manga.explicit_no_manga);

        let shiki_default = SyncOptions::parse_cli(&["--shikimori-only".into()]).unwrap();
        assert!(shiki_default.include_shikimori);
        assert!(!shiki_default.explicit_no_manga);

        let reenabled = SyncOptions::parse_cli(&[
            "--no-manga".into(),
            "--shikimori".into(),
            "--manga".into(),
        ])
        .unwrap();
        assert!(!reenabled.explicit_no_manga);
        assert!(reenabled.include_manga);

        assert!(SyncOptions::parse_cli(&["--vndb-min-votes".into(), "-5".into()]).is_err());
        assert!(SyncOptions::parse_cli(&["--deep-char-min-pop".into(), "-1".into()]).is_err());
        assert!(SyncOptions::parse_cli(&["--vndb-after".into(), "cabc".into()]).is_err());
        assert!(SyncOptions::parse_cli(&["--vndb-after".into(), "c0".into()]).is_err());
    }
}
