//! logind's sessions over the system bus (host spec, "logind's sessions";
//! ADR-032), for motd's User Sessions: `ListSessions`, then each
//! session's `Class` and `State` at once, through `zbus_systemd`'s
//! generated `login1` proxies
//! (<https://docs.rs/zbus_systemd/0.26201.0/zbus_systemd/login1/index.html>;
//! logind's interface:
//! <https://www.freedesktop.org/software/systemd/man/latest/org.freedesktop.login1.html>).
//! Which sessions count is motd's rule.

use std::time::Duration;

use futures_util::future::join_all;
use tokio_util::sync::CancellationToken;
use zbus::proxy::CacheProperties;
use zbus_systemd::login1::{ManagerProxy, SessionProxy};

use crate::bus::{Bus, round};

/// The whole call's limit: sb-go's 5 s for `who`.
const TIMEOUT: Duration = Duration::from_secs(5);

/// One session; a property that couldn't be read (a session gone since
/// the list) is `None`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub id: String,
    /// `user`, `manager`, `background`, ... (logind's `Class`).
    pub class: Option<String>,
    /// `online`, `active` or `closing` (logind's `State`).
    pub state: Option<String>,
}

/// logind's sessions couldn't be listed.
#[derive(Debug, thiserror::Error)]
#[error("logind's sessions not listed: {cause}")]
pub struct SessionsError {
    cause: String,
}

/// logind over the system bus.
#[derive(Debug, Clone)]
pub struct Logind {
    bus: Bus,
    timeout: Duration,
}

impl Default for Logind {
    fn default() -> Self {
        Self::new()
    }
}

impl Logind {
    /// The system bus, the call limited to 5 s.
    #[must_use]
    pub fn new() -> Self {
        Self {
            bus: Bus::system(),
            timeout: TIMEOUT,
        }
    }

    /// Ask the bus `bus` instead (tests: sb-host's `bus::testing`).
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn with_bus(mut self, bus: Bus) -> Self {
        self.bus = bus;
        self
    }

    /// The call's limit instead (tests).
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn with_timeout(mut self, limit: Duration) -> Self {
        self.timeout = limit;
        self
    }

    /// logind's sessions, in its order, each with its class and state.
    ///
    /// # Errors
    ///
    /// [`SessionsError`] when the bus can't be reached, `ListSessions`
    /// fails, or the whole call takes longer than its limit.
    pub async fn sessions(&self) -> Result<Vec<Session>, SessionsError> {
        let listed = round(self.timeout, &CancellationToken::new(), async {
            let connection = self.bus.connect().await?;
            let manager = ManagerProxy::builder(&connection)
                .cache_properties(CacheProperties::No)
                .build()
                .await
                .map_err(|err| format!("logind's manager: {err}"))?;
            let listed = manager
                .list_sessions()
                .await
                .map_err(|err| format!("ListSessions: {err}"))?;
            let read = listed
                .into_iter()
                .map(|(id, _uid, _user, _seat, path)| {
                    let connection = &connection;
                    async move {
                        let known = |property: &str, read: zbus::Result<String>| {
                            read.inspect_err(|err| {
                                tracing::info!(session = id, property, error = %err, "logind session not read");
                            })
                            .ok()
                        };
                        let session = SessionProxy::builder(connection)
                            .path(path)
                            .cache_properties(CacheProperties::No)
                            .build()
                            .await;
                        let (class, state) = match session {
                            Ok(session) => {
                                let (class, state) = tokio::join!(session.class(), session.state());
                                (known("Class", class), known("State", state))
                            }
                            Err(err) => (known("Class", Err(err)), None),
                        };
                        Session { id, class, state }
                    }
                });
            Ok(join_all(read).await)
        })
        .await;
        listed.map_err(|cause| SessionsError { cause })
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;
    use crate::bus::testing::{FakeBus, Session as Fake, World};

    fn sessions(list: Vec<Fake>) -> World {
        World {
            sessions: list,
            ..World::default()
        }
    }

    #[tokio::test]
    async fn each_session_comes_with_its_class_and_state() {
        let bus = FakeBus::start(sessions(vec![
            Fake::new("c2", "manager", "active"),
            Fake::new("c3", "user", "closing"),
            Fake::new("4", "user", "active"),
        ]));
        let found = Logind::new()
            .with_bus(bus.bus())
            .sessions()
            .await
            .expect("sessions");
        let found: Vec<(&str, Option<&str>, Option<&str>)> = found
            .iter()
            .map(|s| (s.id.as_str(), s.class.as_deref(), s.state.as_deref()))
            .collect();
        assert_eq!(
            found,
            [
                ("c2", Some("manager"), Some("active")),
                ("c3", Some("user"), Some("closing")),
                ("4", Some("user"), Some("active")),
            ]
        );
    }

    /// A property that can't be read is `None`, the others kept.
    #[tokio::test]
    async fn an_unread_property_is_none() {
        let mut gone = Fake::new("c5", "user", "active");
        gone.state = None;
        let mut world = sessions(vec![gone, Fake::new("c6", "user", "online")]);
        world.failing.insert("Class".into());
        let bus = FakeBus::start(world);
        let found = Logind::new()
            .with_bus(bus.bus())
            .sessions()
            .await
            .expect("sessions");
        assert_eq!(
            found,
            [
                Session {
                    id: "c5".into(),
                    class: None,
                    state: None
                },
                Session {
                    id: "c6".into(),
                    class: None,
                    state: Some("online".into())
                },
            ]
        );
    }

    #[tokio::test]
    async fn no_session_is_an_empty_list() {
        let bus = FakeBus::start(World::default());
        let found = Logind::new()
            .with_bus(bus.bus())
            .sessions()
            .await
            .expect("sessions");
        assert_eq!(found, []);
        assert_eq!(bus.calls(), ["ListSessions"]);
    }

    #[tokio::test]
    async fn a_failed_list_or_no_bus_is_the_error() {
        let mut world = World::default();
        world.failing.insert("ListSessions".into());
        let bus = FakeBus::start(world);
        let error = Logind::new()
            .with_bus(bus.bus())
            .sessions()
            .await
            .expect_err("failed");
        assert!(
            error
                .to_string()
                .starts_with("logind's sessions not listed: ListSessions: "),
            "{error}"
        );
        let dir = tempfile::tempdir().expect("temp dir");
        let address = format!("unix:path={}", dir.path().join("none").display());
        let error = Logind::new()
            .with_bus(Bus::at(address))
            .sessions()
            .await
            .expect_err("no bus");
        assert!(
            error
                .to_string()
                .starts_with("logind's sessions not listed: connect to the system bus: "),
            "{error}"
        );
    }

    /// A session's hung property holds the whole call to its limit.
    #[tokio::test]
    async fn a_hung_call_is_the_error_at_the_limit() {
        let mut world = sessions(vec![Fake::new("c2", "user", "active")]);
        world.hanging.insert("State".into());
        let bus = FakeBus::start(world);
        let limit = Duration::from_millis(500);
        let start = Instant::now();
        let error = Logind::new()
            .with_bus(bus.bus())
            .with_timeout(limit)
            .sessions()
            .await
            .expect_err("hung");
        assert!(start.elapsed() >= limit);
        assert!(
            error.to_string().ends_with("didn't answer within 500ms"),
            "{error}"
        );
    }

    #[test]
    fn the_limit_is_sb_gos_five_seconds() {
        // A change detector of a spec number (motd spec, Difference 7).
        assert_eq!(Logind::default().timeout, Duration::from_secs(5));
    }
}
