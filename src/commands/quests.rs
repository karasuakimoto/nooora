use chrono::{Days, Utc};
use poise::serenity_prelude::ButtonStyle;

use crate::db::quests::{self, QuestView};
use crate::db::users;
use crate::error::BotError;
use crate::ids::snowflake_i64;
use crate::models::{discord_rel, RarityTier};
use crate::state::{AppState, Context};
use crate::ui::{self, button, chunk_buttons, row};

/// Daily Gold, quest progress, and cosmetic boxes.
#[poise::command(prefix_command, slash_command, rename = "quest")]
pub async fn quest(ctx: Context<'_>) -> Result<(), BotError> {
    let owner = snowflake_i64(ctx.author().id.get())?;
    let reply = board_reply(ctx.data(), owner).await?;
    ctx.send(reply.into_reply()).await?;
    Ok(())
}

/// Claim your daily Gold stipend (resets at 00:00 UTC).
#[poise::command(prefix_command, slash_command, rename = "daily")]
pub async fn daily(ctx: Context<'_>) -> Result<(), BotError> {
    let owner = snowflake_i64(ctx.author().id.get())?;
    let view = daily_view(ctx.data(), owner).await?;
    ctx.send(view.into_reply()).await?;
    Ok(())
}

pub async fn daily_view(state: &AppState, owner: i64) -> Result<ui::View, BotError> {
    let user = users::ensure_user(&state.db, owner).await?;
    let now = Utc::now();
    let next_reset = next_utc_midnight(now);
    let bonus = state.config.daily_gold;

    let embed = if user
        .last_daily_claim
        .is_some_and(|day| day >= now.date_naive())
    {
        ui::embed_colored(
            "⏳ Daily Tribute Already Claimed",
            format!(
                "You have already collected today's stipend.\n\n\
                 **Current Balance:** **{}** Gold\n\
                 **Next Reset:** {} (`00:00 UTC`)",
                ui::format_gold(user.gold),
                discord_rel(next_reset),
            ),
            0xF59E_0B,
        )
    } else {
        match quests::claim_daily(&state.db, owner, bonus).await {
            Ok(balance) => ui::embed_colored(
                "☀️ Daily Tribute Claimed!",
                format!(
                    "The Sanctuary treasury grants your daily blessing!\n\n\
                     **Gold Added:** **+{}** Gold\n\
                     **New Balance:** **{}** Gold\n\
                     **Next Reset:** {} (`00:00 UTC`)",
                    ui::format_gold(bonus),
                    ui::format_gold(balance),
                    discord_rel(next_reset),
                ),
                0xF5B7_31,
            ),
            Err(BotError::User(_)) => {
                let refreshed = users::ensure_user(&state.db, owner).await?;
                ui::embed_colored(
                    "⏳ Daily Tribute Already Claimed",
                    format!(
                        "You have already collected today's stipend.\n\n\
                         **Current Balance:** **{}** Gold\n\
                         **Next Reset:** {} (`00:00 UTC`)",
                        ui::format_gold(refreshed.gold),
                        discord_rel(next_reset),
                    ),
                    0xF59E_0B,
                )
            }
            Err(err) => return Err(err),
        }
    };

    let actions = row(vec![
        button(format!("hub:{owner}:quests"), "Quests", ButtonStyle::Primary),
        button(format!("hub:{owner}:home"), "Menu", ButtonStyle::Secondary),
    ]);
    Ok(ui::View::new(embed).components(vec![actions]))
}

