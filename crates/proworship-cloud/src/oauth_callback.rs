//! A real, one-shot local HTTP listener that catches the OAuth redirect after the user
//! logs in and approves access in their system browser - the same mechanic ProPresenter
//! and every other desktop app's "Log in with X" button uses, since a desktop app has
//! no web origin of its own to receive the redirect otherwise.

use axum::extract::{Query, State};
use axum::response::Html;
use axum::routing::get;
use serde::Deserialize;
use std::sync::Arc;
use tokio::sync::oneshot;

#[derive(Debug, Clone)]
pub struct CallbackResult {
    pub code: String,
    pub state: String,
}

#[derive(Deserialize)]
struct CallbackQuery {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

struct Shared {
    tx: std::sync::Mutex<Option<oneshot::Sender<Result<CallbackResult, String>>>>,
}

/// Starts listening on `127.0.0.1:<port>/callback` and returns once a real redirect
/// (success or `?error=...`) arrives, or the given timeout elapses. `port` must match
/// the port baked into the OAuth app's registered `redirect_uri`.
pub async fn wait_for_callback(
    port: u16,
    timeout: std::time::Duration,
) -> anyhow::Result<CallbackResult> {
    let (tx, rx) = oneshot::channel();
    let shared = Arc::new(Shared {
        tx: std::sync::Mutex::new(Some(tx)),
    });

    let app = axum::Router::new()
        .route("/callback", get(handle_callback))
        .with_state(shared);
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;

    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let result = tokio::time::timeout(timeout, rx).await;
    server.abort();

    match result {
        Ok(Ok(Ok(callback))) => Ok(callback),
        Ok(Ok(Err(e))) => anyhow::bail!("Planning Center denied access: {e}"),
        Ok(Err(_)) => anyhow::bail!("OAuth callback channel closed unexpectedly"),
        Err(_) => anyhow::bail!("Timed out waiting for the Planning Center login redirect"),
    }
}

async fn handle_callback(
    State(shared): State<Arc<Shared>>,
    Query(query): Query<CallbackQuery>,
) -> Html<&'static str> {
    let outcome = match (query.code, query.error) {
        (_, Some(err)) => Err(err),
        (Some(code), None) => Ok(CallbackResult {
            code,
            state: query.state.unwrap_or_default(),
        }),
        (None, None) => Err("missing authorization code".to_string()),
    };

    if let Some(tx) = shared
        .tx
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take()
    {
        let _ = tx.send(outcome.clone());
    }

    if outcome.is_ok() {
        Html("<html><body style=\"background:#12121c;color:#f0f0ff;font-family:sans-serif;text-align:center;padding:4rem;\"><h1>Logged in to Planning Center</h1><p>You can close this tab and return to FreeShow.</p></body></html>")
    } else {
        Html("<html><body style=\"background:#12121c;color:#f0f0ff;font-family:sans-serif;text-align:center;padding:4rem;\"><h1>Planning Center login failed</h1><p>You can close this tab and try again in FreeShow.</p></body></html>")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_real_redirect_with_a_code_is_captured() {
        let port = 23917;
        let wait = tokio::spawn(wait_for_callback(port, std::time::Duration::from_secs(5)));

        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        let resp = reqwest::get(format!(
            "http://127.0.0.1:{port}/callback?code=real-code-123&state=abc"
        ))
        .await
        .unwrap();
        assert!(resp.status().is_success());

        let result = wait.await.unwrap().unwrap();
        assert_eq!(result.code, "real-code-123");
        assert_eq!(result.state, "abc");
    }

    #[tokio::test]
    async fn a_real_redirect_with_an_error_is_reported_as_a_failure() {
        let port = 23918;
        let wait = tokio::spawn(wait_for_callback(port, std::time::Duration::from_secs(5)));

        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        let _ = reqwest::get(format!(
            "http://127.0.0.1:{port}/callback?error=access_denied"
        ))
        .await
        .unwrap();

        let result = wait.await.unwrap();
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("access_denied"));
    }

    #[tokio::test]
    async fn times_out_if_no_redirect_ever_arrives() {
        let port = 23919;
        let result = wait_for_callback(port, std::time::Duration::from_millis(200)).await;
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("Timed out"));
    }
}
