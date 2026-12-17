mod commands;
mod components;
mod config;
mod db;
mod engine;
mod error;
mod ids;
mod images;
mod models;
mod prefix;
mod state;
mod sync;
mod ui;

use std::time::Duration;

use poise::serenity_prelude as serenity;
use state::AppState;

use crate::error::BotError;

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("nooora=info,serenity=warn")),
        )
        .init();

    if let Err(err) = run().await {
        tracing::error!(error = %err, "nooora stopped");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), BotError> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if matches!(args.first().map(String::as_str), Some("sync" | "sync-anilist")) {
        return run_sync_cli(&args[1..]).await;
    }

    let config = config::Config::from_env()?;
    let state = AppState::connect(config).await?;
    sqlx::migrate!("./migrations")
        .run(&state.db)
        .await
        .map_err(|err| BotError::user_message(format!("migration failed: {err}")))?;
    log_catalog(&state).await?;

    let mut background_sync = None;
    let with_art: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM card_templates WHERE base_image_url IS NOT NULL AND base_image_url <> ''",
    )
    .fetch_one(&state.db)
    .await?;
    let pages = if state.config.sync_pages > 0 {
        state.config.sync_pages
    } else if with_art < 100 {
        20
    } else {
        0
    };
    if pages > 0 {
        let anilist_synced: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM card_templates WHERE anilist_character_id IS NOT NULL AND base_image_url IS NOT NULL",
        )
        .fetch_one(&state.db)
        .await?;
        let gacha_series_count: i64 = sqlx::query_scalar(
            r#"
            SELECT COUNT(*) FROM series
            WHERE series_name IN (
                'Genshin Impact',
                'Honkai: Star Rail',
                'Zenless Zone Zero',
                'Wuthering Waves',
                'Blue Archive',
                'Fate/Grand Order',
                'Arknights',
                'Azur Lane',
                'League of Legends'
            )
            "#,
        )
        .fetch_one(&state.db)
        .await?;
        let target = (pages as i64) * 300;
        let need_games = gacha_series_count < 9;
        let need_anime = anilist_synced < target;
        if need_games || need_anime {
            let db = state.db.clone();
            background_sync = Some(tokio::spawn(async move {
                let opts = sync::SyncOptions {
                    start_page: 1,
                    max_pages: Some(pages),
                    delay_ms: 850,
                    include_games: need_games,
                    include_anime: need_anime,
                };
                if let Err(err) = sync::run_catalog_sync(&db, opts).await {
                    tracing::warn!(error = %err, "background catalog sync stopped");
                }
            }));
        }
    }

    let setup_state = state.clone();
    let dev_guild = state.config.dev_guild_id;
    let register_global = state.config.register_global;
    let token = state.config.discord_token.clone();

    let framework = poise::Framework::builder()
        .options(poise::FrameworkOptions {
            commands: commands::all(),
            on_error: |error| Box::pin(on_error(error)),
            command_check: Some(|ctx| {
                Box::pin(async move { commands::rate_check(ctx).await })
            }),
            event_handler: |ctx, event| Box::pin(on_event(ctx, event)),
            prefix_options: poise::PrefixFrameworkOptions {
                prefix: None,
                mention_as_prefix: false,
                case_insensitive_commands: true,
                stripped_dynamic_prefix: Some(prefix::strip),
                ..Default::default()
            },
            ..Default::default()
        })
        .setup(move |ctx, ready, framework| {
            let state = setup_state.clone();
            Box::pin(async move {
                state.set_bot_id(ready.user.id.get());
                tracing::info!(user = %ready.user.name, id = %ready.user.id, "logged in");
                if let Some(guild_id) = dev_guild {
                    poise::builtins::register_in_guild(
                        ctx,
                        &framework.options().commands,
                        serenity::GuildId::new(guild_id),
                    )
                    .await?;
                    tracing::info!(guild_id, "registered guild slash commands");
                }
                if register_global {
                    poise::builtins::register_globally(ctx, &framework.options().commands).await?;
                    tracing::info!("registered global slash commands");
                }
                Ok(state)
            })
        })
        .build();

    let intents = serenity::GatewayIntents::GUILDS
        | serenity::GatewayIntents::GUILD_MESSAGES
        | serenity::GatewayIntents::MESSAGE_CONTENT;
    let mut client = serenity::ClientBuilder::new(token, intents)
        .framework(framework)
        .await?;
    let manager = client.shard_manager.clone();
    let prune_pool = state.db.clone();
    let pruner = tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(60 * 60));
        interval.tick().await;
        loop {
            interval.tick().await;
            match db::drops::prune_expired(&prune_pool).await {
                Ok(removed) if removed > 0 => {
                    tracing::info!(removed, "pruned expired drops");
                }
                Ok(_) => {}
                Err(err) => {
                    tracing::warn!(error = %err, "failed to prune expired drops");
                }
            }
        }
    });
    tokio::spawn(async move {
        shutdown_signal().await;
        tracing::info!("shutdown signal received");
        pruner.abort();
        if let Some(handle) = background_sync {
            handle.abort();
        }
        manager.shutdown_all().await;
    });
    client.start().await?;
    Ok(())
}

