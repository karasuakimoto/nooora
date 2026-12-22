use std::collections::VecDeque;
use std::time::{Duration, Instant};

use poise::serenity_prelude::ButtonStyle;

use crate::db::{cards, cup, events};
use crate::error::{BotError, EMBED_COLOR};
use crate::ids::snowflake_i64;
use crate::models::{discord_rel, RarityTier};
use crate::state::{AppState, Context, CupTicket};
use crate::ui::{self, button, row};

pub const CUP_QUEUE_TTL: Duration = Duration::from_secs(10 * 60);

/// Enter the Nooora Cup arena and view top duelists.
#[poise::command(prefix_command, slash_command, rename = "cup")]
pub async fn cup(ctx: Context<'_>) -> Result<(), BotError> {
    let owner = snowflake_i64(ctx.author().id.get())?;
    let view = cup_view(ctx.data(), owner).await?;
    ctx.send(view.into_reply()).await?;
    Ok(())
}

/// View the live seasonal event, boosted series, and claim bonus Gold.
#[poise::command(prefix_command, slash_command, rename = "event")]
pub async fn event(ctx: Context<'_>) -> Result<(), BotError> {
    let owner = snowflake_i64(ctx.author().id.get())?;
    let view = event_view(ctx.data(), owner).await?;
    ctx.send(view.into_reply()).await?;
    Ok(())
}

/// View the Hall of Fame leaderboards across Cup, Collectors, and Gold.
#[poise::command(
    prefix_command,
    slash_command,
    rename = "leaderboard",
    aliases("lb", "top")
)]
pub async fn leaderboard(
    ctx: Context<'_>,
    #[description = "Board tab: cup, cards, or gold"] tab: Option<String>,
) -> Result<(), BotError> {
    let owner = snowflake_i64(ctx.author().id.get())?;
    let key = normalize_lb_tab(tab.as_deref().unwrap_or("cup"));
    let view = leaderboard_view(ctx.data(), owner, key).await?;
    ctx.send(view.into_reply()).await?;
    Ok(())
}

pub fn prune_cup_queue(queue: &mut VecDeque<CupTicket>) {
    let now = Instant::now();
    queue.retain(|ticket| now.duration_since(ticket.queued_at) <= CUP_QUEUE_TTL);
}

pub fn normalize_lb_tab(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "cards" | "collectors" | "collector" | "collection" | "c" => "cards",
        "gold" | "rich" | "treasury" | "g" => "gold",
        _ => "cup",
    }
}

