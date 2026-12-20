//! A fake system bus for the tests (host spec, Testing Strategy; ADR-032):
//! a zbus server, peer to peer, on a Unix socket in a temporary directory,
//! that answers a client's `Hello` as a bus would and serves an invented
//! [`World`] as systemd's manager, units and timers and logind's manager
//! and sessions. Each connection reads the world as it is at each call,
//! so a test can change it while sb runs ([`FakeBus::update`]). It runs
//! on a thread of its own with its own runtime, so a test with no runtime
//! (an end-to-end run of the binary) and one on tokio's paused clock can
//! both use it. Nothing here reaches the host's bus.
//!
//! zbus's server half: `Builder::unix_stream(..).server(guid).p2p()`, with
//! interfaces served at their paths and, for the units and sessions, as
//! fallbacks that read the object from the call's path
//! (<https://docs.rs/zbus/6.5.0/zbus/object_server/struct.ObjectServer.html#method.at_fallback>).
//! A peer-to-peer connection that registered no name takes calls for any
//! destination (zbus's `connection/mod.rs`), so the client's calls to
//! `org.freedesktop.systemd1` and `org.freedesktop.login1` reach it.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use zbus::OwnedObjectPath;
use zbus::fdo;
use zbus::object_server::SignalEmitter;

use super::Bus;

/// One unit, as `ListUnitsByPatterns` lists it, with the properties the
/// service list reads (0 is no time, as systemd's).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unit {
    pub name: String,
    pub load: String,
    pub active: String,
    pub sub: String,
    pub active_enter: u64,
    pub state_change: u64,
    /// A timer's `Triggers`.
    pub triggers: Vec<String>,
    pub next_realtime: u64,
    pub next_monotonic: u64,
}

impl Unit {
    /// A loaded unit in `active`/`sub`, with no times.
    #[must_use]
    pub fn new(name: &str, active: &str, sub: &str) -> Self {
        Self {
            name: name.to_string(),
            load: "loaded".to_string(),
            active: active.to_string(),
            sub: sub.to_string(),
            active_enter: 0,
            state_change: 0,
            triggers: Vec::new(),
            next_realtime: 0,
            next_monotonic: 0,
        }
    }
}

/// One logind session; a `None` property answers an error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub id: String,
    pub class: Option<String>,
    pub state: Option<String>,
}

impl Session {
    #[must_use]
    pub fn new(id: &str, class: &str, state: &str) -> Self {
        Self {
            id: id.to_string(),
            class: Some(class.to_string()),
            state: Some(state.to_string()),
        }
    }
}

/// What the fake bus serves. A member or property named in `failing`
/// answers `org.freedesktop.DBus.Error.Failed`; one in `hanging` never
/// answers; one in `slow` answers after its time.
#[derive(Debug, Clone, Default)]
pub struct World {
    pub units: Vec<Unit>,
    /// `ListUnitFilesByPatterns`' rows: a unit file's path and state.
    pub files: Vec<(String, String)>,
    pub sessions: Vec<Session>,
    pub failing: HashSet<String>,
    pub hanging: HashSet<String>,
    pub slow: HashMap<String, Duration>,
}

impl World {
    /// The units and unit files of systemctl's `list-units` and
    /// `list-unit-files` JSON tables (the columns `unit`, `load`, `active`,
    /// `sub`; `unit_file`, `state`), the files under `/etc/systemd/system`.
    ///
    /// # Panics
    ///
    /// When either isn't such a table.
    #[must_use]
    pub fn from_systemctl_json(units: &str, files: &str) -> Self {
        #[derive(serde::Deserialize)]
        struct UnitRow {
            unit: String,
            load: String,
            active: String,
            sub: String,
        }
        #[derive(serde::Deserialize)]
        struct FileRow {
            unit_file: String,
            state: String,
        }
        let units: Vec<UnitRow> = serde_json::from_str(units).expect("a list-units table");
        let files: Vec<FileRow> = serde_json::from_str(files).expect("a list-unit-files table");
        Self {
            units: units
                .into_iter()
                .map(|row| Unit {
                    load: row.load,
                    ..Unit::new(&row.unit, &row.active, &row.sub)
                })
                .collect(),
            files: files
                .into_iter()
                .map(|row| (format!("/etc/systemd/system/{}", row.unit_file), row.state))
                .collect(),
            ..Self::default()
        }
    }

