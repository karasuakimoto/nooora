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
    if let Some(ct) = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
    {
        if !is_supported_image_content_type(ct) {
            tracing::warn!(url, content_type = %ct, "card artwork returned non-image content-type");
            return None;
        }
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

pub(crate) fn is_supported_image_content_type(content_type: &str) -> bool {
    let mime = content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if mime.starts_with("text/")
        || mime.starts_with("image/svg")
        || matches!(
            mime.as_str(),
            "application/json"
                | "application/xml"
                | "application/xhtml+xml"
                | "application/javascript"
        )
    {
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unsupported_content_types_including_svg_and_xhtml() {
        assert!(is_supported_image_content_type("image/png"));
        assert!(is_supported_image_content_type("image/jpeg; charset=binary"));
        assert!(is_supported_image_content_type("image/webp"));
        assert!(is_supported_image_content_type("application/octet-stream"));

        assert!(!is_supported_image_content_type("image/svg+xml"));
        assert!(!is_supported_image_content_type("image/svg+xml; charset=utf-8"));
        assert!(!is_supported_image_content_type("text/html; charset=utf-8"));
        assert!(!is_supported_image_content_type("application/xhtml+xml"));
        assert!(!is_supported_image_content_type("application/json"));
        assert!(!is_supported_image_content_type("application/xml"));
    }
}
