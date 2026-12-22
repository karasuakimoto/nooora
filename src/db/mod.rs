use chrono::{DateTime, Utc};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::error::{map_sql, BotError};
use crate::models::AuditEvent;

pub mod cards;
pub mod cup;
pub mod drops;
pub mod economy;
pub mod events;
pub mod guild;
pub mod quests;
pub mod users;

pub async fn begin(pool: &PgPool) -> Result<Transaction<'static, Postgres>, BotError> {
    pool.begin().await.map_err(BotError::from)
}

pub async fn begin_serializable(
    pool: &PgPool,
) -> Result<Transaction<'static, Postgres>, BotError> {
    pool.begin_with("BEGIN ISOLATION LEVEL SERIALIZABLE")
        .await
        .map_err(BotError::from)
}

pub fn is_serialization_failure(err: &BotError) -> bool {
    match err {
        BotError::Db(sqlx::Error::Database(db)) => db.code().as_deref() == Some("40001"),
        _ => false,
    }
}

pub async fn retry_serializable<F, Fut, T>(mut op: F) -> Result<T, BotError>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T, BotError>>,
{
    const MAX_ATTEMPTS: usize = 5;
    for attempt in 0..MAX_ATTEMPTS {
        match op().await {
            Ok(value) => return Ok(value),
            Err(err) if is_serialization_failure(&err) && attempt + 1 < MAX_ATTEMPTS => {
                let jitter_ms = rand::Rng::random_range(&mut rand::rng(), 10..40);
                let delay_ms = (20u64 << attempt) + jitter_ms;
                tracing::warn!(attempt = attempt + 1, delay_ms, "retrying serializable transaction");
                tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
            }
            Err(err) => return Err(err),
        }
    }
    unreachable!()
}

pub async fn assert_gate(
    tx: &mut Transaction<'_, Postgres>,
    user_id: i64,
    need: i32,
) -> Result<i32, BotError> {
    sqlx::query_scalar::<_, i32>("SELECT nooora_assert_trade_gate($1, $2)")
        .bind(user_id)
        .bind(need)
        .fetch_one(&mut **tx)
        .await
        .map_err(map_sql)
}

pub async fn write_audit(
    tx: &mut Transaction<'_, Postgres>,
    event: &AuditEvent,
) -> Result<(), BotError> {
    sqlx::query(
        r#"
        INSERT INTO economy_audit_log
            (tx_id, kind, sender_id, receiver_id, cards_json, gold_delta, metadata)
        VALUES ($1, $2, $3, $4, $5, $6, $7)
        "#,
    )
    .bind(event.tx_id)
    .bind(event.kind)
    .bind(event.sender_id)
    .bind(event.receiver_id)
    .bind(sqlx::types::Json(&event.cards))
    .bind(event.gold_delta)
    .bind(sqlx::types::Json(&event.metadata))
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub fn new_tx_id() -> Uuid {
    Uuid::new_v4()
}

pub fn utc_now() -> DateTime<Utc> {
    Utc::now()
}