async fn run_sync_cli(args: &[String]) -> Result<(), BotError> {
    let options = sync::SyncOptions::parse_cli(args)?;
    let database_url = config::Config::database_url_from_env()?;
    let db = sqlx::postgres::PgPoolOptions::new()
        .max_connections(5)
        .connect(&database_url)
        .await?;
    sqlx::migrate!("./migrations")
        .run(&db)
        .await
        .map_err(|err| BotError::user_message(format!("migration failed: {err}")))?;
    let summary = sync::run_catalog_sync(&db, options).await?;
    tracing::info!(
        pages = summary.pages_fetched,
        series = summary.series_touched,
        game_characters = summary.game_characters_upserted,
        characters = summary.characters_upserted,
        pruned_unpictured = summary.pruned_unpictured,
        skipped = summary.skipped,
        "sync complete"
    );
    Ok(())
}

async fn log_catalog(state: &AppState) -> Result<(), BotError> {
    let templates: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM card_templates")
        .fetch_one(&state.db)
        .await?;
    let with_art: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM card_templates WHERE base_image_url IS NOT NULL",
    )
    .fetch_one(&state.db)
    .await?;
    let series: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM series")
        .fetch_one(&state.db)
        .await?;
    let cosmetics: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM cosmetics")
        .fetch_one(&state.db)
        .await?;
    tracing::info!(templates, with_art, series, cosmetics, "catalog ready");
    if with_art == 0 {
        tracing::info!(
            "tip: run `nooora sync --all` (or `--pages 20`) or set NOOORA_SYNC_PAGES to import AniList anime characters and artwork"
        );
    }
    if cosmetics < 12_000 {
        tracing::warn!("cosmetics registry is below the 12,000 target");
    }
    Ok(())
}

fn on_event<'a>(
    ctx: poise::FrameworkContext<'a, AppState, BotError>,
    event: &'a serenity::FullEvent,
) -> poise::BoxFuture<'a, Result<(), BotError>> {
    Box::pin(async move {
        if let serenity::FullEvent::InteractionCreate { interaction } = event {
            if let Err(err) = components::on_interaction(ctx, interaction).await {
                tracing::error!(error = %err, "interaction handler failed");
            }
        }
        Ok(())
    })
}

fn on_error(error: poise::FrameworkError<'_, AppState, BotError>) -> poise::BoxFuture<'_, ()> {
    Box::pin(async move {
        match error {
            poise::FrameworkError::Command { error, ctx, .. } => {
                let embed = if error.is_user_facing() {
                    error.user_embed()
                } else {
                    BotError::user_message("That command failed. The details are in the bot log.").user_embed()
                };
                if !error.is_user_facing() {
                    tracing::error!(error = %error, "command failed");
                }
                let _ = ctx.send(poise::CreateReply::default().embed(embed)).await;
            }
            poise::FrameworkError::CommandCheckFailed { error, ctx, .. } => {
                if let Some(error) = error {
                    let _ = ctx
                        .send(poise::CreateReply::default().embed(error.user_embed()))
                        .await;
                }
            }
            other => {
                tracing::warn!("framework error");
                let _ = other;
            }
        }
    })
}

async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
    let _ = Duration::from_millis(1);
}