pub async fn board_reply(state: &AppState, owner: i64) -> Result<ui::View, BotError> {
    let user = users::ensure_user(&state.db, owner).await?;
    let quests = quests::board(&state.db, owner).await?;
    let now = Utc::now();
    let daily_claimed = user
        .last_daily_claim
        .is_some_and(|day| day >= now.date_naive());

    let daily_header = if daily_claimed {
        format!(
            "☀️ **Daily Stipend:** ✅ Claimed • resets {}  |  💰 **Balance:** **{}** Gold",
            discord_rel(next_utc_midnight(now)),
            ui::format_gold(user.gold)
        )
    } else {
        format!(
            "☀️ **Daily Stipend:** 🎁 **+{} Gold Ready!**  |  💰 **Balance:** **{}** Gold",
            ui::format_gold(state.config.daily_gold),
            ui::format_gold(user.gold)
        )
    };

    let body = if quests.is_empty() {
        format!("{daily_header}\n\nNo quests are configured right now.")
    } else {
        let lines = quests
            .iter()
            .map(format_quest)
            .collect::<Vec<_>>()
            .join("\n\n");
        format!("{daily_header}\n\n{lines}")
    };

    let daily_btn = if daily_claimed {
        button(
            format!("quest:{owner}:daily"),
            "Daily Claimed ✓",
            ButtonStyle::Secondary,
        )
        .disabled(true)
    } else {
        button(
            format!("quest:{owner}:daily"),
            format!("Claim Daily +{}", ui::format_gold(state.config.daily_gold)),
            ButtonStyle::Success,
        )
    };

    let mut buttons = vec![daily_btn];
    // Guard `.take(20)` so 1 daily + up to 20 claims + 1 menu = max 22 buttons <= 5 action rows.
    for quest in quests
        .iter()
        .filter(|quest| quest.progress >= quest.target && !quest.claimed)
        .take(20)
    {
        buttons.push(button(
            format!("quest:{owner}:claim:{}", quest.quest_id),
            ui::trunc(&format!("🎁 Claim {}", quest.title), 80),
            ButtonStyle::Success,
        ));
    }
    buttons.push(button(
        format!("hub:{owner}:home"),
        "Menu",
        ButtonStyle::Secondary,
    ));

    Ok(ui::View::new(ui::embed("📜 Quest Guild Board", body)).components(chunk_buttons(buttons)))
}

fn format_quest(quest: &QuestView) -> String {
    let status = if quest.claimed {
        "✅ Claimed"
    } else if quest.progress >= quest.target {
        "🎁 Ready"
    } else {
        "⏳ In Progress"
    };
    let period_tag = match quest.period.as_str() {
        "weekly" => "🌙 Weekly",
        "monthly" => "🪐 Monthly",
        _ => "☀️ Daily",
    };
    let reward = match (quest.reward_gold > 0, quest.reward_box) {
        (true, true) => format!(
            "**{}** Gold + 📦 Cosmetic Box",
            ui::format_gold(quest.reward_gold as i64)
        ),
        (true, false) => format!("**{}** Gold", ui::format_gold(quest.reward_gold as i64)),
        (false, true) => "📦 Cosmetic Box".to_string(),
        (false, false) => "Honor".to_string(),
    };
    let clamped = quest.progress.clamp(0, quest.target);
    let bar = ui::progress_bar(clamped as i64, quest.target as i64, 8);
    format!(
        "**{}** `[{}]` • {status}\n`{bar}` **{}/{}**  •  Reward: {reward}",
        quest.title, period_tag, clamped, quest.target
    )
}

pub async fn claim_daily(state: &AppState, owner: i64) -> Result<String, BotError> {
    let gold = quests::claim_daily(&state.db, owner, state.config.daily_gold).await?;
    Ok(format!(
        "☀️ Daily tribute added **+{}** Gold! New balance: **{}** Gold.",
        ui::format_gold(state.config.daily_gold),
        ui::format_gold(gold)
    ))
}

pub async fn claim_one(state: &AppState, owner: i64, quest_id: &str) -> Result<String, BotError> {
    let reward = quests::claim_quest(&state.db, owner, quest_id).await?;
    let mut text = format!(
        "🎁 Quest reward claimed! Balance: **{}** Gold.",
        ui::format_gold(reward.gold)
    );
    if let Some(cosmetic) = reward.cosmetic {
        let tier = RarityTier::parse(&cosmetic.rarity);
        text.push_str(&format!(
            "\n📦 Cosmetic Box unsealed: {} **{}** (`{}`, {})!",
            ui::rarity_badge(tier),
            cosmetic.name,
            cosmetic.cosmetic_id,
            cosmetic.kind
        ));
    }
    Ok(text)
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
