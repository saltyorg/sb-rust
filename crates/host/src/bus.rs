//! The system bus, for the service list and logind's sessions (ADR-032):
//! one zbus connection per call, found as zbus finds the system bus
//! (`DBUS_SYSTEM_BUS_ADDRESS`, else `/var/run/dbus/system_bus_socket`:
//! <https://docs.rs/zbus/6.5.0/zbus/connection/struct.Builder.html#method.system>),
//! and a round of calls under a time limit and the caller's token.

use std::future::Future;
use std::time::Duration;

use tokio_util::sync::CancellationToken;

/// Where the system bus is: zbus's system bus, or a test's fake one.
#[derive(Debug, Clone, Default)]
pub struct Bus {
    address: Option<String>,
}

impl Bus {
    /// The system bus.
    #[must_use]
    pub fn system() -> Self {
        Self::default()
    }

    /// The bus at a D-Bus `address` instead (tests: [`testing::FakeBus`]).
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn at(address: impl Into<String>) -> Self {
        Self {
            address: Some(address.into()),
        }
    }

    /// A connection to it, `Hello` answered (zbus's `Builder::build`).
    pub(crate) async fn connect(&self) -> Result<zbus::Connection, String> {
        let builder = match &self.address {
            None => zbus::connection::Builder::system(),
            Some(address) => zbus::connection::Builder::address(address.as_str()),
        };
        builder
            .build()
            .await
            .map_err(|err| format!("connect to the system bus: {err}"))
    }
}

/// `calls` within `limit`, ended by `token`: their result, or why there is
/// none. tokio's `timeout` and `select!`
/// (<https://docs.rs/tokio/1.54.1/tokio/time/fn.timeout.html>,
/// <https://docs.rs/tokio/1.54.1/tokio/macro.select.html>); dropping the
/// calls' future drops their replies, which zbus then discards.
pub(crate) async fn round<T>(
    limit: Duration,
    token: &CancellationToken,
    calls: impl Future<Output = Result<T, String>>,
) -> Result<T, String> {
    tokio::select! {
        () = token.cancelled() => Err("the system bus call was interrupted".to_string()),
        done = tokio::time::timeout(limit, calls) => done.unwrap_or_else(|_| {
            Err(format!("the system bus didn't answer within {limit:?}"))
        }),
    }
}

#[cfg(any(test, feature = "testing"))]
pub mod testing;
