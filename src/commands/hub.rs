use chrono::{Days, Utc};
use poise::serenity_prelude::{ButtonStyle, CreateActionRow, CreateEmbed, User};

use crate::db::{cards, cup, users};
use crate::error::{BotError, EMBED_COLOR};
use crate::ids::snowflake_i64;
use crate::models::{discord_rel, RarityTier};
use crate::state::{AppState, Context};
use crate::ui::{self, button, link_button, row};

/// Open the Nooora Grand Sanctuary hub.
#[poise::command(prefix_command, slash_command, rename = "nooora", aliases("k"))]
pub async fn nooora(ctx: Context<'_>) -> Result<(), BotError> {
    let owner = snowflake_i64(ctx.author().id.get())?;
    let view = home_view(ctx.data(), owner).await?;
    ctx.send(view.into_reply()).await?;
    Ok(())
}

/// View your fantasy collector profile, or inspect another player.
#[poise::command(prefix_command, slash_command, rename = "profile", aliases("p", "me"))]
pub async fn profile(
    ctx: Context<'_>,
    #[description = "Collector to inspect (defaults to you)"] user: Option<User>,
) -> Result<(), BotError> {
    let viewer = snowflake_i64(ctx.author().id.get())?;
    let target_user = user.as_ref().unwrap_or_else(|| ctx.author());
    let target = snowflake_i64(target_user.id.get())?;
    let view = profile_view(
        ctx.data(),
        viewer,
        target,
        Some(&target_user.name),
        target_user.avatar_url(),
    )
    .await?;
    ctx.send(view.into_reply()).await?;
    Ok(())
}

/// Open the interactive Arcane Grimoire command guide.
#[poise::command(prefix_command, slash_command, rename = "help")]
pub async fn help(ctx: Context<'_>) -> Result<(), BotError> {
    let owner = snowflake_i64(ctx.author().id.get())?;
    ctx.send(help_view(owner, "collect").into_reply()).await?;
    Ok(())
}

pub async fn home_view(state: &AppState, owner: i64) -> Result<ui::View, BotError> {
    let user = users::ensure_user(&state.db, owner).await?;
    let counts = cards::rarity_breakdown(&state.db, owner).await?;
    let now = Utc::now();
    let (drops, grabs) = users::view_charges(
        &user,
        now,
        state.config.drop_max,
        state.config.grab_max,
        state.config.drop_regen,
        state.config.grab_regen,
    );

    let daily_ready = user
        .last_daily_claim
        .is_none_or(|day| day < now.date_naive());
    let daily_tag = if daily_ready {
        format!("🎁 Daily Ready (+{})", ui::format_gold(state.config.daily_gold))
    } else {
        "✅ Daily Claimed".to_string()
    };

    let gate = state.config.trade_gate;
    let gate_banner = if user.total_drops >= gate {
        "🔓 **Trade Gate Unlocked** • Market, Trade & Gift desks are open.".to_string()
    } else {
        let bar = ui::progress_bar(user.total_drops as i64, gate as i64, 10);
        format!(
            "🔒 **Trade Gate:** `{bar}` **{}/{}** drops to unlock Market, Trade & Gift.",
            user.total_drops, gate
        )
    };

    let drop_line = format_charge_short(drops.charges, state.config.drop_max, drops.next_regen_at);
    let grab_line = format_charge_short(grabs.charges, state.config.grab_max, grabs.next_regen_at);

    let description = format!(
        "Welcome back, <@{owner}>. Summon anime, manga & game cards, customize frames, and duel in the Cup.\n{gate_banner}"
    );

    let embed = ui::embed("✦ Nooora • Grand Sanctuary", description)
        .field(
            "💰 Treasury",
            format!("**{}** Gold\n{daily_tag}", ui::format_gold(user.gold)),
            true,
        )
        .field(
            "🃏 Collection",
            format!(
                "**{}** cards\n**{}** total drops",
                ui::format_gold(counts.total),
                ui::format_gold(user.total_drops as i64)
            ),
            true,
        )
        .field(
            "⚡ Charges",
            format!("Drop: {drop_line}\nGrab: {grab_line}"),
            true,
        )
        .field(
            "🧭 Quick Desks",
            "`fd` `/drop` Summon 3 cards • `fc` `/cards` Vault & albums • `fi` `/inspect` Customize\n\
             `fs` `/search` Preview catalog • `fdaily` `/daily` Stipend • `fhelp` `/help` Grimoire",
            false,
        );

    Ok(ui::View::new(embed).components(hub_rows(owner, &state.config.portal_url)))
}