    fn check(&self, member: &str) -> fdo::Result<()> {
        if self.failing.contains(member) {
            return Err(fdo::Error::Failed(format!("{member} failed (fake)")));
        }
        Ok(())
    }
}

/// The world, and each call the bus took (`<member> <argument>...`).
#[derive(Debug, Default)]
struct Shared {
    world: Mutex<World>,
    calls: Mutex<Vec<String>>,
    connections: AtomicUsize,
}

impl Shared {
    fn world(&self) -> MutexGuard<'_, World> {
        self.world
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Records `call`, then answers or hangs as the world says for
    /// `member`.
    async fn take(&self, member: &str, call: String) -> fdo::Result<()> {
        self.calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(call);
        let (hangs, slow) = {
            let world = self.world();
            (
                world.hanging.contains(member),
                world.slow.get(member).copied(),
            )
        };
        if hangs {
            std::future::pending::<()>().await;
        }
        if let Some(slow) = slow {
            tokio::time::sleep(slow).await;
        }
        self.world().check(member)
    }
}

/// A unit's object path, as systemd makes it (`zbus_systemd`'s
/// `bus_path_encode`, systemd's `bus_label_escape`:
/// <https://docs.rs/zbus_systemd/0.26201.0/zbus_systemd/fn.bus_path_encode.html>).
#[must_use]
pub fn unit_path(name: &str) -> String {
    encoded(UNIT_PREFIX, name)
}

/// A session's object path (a leading digit escaped, as logind's
/// `/org/freedesktop/login1/session/_34` for session 4).
#[must_use]
pub fn session_path(id: &str) -> String {
    encoded(SESSION_PREFIX, id)
}

fn encoded(prefix: &str, id: &str) -> String {
    let prefix = zbus::ObjectPath::try_from(prefix).expect("a valid prefix");
    zbus_systemd::bus_path_encode(&prefix, id)
        .as_str()
        .to_string()
}

const UNIT_PREFIX: &str = "/org/freedesktop/systemd1/unit";
const SESSION_PREFIX: &str = "/org/freedesktop/login1/session";

fn object_path(path: &str) -> OwnedObjectPath {
    OwnedObjectPath::try_from(path.to_string()).expect("a valid object path")
}

/// The fake: its socket, its world and its thread, stopped when dropped.
#[derive(Debug)]
pub struct FakeBus {
    address: String,
    shared: Arc<Shared>,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
    _dir: tempfile::TempDir,
}

impl FakeBus {
    /// A fake bus serving `world`, listening already.
    ///
    /// # Panics
    ///
    /// When the socket or the thread can't be made.
    #[must_use]
    pub fn start(world: World) -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("bus");
        let listener = std::os::unix::net::UnixListener::bind(&path).expect("bind the fake bus");
        listener.set_nonblocking(true).expect("non-blocking");
        let shared = Arc::new(Shared {
            world: Mutex::new(world),
            calls: Mutex::new(Vec::new()),
            connections: AtomicUsize::new(0),
        });
        let (stop, stopped) = tokio::sync::oneshot::channel();
        let served = Arc::clone(&shared);
        // A thread of the test support's own (CONSTRAINTS.md: test support
        // code is outside cli-core's `spawn` rule), with a runtime of its
        // own: it serves while the test's thread blocks on sb.
        let thread = std::thread::Builder::new()
            .name("fake-bus".to_string())
            .spawn(move || serve(listener, &served, stopped))
            .expect("the fake bus's thread");
        Self {
            address: format!("unix:path={}", path.display()),
            shared,
            stop: Some(stop),
            thread: Some(thread),
            _dir: dir,
        }
    }

    /// Its D-Bus address (`DBUS_SYSTEM_BUS_ADDRESS` for a run of sb).
    #[must_use]
    pub fn address(&self) -> &str {
        &self.address
    }

    /// A [`Bus`] that connects to it.
    #[must_use]
    pub fn bus(&self) -> Bus {
        Bus::at(&self.address)
    }

    /// A [`Bus`] that shares one connection to it across clones.
    #[must_use]
    pub fn shared_bus(&self) -> Bus {
        Bus::shared_at(&self.address)
    }

    /// How many client connections the fake bus accepted.
    #[must_use]
    pub fn connections(&self) -> usize {
        self.shared.connections.load(Ordering::Relaxed)
    }

    /// The calls it took, in order: the member, then its arguments.
    #[must_use]
    pub fn calls(&self) -> Vec<String> {
        self.shared
            .calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Changes the world it serves.
    pub fn update(&self, change: impl FnOnce(&mut World)) {
        change(&mut self.shared.world());
    }
}

