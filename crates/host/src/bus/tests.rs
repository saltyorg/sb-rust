use tokio_util::sync::CancellationToken;

use super::Bus;
use super::testing::{FakeBus, Session, Unit, World};
use crate::logind::Logind;
use crate::systemd::{Systemd, default_filters};

#[tokio::test]
async fn shared_bus_reuses_one_connection_across_systemd_and_logind() {
    let fake = FakeBus::start(World {
        units: vec![Unit::new("docker.service", "active", "running")],
        sessions: vec![Session::new("1", "user", "active")],
        ..World::default()
    });
    let bus = fake.shared_bus();
    let systemd = Systemd::new().with_bus(bus.clone());
    let logind = Logind::new().with_bus(bus);
    let token = CancellationToken::new();
    let filters = default_filters();

    let (services, sessions) = tokio::join!(systemd.services(&filters, &token), logind.sessions());

    assert_eq!(services.expect("services").len(), 1);
    assert_eq!(sessions.expect("sessions").len(), 1);
    assert_eq!(
        fake.connections(),
        1,
        "shared bus should open one connection for concurrent systemd + logind calls"
    );
}

#[tokio::test]
async fn shared_bus_does_not_cache_connect_errors() {
    let dir = tempfile::tempdir().expect("tempdir");
    let missing = format!("unix:path={}", dir.path().join("absent.sock").display());
    let bus = Bus::shared_at(missing);

    assert!(bus.connect().await.is_err());
    assert!(bus.connect().await.is_err());

    let shared_default = Bus::shared();
    assert!(shared_default.shared.is_some());
    assert!(shared_default.address.is_none());
}
