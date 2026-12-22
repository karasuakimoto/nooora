use poise::serenity_prelude::{ButtonStyle, CreateEmbedFooter};

use crate::db::guild::{self, GuildRow};
use crate::error::BotError;
use crate::ids::snowflake_i64;
use crate::models::{discord_rel, RarityTier};
use crate::state::{AppState, Context};
use crate::ui::{self, button, row};

/// Look up a series id and a slice of its roster.
#[poise::command(prefix_command, slash_command, rename = "series")]
pub async fn series(
    ctx: Context<'_>,
    #[description = "Series name or 6-character id"]
    #[rest]
    query: String,
) -> Result<(), BotError> {
    let trimmed = query.trim();
    let hits = guild::search_series(&ctx.data().db, trimmed).await?;
    if hits.is_empty() {
        ctx.send(
            poise::CreateReply::default().embed(ui::embed(
                "📚 No Series Found",
                format!("Nothing in the catalog matched `{trimmed}`."),
            )),
        )
        .await?;
        return Ok(());
    }
    let mut blocks = Vec::new();
    for hit in hits.iter().take(5) {
        let roster = guild::roster(&ctx.data().db, &hit.series_id).await?;
        let names = if roster.is_empty() {
            "_no characters cataloged_".to_string()
        } else {
            roster
                .iter()
                .take(8)
                .map(|entry| {
                    let tier = RarityTier::parse(&entry.rarity_tier);
                    format!("{} {}", ui::rarity_icon(tier), entry.character_name)
                })
                .collect::<Vec<_>>()
                .join("  ·  ")
        };
        let pct = (hit.score.clamp(0.0, 1.0) * 100.0).round() as i32;
        blocks.push(format!(
            "**{}** `{}` • **{}%** match\n{names}",
            hit.series_name, hit.series_id, pct
        ));
    }
    let embed = ui::embed(
        format!("📚 Series Index • {}", ui::trunc(trimmed, 48)),
        blocks.join("\n\n"),
    )
    .footer(CreateEmbedFooter::new(
        "Tip: Server admins can link & boost a series with /admin series set <id>",
    ));
    ctx.send(poise::CreateReply::default().embed(embed)).await?;
    Ok(())
}

/// Server controls. Discord requires a subcommand, so `/admin panel` opens the buttons.
#[poise::command(
    prefix_command,
    slash_command,
    rename = "admin",
    subcommands("panel", "series_group"),
    required_permissions = "MANAGE_GUILD",
    guild_only
)]
pub async fn admin(ctx: Context<'_>) -> Result<(), BotError> {
    render_panel(ctx).await
}

/// Open the series linking buttons.
#[poise::command(
    prefix_command,
    slash_command,
    rename = "panel",
    required_permissions = "MANAGE_GUILD",
    guild_only
)]
pub async fn panel(ctx: Context<'_>) -> Result<(), BotError> {
    render_panel(ctx).await
}

async fn render_panel(ctx: Context<'_>) -> Result<(), BotError> {
    let owner = snowflake_i64(ctx.author().id.get())?;
    let guild_id = require_guild(ctx)?;
    let current = describe(ctx.data(), guild_id).await?;
    ctx.send(
        poise::CreateReply::default()
            .embed(ui::embed("🛡️ Server Sanctuary Admin", current))
            .components(vec![row(vec![
                button(
                    format!("admin:{owner}:series"),
                    "Link Series",
                    ButtonStyle::Primary,
                ),
                button(
                    format!("admin:{owner}:show"),
                    "Refresh Status",
                    ButtonStyle::Secondary,
                ),
            ])]),
    )
    .await?;
    Ok(())
}

/// Series linking commands.
#[poise::command(
    prefix_command,
    slash_command,
    rename = "series",
    subcommands("set_series", "show_series"),
    required_permissions = "MANAGE_GUILD",
    guild_only
)]
pub async fn series_group(ctx: Context<'_>) -> Result<(), BotError> {
    render_show(ctx).await
}

