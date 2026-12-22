use chrono::{DateTime, Utc};
use poise::serenity_prelude::CreateEmbed;
use std::time::Duration;

pub const EMBED_COLOR: u32 = 0x8B5C_F6;
const COLOR_AMBER: u32 = 0xF59E_0B;
const COLOR_ROSE: u32 = 0xE11D_48;
const COLOR_CRIMSON: u32 = 0xDC26_26;

#[derive(Debug, thiserror::Error)]
pub enum BotError {
    #[error(transparent)]
    Db(#[from] sqlx::Error),
    #[error(transparent)]
    Discord(#[from] poise::serenity_prelude::Error),
    #[error(transparent)]
    Render(#[from] image::ImageError),
    #[error(transparent)]
    Http(#[from] reqwest::Error),
    #[error("{0}")]
    User(String),
    #[error("trade gate {have}/{need}")]
    TradeGate { have: i32, need: i32 },
    #[error("{kind} charge empty until {ready_at}")]
    Charge {
        kind: &'static str,
        ready_at: DateTime<Utc>,
    },
    #[error("rate limited")]
    RateLimited { retry_after: Duration },
    #[error("this menu belongs to someone else")]
    NotYourMenu,
    #[error("that drop slot was already taken")]
    SlotTaken,
    #[error("that drop has expired")]
    DropExpired,
}

impl BotError {
    pub fn user_message(msg: impl Into<String>) -> Self {
        Self::User(msg.into())
    }

    pub fn is_user_facing(&self) -> bool {
        matches!(
            self,
            Self::User(_)
                | Self::TradeGate { .. }
                | Self::Charge { .. }
                | Self::RateLimited { .. }
                | Self::NotYourMenu
                | Self::SlotTaken
                | Self::DropExpired
        )
    }

    pub fn user_text(&self) -> String {
        match self {
            Self::TradeGate { have, need } => {
                let bar = crate::ui::progress_bar(*have as i64, *need as i64, 10);
                format!(
                    "Economy desks unlock at **{need}** drops.\n`{bar}` **{have}/{need}** drops completed."
                )
            }
            Self::Charge { kind, ready_at } => format!(
                "No **{kind}** charges remaining. Next charge restores <t:{}:R>.",
                ready_at.timestamp()
            ),
            Self::RateLimited { retry_after } => format!(
                "Channeling too quickly — try again in **{}s**.",
                retry_after.as_secs().max(1)
            ),
            Self::User(msg) => msg.clone(),
            Self::NotYourMenu => "This arcane menu belongs to another collector.".to_string(),
            Self::SlotTaken => "Another collector already claimed that card.".to_string(),
            Self::DropExpired => "This card drop has faded back into the aether.".to_string(),
            other => format!("Something broke while handling that. ({other})"),
        }
    }

    pub fn user_embed(&self) -> CreateEmbed {
        let (title, color) = match self {
            Self::TradeGate { .. } => ("🔒 Economy Locked", COLOR_AMBER),
            Self::Charge { .. } => ("⏳ Recharging", COLOR_AMBER),
            Self::RateLimited { .. } => ("⚡ Slow Down", COLOR_AMBER),
            Self::NotYourMenu => ("🚫 Not Your Menu", COLOR_ROSE),
            Self::SlotTaken => ("⚔️ Too Late", COLOR_ROSE),
            Self::DropExpired => ("⌛ Drop Expired", COLOR_ROSE),
            Self::User(_) => ("✦ Nooora", EMBED_COLOR),
            _ => ("⚠️ Arcane Fault", COLOR_CRIMSON),
        };
        crate::ui::embed_colored(title, self.user_text(), color)
    }
}

pub fn map_sql(err: sqlx::Error) -> BotError {
    if let sqlx::Error::Database(db) = &err {
        let message = db.message();
        if let Some(rest) = message.strip_prefix("trade_gate:") {
            let mut parts = rest.split('/');
            let have = parts.next().unwrap_or("0").trim().parse().unwrap_or(0);
            let need = parts.next().unwrap_or("100").trim().parse().unwrap_or(100);
            return BotError::TradeGate { have, need };
        }
        if db.constraint() == Some("users_gold_nonnegative")
            || message.contains("gold") && message.contains("check")
        {
            return BotError::user_message("That transfer would make a Gold balance negative.");
        }
    }
    BotError::Db(err)
}
