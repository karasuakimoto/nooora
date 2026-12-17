use std::sync::Arc;

use crate::state::AppState;

pub async fn load_base(state: &AppState, url: Option<&str>) -> Option<Vec<u8>> {
    let url = url?.trim();
    if url.is_empty() {
        return None;
    }
    if let Some(cached) = state.images.get(url).await {
        return Some((*cached).clone());
    }
    let response = match state.http.get(url).send().await {
        Ok(resp) => resp,
        Err(err) => {
            tracing::warn!(url, error = %err, "failed to fetch card artwork");
            return None;
        }
    };
    if !response.status().is_success() {
        tracing::warn!(url, status = response.status().as_u16(), "card artwork returned non-success status");
        return None;
    }
    let bytes = match response.bytes().await {
        Ok(b) => b,
        Err(err) => {
            tracing::warn!(url, error = %err, "failed reading card artwork bytes");
            return None;
        }
    };
    if bytes.is_empty() || bytes.len() > 8_000_000 {
        tracing::warn!(url, len = bytes.len(), "card artwork empty or over 8MB limit");
        return None;
    }
    let owned = Arc::new(bytes.to_vec());
    state.images.insert(url.to_string(), Arc::clone(&owned)).await;
    Some((*owned).clone())
}