/// Set the server-linked series. Enforces the 6-day cooldown.
#[poise::command(
    prefix_command,
    slash_command,
    rename = "set",
    required_permissions = "MANAGE_GUILD",
    guild_only
)]
pub async fn set_series(
    ctx: Context<'_>,
    #[description = "6-character series id"] series_id: Option<String>,
) -> Result<(), BotError> {
    let Some(series_id) = series_id else {
        let owner = snowflake_i64(ctx.author().id.get())?;
        ctx.send(
            poise::CreateReply::default()
                .embed(ui::embed(
                    "🔗 Link a Server Series",
                    "Pass a 6-character series ID (look one up with `/series`), or press the button below.",
                ))
                .components(vec![row(vec![button(
                    format!("admin:{owner}:set"),
                    "Enter Series ID",
                    ButtonStyle::Primary,
                )])]),
        )
        .await?;
        return Ok(());
    };
    let guild_id = require_guild(ctx)?;
    let saved = guild::set_series(
        &ctx.data().db,
        guild_id,
        &series_id,
        ctx.data().config.series_boost,
        chrono::Duration::seconds(ctx.data().config.series_change_cooldown.as_secs() as i64),
    )
    .await?;
    ctx.send(poise::CreateReply::default().embed(settings_embed(&saved)))
        .await?;
    Ok(())
}

/// Show the server-linked series and the next time it can change.
#[poise::command(
    prefix_command,
    slash_command,
    rename = "show",
    required_permissions = "MANAGE_GUILD",
    guild_only
)]
pub async fn show_series(ctx: Context<'_>) -> Result<(), BotError> {
    render_show(ctx).await
}

async fn render_show(ctx: Context<'_>) -> Result<(), BotError> {
    let guild_id = require_guild(ctx)?;
    ctx.send(
        poise::CreateReply::default().embed(ui::embed(
            "🔗 Linked Server Series",
            describe(ctx.data(), guild_id).await?,
        )),
    )
    .await?;
    Ok(())
}

pub async fn describe(state: &AppState, guild_id: i64) -> Result<String, BotError> {
    match guild::settings(&state.db, guild_id).await? {
        None => Ok(
            "This server has no linked series yet.\nLink one with `/admin series set <id>` to boost its drop rate!"
                .into(),
        ),
        Some(row) => Ok(settings_text(&row, state)),
    }
}

pub fn settings_embed(row: &GuildRow) -> poise::serenity_prelude::CreateEmbed {
    ui::embed_colored(
        "✨ Server Series Linked",
        format!(
            "Now boosting **{}** (`{}`) at **{:.1}x** drop weight!",
            row.series_name.as_deref().unwrap_or("Linked Series"),
            row.linked_series_id.as_deref().unwrap_or("-"),
            row.series_boost
        ),
        0x10B9_81,
    )
}

fn settings_text(row: &GuildRow, state: &AppState) -> String {
    let ready = row.last_series_change_at.map(|changed| {
        changed + chrono::Duration::seconds(state.config.series_change_cooldown.as_secs() as i64)
    });
    let cooldown = match ready {
        Some(at) if chrono::Utc::now() < at => format!("⏳ Next change allowed {}.", discord_rel(at)),
        Some(_) => "✅ Cooldown elapsed — ready to change anytime.".into(),
        None => "✅ Ready to link a series.".into(),
    };
    format!(
        "**Guild:** `{}`\n**Linked Series:** **{}** (`{}`)\n**Drop Boost:** **{:.1}x**\n{cooldown}",
        row.guild_id,
        row.series_name.as_deref().unwrap_or("None"),
        row.linked_series_id.as_deref().unwrap_or("none"),
        row.series_boost
    )
}

pub fn require_guild(ctx: Context<'_>) -> Result<i64, BotError> {
    let guild = ctx
        .guild_id()
        .ok_or_else(|| BotError::user_message("use this command in a server"))?;
    snowflake_i64(guild.get())
}
