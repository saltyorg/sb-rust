//! qBittorrent (sb-go's `motd/qbittorrent.go`, through go-qbittorrent's
//! `LoginCtx` and `SyncMainDataCtx`): `POST <url>/api/v2/auth/login` with
//! the user and password as a form (1 s), its session cookies sent with
//! `GET <url>/api/v2/sync/maindata?rid=0` (the instance's `timeout`, or
//! sb-go's 20 s), every torrent counted by its state (Difference 12: the
//! states sb-go counted nowhere go to their nearest group). The login's
//! session is the only state a request creates, as in sb-go. No retry and
//! no new login after a refused main data, where go-qbittorrent retries
//! (Difference 27).
//!
//! Library-backed: the form body is the `url` project's
//! `form_urlencoded` serializer
//! (<https://docs.rs/form_urlencoded/1.2.2/form_urlencoded/struct.Serializer.html>;
//! why not reqwest's `form`: a feature off in sb's build, for one body);
//! the main data's torrents are counted as serde reads them, only the
//! counts kept, on tokio's blocking pool through cli-core's `spawn::blocking`
//! (the run's span carried), as the answer can be large
//! (<https://docs.rs/serde/1.0.228/serde/de/trait.Visitor.html#method.visit_map>,
//! <https://docs.rs/tokio/1.54.1/tokio/task/fn.spawn_blocking.html>).
//! The session's cookies are read from the login's `Set-Cookie` headers
//! and every `name=value` sent back, as a cookie jar does for one host
//! (RFC 6265 §5.4): qBittorrent's name is `SID` up to 5.1 and
//! `QBT_SID_<port>` from 5.2. Why not reqwest's `cookies` feature and its
//! store: it adds `cookie_store`, and one store on the run's one client
//! would mix two qBittorrents on one host (cookies aren't kept apart by
//! port).

use std::borrow::Cow;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use serde::de::{IgnoredAny, MapAccess, Visitor};
use serde::{Deserialize, Deserializer};

use super::{Answer, DEFAULT_TIMEOUT, Shared, Summary, bytes, rate_bytes, torrents_summary};
use crate::config::{AppSection, Instance};
use crate::{Out, Paint};

/// sb-go's limit for the main data, after the 1 s login.
pub const DATA_TIMEOUT: Duration = Duration::from_secs(20);

/// The main data lists every torrent (about 1.5 KB each): it is read up to
/// this many bytes (about 40,000 torrents), not sb-config's 1 MiB.
pub const MAX_DATA: usize = 64 << 20;

/// qBittorrent's section value.
pub async fn qbittorrent(section: Option<&AppSection>, shared: &Arc<Shared>, paint: &Paint) -> Out {
    let paint_each = paint.clone();
    let answers = super::ask_each(
        "qbittorrent",
        section,
        "qBittorrent",
        shared,
        |instance| {
            !instance.url.is_empty()
                && super::is_set(instance.user.as_ref())
                && super::is_set(instance.password.as_ref())
        },
        move |shared, instance| {
            let paint = paint_each.clone();
            async move { ask(&shared, &instance, &paint).await }
        },
    )
    .await;
    super::listing(answers, paint)
}

async fn ask(shared: &Shared, instance: &Instance, paint: &Paint) -> Answer {
    fetch(shared, instance)
        .await
        .map(|counts| Summary {
            text: counts.summary(paint),
            value: counts.value(),
        })
        .map_err(|err| shared.error_text(&err))
}

#[derive(Debug, Default, Deserialize)]
struct MainData {
    server_state: Option<ServerState>,
    torrents: Option<Groups>,
}

#[derive(Debug, Default, Deserialize)]
struct ServerState {
    dl_info_speed: Option<i64>,
    up_info_speed: Option<i64>,
}

/// One torrent, its state alone read.
#[derive(Debug, Default, Deserialize)]
struct Torrent<'a> {
    #[serde(borrow)]
    state: Option<Cow<'a, str>>,
}

/// The torrents counted by group as they are read (downloading, seeding,
/// stopped, errored): nothing of a torrent is kept.
#[derive(Debug, Default, PartialEq, Eq)]
struct Groups([usize; 4]);

impl<'de> Deserialize<'de> for Groups {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Counting;
        impl<'de> Visitor<'de> for Counting {
            type Value = Groups;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a map of torrents")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Groups, A::Error> {
                let mut groups = [0; 4];
                while let Some((IgnoredAny, torrent)) =
                    map.next_entry::<IgnoredAny, Torrent<'de>>()?
                {
                    groups[group(torrent.state.as_deref().unwrap_or_default())] += 1;
                }
                Ok(Groups(groups))
            }
        }
        deserializer.deserialize_map(Counting)
    }
}

