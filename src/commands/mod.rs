pub mod admin;
pub mod collection;
pub mod drop;
pub mod economy;
pub mod hub;
pub mod quests;
pub mod social;

use crate::error::BotError;
use crate::state::{AppState, Context};

pub fn all() -> Vec<poise::Command<AppState, BotError>> {
    vec![
        hub::nooora(),
        hub::profile(),
        hub::help(),
        drop::drop(),
        drop::cooldown(),
        collection::cards(),
        collection::inspect(),
        collection::search(),
        quests::quest(),
        quests::daily(),
        economy::trade(),
        economy::gift(),
        economy::market(),
        social::cup(),
        social::event(),
        social::leaderboard(),
        admin::series(),
        admin::admin(),
    ]
}

pub async fn rate_check(ctx: Context<'_>) -> Result<bool, BotError> {
    ctx.data().hit_rate_limit(ctx.author().id.get())?;
    Ok(true)
}