impl Drop for FakeBus {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Accepts connections until `stopped`, each served in a task that holds
/// it open until the client hangs up or the runtime ends.
fn serve(
    listener: std::os::unix::net::UnixListener,
    shared: &Arc<Shared>,
    mut stopped: tokio::sync::oneshot::Receiver<()>,
) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("the fake bus's runtime");
    runtime.block_on(async {
        let listener = tokio::net::UnixListener::from_std(listener).expect("listener");
        loop {
            tokio::select! {
                _ = &mut stopped => break,
                accepted = listener.accept() => {
                    let Ok((stream, _)) = accepted else { continue };
                    shared.connections.fetch_add(1, Ordering::Relaxed);
                    let shared = Arc::clone(shared);
                    tokio::spawn(async move {
                        let Ok(stream) = stream.into_std() else { return };
                        if let Ok(connection) = connection(stream, shared).await {
                            // Held until the client hangs up, or the bus
                            // stops and drops this task, so a bus that
                            // serves many clients keeps none of their
                            // descriptors
                            // (<https://docs.rs/zbus/6.6.0/zbus/connection/struct.Connection.html#method.closed>).
                            connection.closed().await;
                        }
                    });
                }
            }
        }
    });
}

async fn connection(
    stream: std::os::unix::net::UnixStream,
    shared: Arc<Shared>,
) -> zbus::Result<zbus::Connection> {
    zbus::connection::Builder::unix_stream(stream)
        .server(zbus::Guid::generate())
        .p2p()
        .serve_at(
            "/org/freedesktop/DBus",
            FakeDBus {
                unique_name: ":1.1".to_string(),
            },
        )
        .serve_at(
            "/org/freedesktop/systemd1",
            SystemdManager(Arc::clone(&shared)),
        )
        .serve_at_fallback(UNIT_PREFIX, SystemdUnit(Arc::clone(&shared)))
        .serve_at_fallback(UNIT_PREFIX, SystemdTimer(Arc::clone(&shared)))
        .serve_at("/org/freedesktop/login1", LoginManager(Arc::clone(&shared)))
        .serve_at_fallback(SESSION_PREFIX, LoginSession(shared))
        .build()
        .await
}

/// The bus's own interface: a client's `Hello` gets its unique name.
struct FakeDBus {
    unique_name: String,
}

#[zbus::interface(name = "org.freedesktop.DBus")]
impl FakeDBus {
    fn hello(&self) -> String {
        self.unique_name.clone()
    }
}

/// `ListUnitsByPatterns`' row: name, description, load, active, sub,
/// following, path, job id, job type, job path.
type UnitRow = (
    String,
    String,
    String,
    String,
    String,
    String,
    OwnedObjectPath,
    u32,
    String,
    OwnedObjectPath,
);

struct SystemdManager(Arc<Shared>);

#[zbus::interface(name = "org.freedesktop.systemd1.Manager")]
impl SystemdManager {
    /// Every unit, whatever the patterns: the service list matches what
    /// comes back again.
    async fn list_units_by_patterns(
        &self,
        states: Vec<String>,
        patterns: Vec<String>,
    ) -> fdo::Result<Vec<UnitRow>> {
        let call = format!("ListUnitsByPatterns {states:?} {patterns:?}");
        self.0.take("ListUnitsByPatterns", call).await?;
        let world = self.0.world();
        Ok(world
            .units
            .iter()
            .map(|unit| {
                (
                    unit.name.clone(),
                    String::new(),
                    unit.load.clone(),
                    unit.active.clone(),
                    unit.sub.clone(),
                    String::new(),
                    object_path(&unit_path(&unit.name)),
                    0,
                    String::new(),
                    object_path("/"),
                )
            })
            .collect())
    }

    async fn list_unit_files_by_patterns(
        &self,
        states: Vec<String>,
        patterns: Vec<String>,
    ) -> fdo::Result<Vec<(String, String)>> {
        let call = format!("ListUnitFilesByPatterns {states:?} {patterns:?}");
        self.0.take("ListUnitFilesByPatterns", call).await?;
        Ok(self.0.world().files.clone())
    }
}