pub async fn cup_view(state: &AppState, owner: i64) -> Result<ui::View, BotError> {
    let rows = cup::leaderboard(&state.db).await?;
    let mine = cup::stats(&state.db, owner).await?;
    let (in_queue, waiting) = {
        let mut queue = state.cup.lock().await;
        prune_cup_queue(&mut queue);
        (queue.iter().any(|t| t.user_id == owner), queue.len())
    };

    let board = if rows.is_empty() {
        "No arena duels have been fought yet. Step into the queue to claim first glory!".to_string()
    } else {
        rows.iter()
            .enumerate()
            .map(|(index, entry)| {
                format!(
                    "{} <@{}> — **{}** Rating • `{}W / {}L`",
                    rank_medal(index),
                    entry.user_id,
                    entry.rating,
                    entry.wins,
                    entry.losses
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    };

    let queue_status = if in_queue {
        format!("🟢 **Queued** ({waiting} waiting)")
    } else {
        format!("**{waiting}** duelist(s) waiting")
    };

    let embed = ui::embed_colored(
        "🏆 Nooora Cup • Grand Arena",
        format!("{board}\n\n-# Deck power is forged from your top 3 highest-rarity cards."),
        0xF5B7_31,
    )
    .field(
        "⚔️ Your Record",
        format!(
            "**{}** Rating • **{}W** / **{}L**",
            mine.rating, mine.wins, mine.losses
        ),
        true,
    )
    .field("🏟️ Matchmaking", queue_status, true);

    let queue_btn = if in_queue {
        button(
            format!("cup:{owner}:leave"),
            "Leave Queue",
            ButtonStyle::Danger,
        )
    } else {
        button(
            format!("cup:{owner}:join"),
            "Join Queue",
            ButtonStyle::Success,
        )
    };

    let controls = row(vec![
        queue_btn,
        button(
            format!("lb:{owner}:cup"),
            "Leaderboards",
            ButtonStyle::Secondary,
        ),
        button(format!("hub:{owner}:home"), "Menu", ButtonStyle::Secondary),
    ]);

    Ok(ui::View::new(embed).components(vec![controls]))
}

pub async fn event_view(state: &AppState, owner: i64) -> Result<ui::View, BotError> {
    if let Some(ev) = events::active_event(&state.db).await? {
        let claimed = events::has_claimed(&state.db, owner, &ev.event_id).await?;
        let series_text = match (&ev.series_id, &ev.series_name) {
            (Some(id), Some(name)) => format!(
                "**{}** (`{id}`) • **{}x** Drop Rate",
                name, state.config.event_boost
            ),
            (Some(id), None) => format!("`{id}` • **{}x** Drop Rate", state.config.event_boost),
            (None, _) => "Realm-wide Celebration".to_string(),
        };
        let reward_text = if claimed {
            format!(
                "**+{}** Gold (✅ Claimed)",
                ui::format_gold(ev.bonus_gold as i64)
            )
        } else {
            format!(
                "**+{}** Gold (🎁 Ready to Claim!)",
                ui::format_gold(ev.bonus_gold as i64)
            )
        };

        let embed = ui::embed_colored(
            format!("♛ Seasonal Event • {}", ev.name),
            format!(
                "Event `{}` is live across the realm! Summon cards now for boosted rates on featured characters.",
                ev.event_id
            ),
            ui::rarity_color_u32(RarityTier::Event),
        )
        .field("✨ Featured Series", series_text, true)
        .field("💰 Event Tribute", reward_text, true)
        .field("⏳ Ends", discord_rel(ev.ends_at), true);

        let claim_btn = if claimed {
            button(
                format!("event:{owner}:claim"),
                "Reward Claimed ✓",
                ButtonStyle::Secondary,
            )
            .disabled(true)
        } else {
            button(
                format!("event:{owner}:claim"),
                format!("Claim +{} Gold", ui::format_gold(ev.bonus_gold as i64)),
                ButtonStyle::Success,
            )
        };

        let controls = row(vec![
            claim_btn,
            button(format!("hub:{owner}:drop"), "Drop Now", ButtonStyle::Primary),
            button(format!("hub:{owner}:home"), "Menu", ButtonStyle::Secondary),
        ]);
        Ok(ui::View::new(embed).components(vec![controls]))
    } else {
        let embed = ui::embed(
            "♛ Seasonal Events",
            "The aether is calm — no seasonal event is active right now. Check back soon for featured series boosts and bonus Gold!",
        );
        Ok(ui::View::new(embed).components(vec![crate::commands::hub::back_row(owner)]))
    }
}

pub async fn leaderboard_view(
    state: &AppState,
    owner: i64,
    tab_raw: &str,
) -> Result<ui::View, BotError> {
    let tab = normalize_lb_tab(tab_raw);
    let (title, color, body) = match tab {
        "cards" => {
            let rows = cards::collector_leaderboard(&state.db).await?;
            let text = if rows.is_empty() {
                "No cards have been claimed yet. Use `/drop` (`fd`) to begin!".to_string()
            } else {
                rows.iter()
                    .enumerate()
                    .map(|(idx, entry)| {
                        format!(
                            "{} <@{}> — **{}** Power • **{}** cards",
                            rank_medal(idx),
                            entry.user_id,
                            ui::format_gold(entry.score),
                            ui::format_gold(entry.cards),
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            ("🃏 Hall of Fame • Master Collectors", 0xA855_F7, text)
        }
        "gold" => {
            let rows = cards::gold_leaderboard(&state.db).await?;
            let text = if rows.is_empty() {
                "No Gold fortunes recorded yet. Claim `/daily` or complete `/quest`s!".to_string()
            } else {
                rows.iter()
                    .enumerate()
                    .map(|(idx, entry)| {
                        format!(
                            "{} <@{}> — **{}** Gold • **{}** drops",
                            rank_medal(idx),
                            entry.user_id,
                            ui::format_gold(entry.gold),
                            ui::format_gold(entry.total_drops as i64),
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            ("💰 Hall of Fame • Grand Treasury", 0xF5B7_31, text)
        }
        _ => {
            let rows = cup::leaderboard(&state.db).await?;
            let text = if rows.is_empty() {
                "No Cup rankings yet. Enter matchmaking via `/cup` (`fcup`)!".to_string()
            } else {
                rows.iter()
                    .enumerate()
                    .map(|(idx, entry)| {
                        format!(
                            "{} <@{}> — **{}** Rating • `{}W / {}L`",
                            rank_medal(idx),
                            entry.user_id,
                            entry.rating,
                            entry.wins,
                            entry.losses,
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            ("🏆 Hall of Fame • Nooora Cup", EMBED_COLOR, text)
        }
    };

    let tab_style = |target: &str| {
        if tab == target {
            ButtonStyle::Primary
        } else {
            ButtonStyle::Secondary
        }
    };

    let controls = row(vec![
        button(format!("lb:{owner}:cup"), "Cup", tab_style("cup")),
        button(format!("lb:{owner}:cards"), "Collectors", tab_style("cards")),
        button(format!("lb:{owner}:gold"), "Gold", tab_style("gold")),
        button(format!("hub:{owner}:home"), "Menu", ButtonStyle::Secondary),
    ]);

    Ok(ui::View::new(ui::embed_colored(title, body, color)).components(vec![controls]))
}

fn rank_medal(index: usize) -> String {
    match index {
        0 => "🥇".to_string(),
        1 => "🥈".to_string(),
        2 => "🥉".to_string(),
        other => format!("**{}.**", other + 1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_leaderboard_tab_aliases() {
        assert_eq!(normalize_lb_tab("cup"), "cup");
        assert_eq!(normalize_lb_tab("0"), "cup");
        assert_eq!(normalize_lb_tab("cards"), "cards");
        assert_eq!(normalize_lb_tab("Collectors"), "cards");
        assert_eq!(normalize_lb_tab("GOLD"), "gold");
    }
}
