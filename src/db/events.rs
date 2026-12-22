use chrono::{DateTime, Utc};
use sqlx::PgPool;

use crate::db::{self, users};
use crate::error::BotError;
use crate::models::AuditEvent;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ActiveEvent {
    pub event_id: String,
    pub name: String,
    pub ends_at: DateTime<Utc>,
    pub bonus_gold: i32,
    pub series_id: Option<String>,
    pub series_name: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventClaimOutcome {
    Claimed { bonus: i32, balance: i64 },
    AlreadyClaimed,
    NoActiveEvent,
}

pub async fn active_event(pool: &PgPool) -> Result<Option<ActiveEvent>, BotError> {
    sqlx::query_as::<_, ActiveEvent>(
        r#"
        SELECT e.event_id, e.name, e.ends_at, e.bonus_gold, e.series_id, s.series_name
        FROM events e
        LEFT JOIN series s ON s.series_id = e.series_id
        WHERE e.starts_at <= now() AND e.ends_at > now()
        ORDER BY e.starts_at DESC
        LIMIT 1
        "#,
    )
    .fetch_optional(pool)
    .await
    .map_err(BotError::from)
}

pub async fn has_claimed(pool: &PgPool, user_id: i64, event_id: &str) -> Result<bool, BotError> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM event_claims WHERE user_id = $1 AND event_id = $2)",
    )
    .bind(user_id)
    .bind(event_id)
    .fetch_one(pool)
    .await
    .map_err(BotError::from)
}

pub async fn claim_event(pool: &PgPool, user_id: i64) -> Result<EventClaimOutcome, BotError> {
    let mut tx = db::begin(pool).await?;
    users::lock_user(&mut tx, user_id).await?;
    let event: Option<(String, i32)> = sqlx::query_as(
        r#"
        SELECT event_id, bonus_gold
        FROM events
        WHERE starts_at <= now() AND ends_at > now()
        ORDER BY starts_at DESC
        LIMIT 1
        "#,
    )
    .fetch_optional(&mut *tx)
    .await?;
    let Some((event_id, bonus)) = event else {
        return Ok(EventClaimOutcome::NoActiveEvent);
    };
    let inserted = sqlx::query(
        "INSERT INTO event_claims (user_id, event_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
    )
    .bind(user_id)
    .bind(&event_id)
    .execute(&mut *tx)
    .await?;
    if inserted.rows_affected() == 0 {
        return Ok(EventClaimOutcome::AlreadyClaimed);
    }
    let balance = users::add_gold(&mut tx, user_id, bonus as i64).await?;
    db::write_audit(
        &mut tx,
        &AuditEvent {
            tx_id: db::new_tx_id(),
            kind: "event",
            sender_id: None,
            receiver_id: Some(user_id),
            cards: Vec::new(),
            gold_delta: bonus as i64,
            metadata: serde_json::json!({ "event_id": event_id }),
        },
    )
    .await?;
    tx.commit().await?;
    Ok(EventClaimOutcome::Claimed { bonus, balance })
}