pub fn hub_rows(owner: i64, portal: &str) -> Vec<CreateActionRow> {
    let mut rows = vec![
        row(vec![
            button(format!("hub:{owner}:me"), "Profile", ButtonStyle::Primary),
            button(format!("hub:{owner}:drop"), "Drop", ButtonStyle::Success),
            button(format!("hub:{owner}:cards"), "Cards", ButtonStyle::Secondary),
            button(format!("hub:{owner}:search"), "Search", ButtonStyle::Secondary),
            button(format!("hub:{owner}:quests"), "Quests", ButtonStyle::Secondary),
        ]),
        row(vec![
            button(format!("hub:{owner}:market"), "Market", ButtonStyle::Secondary),
            button(format!("hub:{owner}:cup"), "Cup", ButtonStyle::Secondary),
            button(format!("hub:{owner}:event"), "Event", ButtonStyle::Secondary),
            button(format!("hub:{owner}:leaders"), "Leaders", ButtonStyle::Secondary),
            button(format!("hub:{owner}:help"), "Help", ButtonStyle::Secondary),
        ]),
    ];
    let trimmed = portal.trim();
    if !trimmed.is_empty()
        && trimmed != "https://nooora.example"
        && (trimmed.starts_with("https://") || trimmed.starts_with("http://"))
    {
        rows.push(row(vec![link_button(trimmed, "Portal")]));
    }
    rows
}

pub async fn profile_view(
    state: &AppState,
    viewer: i64,
    target: i64,
    target_name: Option<&str>,
    avatar_url: Option<String>,
) -> Result<ui::View, BotError> {
    let user = users::ensure_user(&state.db, target).await?;
    let cup_stats = cup::stats(&state.db, target).await?;
    let counts = cards::rarity_breakdown(&state.db, target).await?;
    let now = Utc::now();
    let (drops, grabs) = users::view_charges(
        &user,
        now,
        state.config.drop_max,
        state.config.grab_max,
        state.config.drop_regen,
        state.config.grab_regen,
    );

    let accent = highest_owned_color(&counts);
    let title = match target_name {
        Some(name) => format!("✦ {name}'s Collector Profile"),
        None => "✦ Collector Profile".to_string(),
    };

    let drop_line = format_charge_bar(drops.charges, state.config.drop_max, drops.next_regen_at);
    let grab_line = format_charge_bar(grabs.charges, state.config.grab_max, grabs.next_regen_at);

    let gate = state.config.trade_gate;
    let gate_bar = ui::progress_bar(user.total_drops as i64, gate as i64, 10);
    let gate_text = if user.total_drops >= gate {
        format!("🔓 `{gate_bar}` **{}/{}** (Unlocked)", user.total_drops, gate)
    } else {
        format!("🔒 `{gate_bar}` **{}/{}** drops", user.total_drops, gate)
    };

    let daily_text = if user
        .last_daily_claim
        .is_some_and(|day| day >= now.date_naive())
    {
        format!("✅ Claimed • resets {}", discord_rel(next_utc_midnight(now)))
    } else {
        format!(
            "🎁 **Ready!** (+{} Gold)",
            ui::format_gold(state.config.daily_gold)
        )
    };

    let breakdown = format!(
        "♛ Event: **{}**  •  ◈ 3D: **{}**  •  ★ Shiny: **{}**\n\
         ❖ Rare: **{}**  •  ✦ Standard: **{}**",
        ui::format_gold(counts.event),
        ui::format_gold(counts.three_d),
        ui::format_gold(counts.shiny),
        ui::format_gold(counts.rare),
        ui::format_gold(counts.standard),
    );

    let mut embed = ui::embed_colored(title, format!("Collector <@{target}>"), accent)
        .field(
            "💰 Gold",
            format!("**{}** Gold", ui::format_gold(user.gold)),
            true,
        )
        .field(
            "🎴 Total Drops",
            format!("**{}**", ui::format_gold(user.total_drops as i64)),
            true,
        )
        .field(
            "🏆 Nooora Cup",
            format!(
                "**{}** Rating\n{}W / {}L",
                cup_stats.rating, cup_stats.wins, cup_stats.losses
            ),
            true,
        )
        .field(
            "⚡ Arcane Charges",
            format!("**Drop:** {drop_line}\n**Grab:** {grab_line}"),
            false,
        )
        .field(
            "🚪 Trade Gate & Daily",
            format!("**Economy:** {gate_text}\n**Daily Tribute:** {daily_text}"),
            false,
        )
        .field(
            format!(
                "🃏 Collection Breakdown ({} total)",
                ui::format_gold(counts.total)
            ),
            breakdown,
            false,
        );

    if let Some(url) = avatar_url {
        embed = embed.thumbnail(url);
    }

    let components = if viewer == target {
        vec![row(vec![
            button(format!("hub:{viewer}:cards"), "Cards", ButtonStyle::Primary),
            button(format!("hub:{viewer}:quests"), "Quests", ButtonStyle::Secondary),
            button(format!("hub:{viewer}:daily"), "Daily", ButtonStyle::Success),
            button(format!("hub:{viewer}:cup"), "Cup", ButtonStyle::Secondary),
            button(format!("hub:{viewer}:home"), "Menu", ButtonStyle::Secondary),
        ])]
    } else {
        Vec::new()
    };

    Ok(ui::View::new(embed).components(components))
}