/// A state's group, sb-go's (Difference 12): `moving` and `allocating`
/// downloading, `checkingResumeData` stopped, `unknown` and any state
/// qBittorrent adds later an error.
fn group(state: &str) -> usize {
    match state {
        "downloading" | "forcedDL" | "metaDL" | "checkingDL" | "queuedDL" | "stalledDL"
        | "moving" | "allocating" => 0,
        "uploading" | "forcedUP" | "checkingUP" | "queuedUP" | "stalledUP" => 1,
        "pausedDL" | "pausedUP" | "stoppedUP" | "stoppedDL" | "checkingResumeData" => 2,
        _ => 3,
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Counts {
    downloading: usize,
    seeding: usize,
    stopped: usize,
    errored: usize,
    down: i64,
    up: i64,
}

impl Counts {
    fn of(data: MainData) -> Self {
        let state = data.server_state.unwrap_or_default();
        let Groups([downloading, seeding, stopped, errored]) = data.torrents.unwrap_or_default();
        Counts {
            downloading,
            seeding,
            stopped,
            errored,
            down: state.dl_info_speed.unwrap_or(0),
            up: state.up_info_speed.unwrap_or(0),
        }
    }

    fn summary(&self, paint: &Paint) -> String {
        let speed = |rate: i64| format!("{}/s", bytes(rate_bytes(rate)));
        torrents_summary(
            paint,
            [self.downloading, self.seeding, self.stopped, self.errored],
            &speed(self.down),
            &speed(self.up),
        )
    }

    /// The `--json` value (motd spec, `--json`).
    fn value(&self) -> serde_json::Value {
        let speed = |rate: i64| format!("{}/s", bytes(rate_bytes(rate)));
        super::torrents_value(
            [self.downloading, self.seeding, self.stopped, self.errored],
            &speed(self.down),
            &speed(self.up),
        )
    }
}

/// `<url>/api/v2/<endpoint>`, as go-qbittorrent's `url.JoinPath` builds
/// it.
fn api_url(base: &str, endpoint: &str) -> Result<reqwest::Url, String> {
    let mut url = reqwest::Url::parse(base).map_err(|err| format!("invalid URL: {err}"))?;
    let path = format!("{}/api/v2/{endpoint}", url.path().trim_end_matches('/'));
    url.set_path(&path);
    Ok(url)
}

/// A `Set-Cookie` header's `name=value`: what comes before its first
/// `;`, when it has a name.
fn cookie(header: &str) -> Option<&str> {
    let pair = header.split(';').next()?.trim();
    let (key, _) = pair.split_once('=')?;
    (!key.trim().is_empty()).then_some(pair)
}

/// The session's cookies after a login (`a=1; b=2`), none when the login
/// set none, or sb-go's text for a refused login.
async fn login(shared: &Shared, instance: &Instance) -> Result<Option<String>, String> {
    let failed = |why: String| format!("failed to login to qbittorrent: {why}");
    let url = api_url(&instance.url, "auth/login").map_err(failed)?;
    let body = form_urlencoded::Serializer::new(String::new())
        .append_pair("username", instance.user.as_deref().unwrap_or_default())
        .append_pair("password", instance.password.as_deref().unwrap_or_default())
        .finish();
    let client = shared.client().await.map_err(failed)?;
    let response = client
        .post(url)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(body)
        .timeout(shared.within(DEFAULT_TIMEOUT))
        .send()
        .await
        .map_err(|err| {
            failed(format!(
                "login error: {}",
                sb_config::http::error_chain(&err.without_url())
            ))
        })?;
    match response.status().as_u16() {
        403 => {
            return Err(failed(
                "User's IP is banned for too many failed login attempts".to_string(),
            ));
        }
        200 | 204 => {}
        code => {
            return Err(failed(format!(
                "login error; status code: {code}: unexpected status code"
            )));
        }
    }
    let pairs: Vec<String> = response
        .headers()
        .get_all(reqwest::header::SET_COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .filter_map(cookie)
        .map(ToString::to_string)
        .collect();
    let text = sb_config::http::body(response).await.map_err(failed)?;
    let text = String::from_utf8_lossy(&text);
    if text == "Fails." || (pairs.is_empty() && text != "Ok.") {
        return Err(failed("bad credentials".to_string()));
    }
    Ok((!pairs.is_empty()).then(|| pairs.join("; ")))
}

async fn fetch(shared: &Shared, instance: &Instance) -> Result<Counts, String> {
    let session = login(shared, instance).await?;
    let failed = |why: String| format!("could not sync main data: {why}");
    let mut url = api_url(&instance.url, "sync/maindata").map_err(failed)?;
    url.query_pairs_mut().append_pair("rid", "0");
    let client = shared.client().await.map_err(failed)?;
    let mut request = client
        .get(url)
        .timeout(shared.timeout(instance, DATA_TIMEOUT));
    if let Some(session) = session {
        request = request.header(reqwest::header::COOKIE, super::secret_header(&session)?);
    }
    let response = request.send().await.map_err(|err| {
        failed(format!(
            "could not get main data: {}",
            sb_config::http::error_chain(&err.without_url())
        ))
    })?;
    let status = response.status().as_u16();
    if !matches!(status, 200 | 204) {
        return Err(failed(format!(
            "could not get main data; status code: {status}: unexpected status code"
        )));
    }
    let body = sb_config::http::body_within(response, MAX_DATA)
        .await
        .map_err(failed)?;
    let data = sb_cli_core::spawn::blocking(move || serde_json::from_slice::<MainData>(&body))
        .await
        .map_err(|err| failed(err.to_string()))?
        .map_err(|err| failed(format!("could not unmarshal body: {err}")))?;
    Ok(Counts::of(data))
}

#[cfg(test)]
mod tests;
