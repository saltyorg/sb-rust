//! The system bus, for the service list and logind's sessions (ADR-032):
//! a zbus connection per call (or shared across one command via
//! [`Bus::shared`]), found as zbus finds the system bus
//! (`DBUS_SYSTEM_BUS_ADDRESS`, else `/var/run/dbus/system_bus_socket`:
//! <https://docs.rs/zbus/6.5.0/zbus/connection/struct.Builder.html#method.system>),
//! and a round of calls under a time limit and the caller's token.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::OnceCell;
use tokio_util::sync::CancellationToken;

/// Where the system bus is: zbus's system bus (`Bus::default()`), a
/// shared system bus ([`Bus::shared`]), or a test's fake one. Why not
/// zbus's `Builder::method_timeout`
/// (<https://docs.rs/zbus/6.5.0/zbus/connection/struct.Builder.html#method.method_timeout>):
/// it limits each method call, not the connection and its `Hello`, and
/// takes no token; [`round`] limits both.
#[derive(Debug, Clone, Default)]
pub struct Bus {
    address: Option<String>,
    /// Shared across clones so callers like motd's systemd and logind
    /// sections open one connection and complete one `Hello` handshake.
    /// `tokio::sync::OnceCell::get_or_try_init` is cancel-safe and does
    /// not cache errors
    /// (<https://docs.rs/tokio/1.54.1/tokio/sync/struct.OnceCell.html#method.get_or_try_init>);
    /// cloning `zbus::Connection` clones its internal `Arc`
    /// (<https://docs.rs/zbus/6.6.0/zbus/connection/struct.Connection.html>).
    shared: Option<Arc<OnceCell<zbus::Connection>>>,
}

impl Bus {
    /// The system bus, reusing one connection across clones of this handle.
    ///
    /// Intended for a single short command (such as `sb motd`, where systemd
    /// and logind run concurrently with at most 80 + 32 = 112 in-flight
    /// replies, under dbus-daemon's default 128 `max_replies_per_connection`);
    /// once connected, the cached `zbus::Connection` is not evicted on
    /// disconnect.
    #[must_use]
    pub fn shared() -> Self {
        Self {
            address: None,
            shared: Some(Arc::new(OnceCell::new())),
        }
    }

    /// The bus at a D-Bus `address` instead (tests: [`testing::FakeBus`]).
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn at(address: impl Into<String>) -> Self {
        Self {
            address: Some(address.into()),
            shared: None,
        }
    }

    /// The bus at a D-Bus `address`, reusing one connection across clones
    /// (tests: [`testing::FakeBus::shared_bus`]).
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn shared_at(address: impl Into<String>) -> Self {
        Self {
            address: Some(address.into()),
            shared: Some(Arc::new(OnceCell::new())),
        }
    }

    /// A connection to it, `Hello` answered (zbus's `Builder::build`).
    // Boxed (`FutureExt::boxed`,
    // <https://docs.rs/futures-util/0.3.34/futures_util/future/trait.FutureExt.html#method.boxed>)
    // and not inlined so `sb-host` alone compiles `zbus::connection::Builder::build_`,
    // avoiding duplicate copies in `sb`, `sb-tui` and `sb-motd` (ADR-026).
    #[inline(never)]
    pub(crate) fn connect(
        &self,
    ) -> futures_util::future::BoxFuture<'_, Result<zbus::Connection, String>> {
        use futures_util::FutureExt as _;
        self.connect_inner().boxed()
    }

    async fn connect_inner(&self) -> Result<zbus::Connection, String> {
        match &self.shared {
            Some(cell) => cell.get_or_try_init(|| self.open()).await.cloned(),
            None => self.open().await,
        }
    }

    async fn open(&self) -> Result<zbus::Connection, String> {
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

/// How many reads of a round are in flight at once, each a unit's, a
/// timer's or a session's two or three calls: dbus-daemon allows each
/// connection a limited number of pending replies and answers the rest
/// `LimitsExceeded` (`max_replies_per_connection`, dbus-daemon(1); the
/// system bus's compiled-in 128, which the `system.conf` of dbus 1.12.20,
/// 1.14.10 and 1.16.2, 22.04's to 26.04's, lists as the default). The
/// service list's round runs its units' reads (2 calls each) beside its
/// timers' (3 each), so at most 16 x 2 + 16 x 3 = 80 replies wait at once.
pub(crate) const IN_FLIGHT: usize = 16;

/// `calls` run at most [`IN_FLIGHT`] at a time, their answers in order
/// (futures' `StreamExt::buffered`,
/// <https://docs.rs/futures-util/0.3.34/futures_util/stream/trait.StreamExt.html#method.buffered>).
/// A `Vec`, not any iterator: a mapping closure held across the awaits
/// keeps the caller's future from being `Send` (rustc's higher-ranked
/// lifetime check on the closure).
pub(crate) async fn bounded<F: Future>(calls: Vec<F>) -> Vec<F::Output> {
    use futures_util::StreamExt as _;
    futures_util::stream::iter(calls)
        .buffered(IN_FLIGHT)
        .collect()
        .await
}

#[cfg(any(test, feature = "testing"))]
pub mod testing;

#[cfg(test)]
mod tests;