pub async fn profile_embed(ctx: Context<'_>) -> Result<CreateEmbed, BotError> {
    let state = ctx.data();
    let user_id = snowflake_i64(ctx.author().id.get())?;
    let user = users::ensure_user(&state.db, user_id).await?;
    let now = Utc::now();
    let (drops, grabs) = users::view_charges(
        &user,
        now,
        state.config.drop_max,
        state.config.grab_max,
        state.config.drop_regen,
        state.config.grab_regen,
    );

    let drop_line = format_charge_bar(drops.charges, state.config.drop_max, drops.next_regen_at);
    let grab_line = format_charge_bar(grabs.charges, state.config.grab_max, grabs.next_regen_at);

    let gate = state.config.trade_gate;
    let gate_line = if user.total_drops >= gate {
        "🔓 Economy Unlocked".to_string()
    } else {
        let bar = ui::progress_bar(user.total_drops as i64, gate as i64, 10);
        format!("🔒 Economy Gate: `{bar}` **{}/{}** drops", user.total_drops, gate)
    };

    let daily_line = if user
        .last_daily_claim
        .is_some_and(|day| day >= now.date_naive())
    {
        format!("✅ Claimed • resets {}", discord_rel(next_utc_midnight(now)))
    } else {
        format!(
            "🎁 Ready (+{} Gold via `/daily`)",
            ui::format_gold(state.config.daily_gold)
        )
    };

    Ok(ui::embed(format!("⏳ {}'s Cooldowns", ctx.author().name), gate_line)
        .field(
            "💰 Gold",
            format!("**{}**", ui::format_gold(user.gold)),
            true,
        )
        .field(
            "🎴 Total Drops",
            format!("**{}**", ui::format_gold(user.total_drops as i64)),
            true,
        )
        .field("⚡ Drop Charges", drop_line, false)
        .field("🖐️ Grab Charges", grab_line, false)
        .field("☀️ Daily Tribute", daily_line, false))
}

pub fn help_view(owner: i64, category: &str) -> ui::View {
    let cat = match category {
        "economy" | "custom" | "arena" | "admin" => category,
        _ => "collect",
    };

    let (title, body) = match cat {
        "economy" => (
            "📖 Arcane Grimoire • Economy & Quests",
            "**Daily & Quests**\n\
             • `/daily` (`fdaily`) — Claim your daily Gold stipend (resets `00:00 UTC`).\n\
             • `/quest` (`fquest`) — Track daily, weekly & monthly quests and roll cosmetic boxes.\n\n\
             **Trading & Market** *(Unlocks at the Trade Gate drop threshold)*\n\
             • `/market` (`fmarket`) — Browse, list, and purchase cards & cosmetics for Gold.\n\
             • `/trade <@user>` (`ftrade`) — Open an atomic two-phase lock & confirm trade.\n\
             • `/gift <@user> <uids>` (`fg`, `fgift`) — Send up to 15 cards to another collector.",
        ),
        "custom" => (
            "📖 Arcane Grimoire • Card Customization",
            "**Live Cosmetics Studio**\n\
             • Inspect any card you own with `/inspect <uid>` (`fi <uid>`) to open its studio.\n\
             • **Quick-Equip Dropdown:** Toggle up to 25 owned cosmetics (`✓` marks equipped items) and watch your card re-render instantly!\n\
             • **Custom Text Style:** Press **Text** to set a hex color & outline (`#ffcc00 black`, `white`, or `none`).\n\
             • **Clear All:** Strip all cosmetics back to factory finish in one click.\n\n\
             **Collector Albums**\n\
             • Inside `/cards` (`fc`), create named albums and organize up to 25 prized cards per binder.",
        ),
        "arena" => (
            "📖 Arcane Grimoire • Arena & Seasonal Events",
            "**Nooora Cup**\n\
             • `/cup` (`fcup`) — Enter matchmaking! Your top 3 highest-rarity cards power your deck.\n\
             • Win matches to climb Rating and complete weekly Cup quests.\n\n\
             **Events & Hall of Fame**\n\
             • `/event` (`fevent`) — Check live seasonal series drop boosts and claim bonus Gold.\n\
             • `/leaderboard [cup|cards|gold]` (`flb`, `ftop`) — View global rankings across Cup Rating, Collection Power, and Treasury Gold.",
        ),
        "admin" => (
            "📖 Arcane Grimoire • Series & Server Admin",
            "**Catalog Lookup**\n\
             • `/series <query>` (`fseries`) — Find 6-character series IDs and inspect character rosters.\n\n\
             **Server Sanctuary Boosts** *(Requires `Manage Server`)*\n\
             • `/admin panel` (`fadmin`) — Open interactive server series-linking controls.\n\
             • `/admin series set <series_id>` — Boost a series's drop rate across your server.\n\
             • `/admin series show` — Check the active series link and change cooldown.",
        ),
        _ => (
            "📖 Arcane Grimoire • Collecting & Drops",
            "**Core Commands** *(Every slash command also supports `f<alias>` or `@Nooora`)*\n\
             • `/nooora` (`fk`) — Open the Grand Sanctuary interactive hub.\n\
             • `/drop` (`fd`) — Summon 3 cards to the channel (animated GIF on jackpots!).\n\
             • `/cooldown` (`fcd`) — Check Drop & Grab charge timers and Daily status.\n\
             • `/profile [user]` (`fp`, `fme`) — View stats, Trade Gate bar & rarity breakdown.\n\
             • `/cards [uid]` (`fc`) — Browse your vault with sort modes & rarity filters.\n\
             • `/inspect <uid>` (`fi`, `fview`) — Render a card (Rare+ animate as smooth GIFs!).\n\
             • `/search <query>` (`fs`) — Search characters & preview any card frame live.\n\n\
             **Rarity Tiers**\n\
             `✦ Standard`  •  `❖ Rare`  •  `★ Shiny`  •  `◈ 3D`  •  `♛ Event`",
        ),
    };

    let tab_style = |target: &str| {
        if cat == target {
            ButtonStyle::Primary
        } else {
            ButtonStyle::Secondary
        }
    };

    let tabs = row(vec![
        button(format!("help:{owner}:collect"), "Collecting", tab_style("collect")),
        button(format!("help:{owner}:economy"), "Economy", tab_style("economy")),
        button(format!("help:{owner}:custom"), "Customization", tab_style("custom")),
        button(format!("help:{owner}:arena"), "Arena & Events", tab_style("arena")),
        button(format!("help:{owner}:admin"), "Admin", tab_style("admin")),
    ]);

    ui::View::new(ui::embed(title, body)).components(vec![tabs, back_row(owner)])
}

