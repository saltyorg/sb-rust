//! The Docker Hub check (config spec, "Docker Hub"; sb-go's
//! `validateDockerhubCredentials`): a login with the configured user and
//! token, no retries; the token never appears in what it reports.

use crate::http::{Http, body, error_chain, remote_text};
use crate::secret::hide;

/// Docker Hub's login endpoint (sb-go's).
pub const LOGIN_URL: &str = "https://hub.docker.com/v2/users/login/";

/// The user and token of a `dockerhub:` section the rules accepted. Its
/// debug output names the user only, never the token (term-ui decision 8).
#[derive(Clone, PartialEq, Eq)]
pub struct DockerhubLogin {
    pub user: String,
    pub token: String,
}

impl std::fmt::Debug for DockerhubLogin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DockerhubLogin")
            .field("user", &self.user)
            .finish_non_exhaustive()
    }
}

/// Log in at `url` with `login`: nothing, or why not, in
/// sb-go's words. The body is JSON (reqwest's `json`, which sets the
/// content type; sb-go formats it unescaped, a listed difference); Docker
/// Hub's `message` (else its `details`) is shown escaped and cut, with
/// the token taken out first should the service echo it.
///
/// # Errors
///
/// The text shown when the login is refused or the service can't be reached
/// or answers unexpectedly.
pub async fn login(http: &Http, url: &str, login: &DockerhubLogin) -> Result<(), String> {
    let (user, token) = (login.user.as_str(), login.token.as_str());
    let response = http
        .client()
        .map_err(|err| format!("failed to make request: {err}"))?
        .post(url)
        .json(&serde_json::json!({ "username": user, "password": token }))
        .send()
        .await
        .map_err(|err| {
            format!(
                "failed to make request: {}",
                remote_text(&hide(&error_chain(&err), token))
            )
        })?;
    let status = response.status();
    if status == reqwest::StatusCode::OK {
        return Ok(());
    }
    let reason = body(response).await.ok().and_then(|bytes| {
        let answer: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
        ["message", "details"]
            .iter()
            .find_map(|key| answer.get(key)?.as_str().map(str::to_string))
    });
    Err(match reason {
        Some(reason) => format!(
            "Docker Hub authentication failed (HTTP {}): {}",
            status.as_u16(),
            remote_text(&hide(&reason, token))
        ),
        None => format!(
            "Docker Hub authentication failed (HTTP {})",
            status.as_u16()
        ),
    })
}

#[cfg(test)]
mod tests;