/// The unit a call's path names.
fn unit_at(shared: &Shared, emitter: &SignalEmitter<'_>) -> fdo::Result<Unit> {
    let path = emitter.path().as_str();
    shared
        .world()
        .units
        .iter()
        .find(|unit| unit_path(&unit.name) == path)
        .cloned()
        .ok_or_else(|| fdo::Error::UnknownObject(path.to_string()))
}

struct SystemdUnit(Arc<Shared>);

#[zbus::interface(name = "org.freedesktop.systemd1.Unit")]
impl SystemdUnit {
    #[zbus(property)]
    async fn active_enter_timestamp(
        &self,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> fdo::Result<u64> {
        let unit = unit_at(&self.0, &emitter)?;
        let call = format!("ActiveEnterTimestamp {}", unit.name);
        self.0.take("ActiveEnterTimestamp", call).await?;
        Ok(unit.active_enter)
    }

    #[zbus(property)]
    async fn state_change_timestamp(
        &self,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> fdo::Result<u64> {
        let unit = unit_at(&self.0, &emitter)?;
        let call = format!("StateChangeTimestamp {}", unit.name);
        self.0.take("StateChangeTimestamp", call).await?;
        Ok(unit.state_change)
    }

    #[zbus(property)]
    async fn triggers(
        &self,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> fdo::Result<Vec<String>> {
        let unit = unit_at(&self.0, &emitter)?;
        let call = format!("Triggers {}", unit.name);
        self.0.take("Triggers", call).await?;
        Ok(unit.triggers)
    }
}

struct SystemdTimer(Arc<Shared>);

#[zbus::interface(name = "org.freedesktop.systemd1.Timer")]
impl SystemdTimer {
    #[zbus(property, name = "NextElapseUSecRealtime")]
    async fn next_elapse_usec_realtime(
        &self,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> fdo::Result<u64> {
        let unit = unit_at(&self.0, &emitter)?;
        let call = format!("NextElapseUSecRealtime {}", unit.name);
        self.0.take("NextElapseUSecRealtime", call).await?;
        Ok(unit.next_realtime)
    }

    #[zbus(property, name = "NextElapseUSecMonotonic")]
    async fn next_elapse_usec_monotonic(
        &self,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> fdo::Result<u64> {
        let unit = unit_at(&self.0, &emitter)?;
        let call = format!("NextElapseUSecMonotonic {}", unit.name);
        self.0.take("NextElapseUSecMonotonic", call).await?;
        Ok(unit.next_monotonic)
    }
}

struct LoginManager(Arc<Shared>);

#[zbus::interface(name = "org.freedesktop.login1.Manager")]
impl LoginManager {
    /// The sessions: ID, uid, user, seat, path (logind's `a(susso)`).
    async fn list_sessions(
        &self,
    ) -> fdo::Result<Vec<(String, u32, String, String, OwnedObjectPath)>> {
        self.0
            .take("ListSessions", "ListSessions".to_string())
            .await?;
        Ok(self
            .0
            .world()
            .sessions
            .iter()
            .map(|session| {
                (
                    session.id.clone(),
                    1000,
                    "sbuser".to_string(),
                    String::new(),
                    object_path(&session_path(&session.id)),
                )
            })
            .collect())
    }
}

/// The session a call's path names.
fn session_at(shared: &Shared, emitter: &SignalEmitter<'_>) -> fdo::Result<Session> {
    let path = emitter.path().as_str();
    shared
        .world()
        .sessions
        .iter()
        .find(|session| session_path(&session.id) == path)
        .cloned()
        .ok_or_else(|| fdo::Error::UnknownObject(path.to_string()))
}

struct LoginSession(Arc<Shared>);

#[zbus::interface(name = "org.freedesktop.login1.Session")]
impl LoginSession {
    #[zbus(property)]
    async fn class(
        &self,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> fdo::Result<String> {
        let session = session_at(&self.0, &emitter)?;
        self.0
            .take("Class", format!("Class {}", session.id))
            .await?;
        session
            .class
            .ok_or_else(|| fdo::Error::UnknownProperty("Class".to_string()))
    }

    #[zbus(property)]
    async fn state(
        &self,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> fdo::Result<String> {
        let session = session_at(&self.0, &emitter)?;
        self.0
            .take("State", format!("State {}", session.id))
            .await?;
        session
            .state
            .ok_or_else(|| fdo::Error::UnknownProperty("State".to_string()))
    }
}