pub fn back_row(owner: i64) -> CreateActionRow {
    row(vec![button(
        format!("hub:{owner}:home"),
        "Menu",
        ButtonStyle::Secondary,
    )])
}

fn highest_owned_color(counts: &cards::RarityCounts) -> u32 {
    if counts.event > 0 {
        ui::rarity_color_u32(RarityTier::Event)
    } else if counts.three_d > 0 {
        ui::rarity_color_u32(RarityTier::ThreeD)
    } else if counts.shiny > 0 {
        ui::rarity_color_u32(RarityTier::Shiny)
    } else if counts.rare > 0 {
        ui::rarity_color_u32(RarityTier::Rare)
    } else {
        EMBED_COLOR
    }
}

fn format_charge_short(
    have: i32,
    max: i32,
    next_regen: Option<chrono::DateTime<Utc>>,
) -> String {
    match next_regen {
        Some(at) if have < max => format!("**{have}/{max}** ({})", discord_rel(at)),
        _ => format!("**{have}/{max}** (Full)"),
    }
}

fn format_charge_bar(
    have: i32,
    max: i32,
    next_regen: Option<chrono::DateTime<Utc>>,
) -> String {
    let bar = ui::progress_bar(have as i64, max as i64, max.clamp(1, 10) as usize);
    match next_regen {
        Some(at) if have < max => format!("`{bar}` **{have}/{max}** • next {}", discord_rel(at)),
        _ => format!("`{bar}` **{have}/{max}** • Full"),
    }
}

fn next_utc_midnight(now: chrono::DateTime<Utc>) -> chrono::DateTime<Utc> {
    let tomorrow = now
        .date_naive()
        .checked_add_days(Days::new(1))
        .unwrap_or_else(|| now.date_naive());
    tomorrow
        .and_hms_opt(0, 0, 0)
        .expect("00:00:00 is always valid")
        .and_utc()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hub_rows_respect_discord_limits_and_optional_portal() {
        let default_rows = hub_rows(123, "https://nooora.example");
        assert_eq!(default_rows.len(), 2);

        let empty_rows = hub_rows(123, "");
        assert_eq!(empty_rows.len(), 2);

        let custom_rows = hub_rows(123, "https://nooora.gg");
        assert_eq!(custom_rows.len(), 3);
        assert!(custom_rows.len() <= 5);
    }

    #[test]
    fn help_view_builds_all_categories() {
        for cat in ["collect", "economy", "custom", "arena", "admin", "unknown"] {
            let view = help_view(42, cat);
            assert_eq!(view.components.len(), 2);
        }
    }
}
