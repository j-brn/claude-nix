//! The host's connections to the relay: for each review a number of spares, each of which serves
//! one request.

use std::hash::{BuildHasher, Hasher, RandomState};
use std::io::ErrorKind;
use std::net::Ipv4Addr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU16, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, ensure};
use axum::body::Body;
use axum::http::header::{AUTHORIZATION, CONNECTION, HOST, UPGRADE};
use axum::http::uri::Scheme;
use axum::http::{HeaderValue, Request, StatusCode, Uri};
use hyper::client::conn::http1 as client;
use hyper::upgrade;
use hyper_util::rt::TokioIo;
use nix::sys::socket::{setsockopt, sockopt};
use rustls_platform_verifier::BuilderVerifierExt;
use tokio::net::TcpStream;
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore, watch};
use tokio::task::JoinSet;
use tokio::time::{self, Instant};
use tokio_rustls::TlsConnector;
use tokio_rustls::rustls::ClientConfig;
use tokio_rustls::rustls::crypto::aws_lc_rs;
use tokio_rustls::rustls::pki_types::ServerName;

use crate::control::Reviews;
use crate::tunnel::{self, FRAME, Id, Label, MAX_CONNECTIONS, PROTOCOL, Stream};

const SPARES: usize = 8;
const DIAL_TIMEOUT: Duration = Duration::from_secs(10);
const CONTAINER_TIMEOUT: Duration = Duration::from_secs(2);
const CONNECTED_TIMEOUT: Duration = Duration::from_secs(5);
const RECYCLE: Duration = Duration::from_secs(5 * 60);
const MAX_BACKOFF: Duration = Duration::from_secs(30);

/// How to reach the relay as this machine.
pub struct Dialer {
    tls: TlsConnector,
    name: ServerName<'static>,
    host: String,
    port: u16,
    authority: HeaderValue,
    authorization: HeaderValue,
}

impl Dialer {
    /// Takes the `https` URL of the relay and the machine's token.
    pub fn new(relay: &Uri, token: &str) -> Result<Self> {
        let authority = relay.authority().context("the relay URL has no host")?;

        ensure!(
            relay.scheme() == Some(&Scheme::HTTPS)
                && relay.path() == "/"
                && relay.query().is_none()
                && !authority.as_str().contains('@'),
            "the relay URL is not https://<host>[:<port>]"
        );

        let mut authorization = HeaderValue::try_from(format!("Bearer {token}"))
            .context("the token has characters that no header can hold")?;

        authorization.set_sensitive(true);

        let mut config = ClientConfig::builder_with_provider(aws_lc_rs::default_provider().into())
            .with_safe_default_protocol_versions()?
            .with_platform_verifier()?
            .with_no_client_auth();

        config.alpn_protocols = vec![b"http/1.1".to_vec()];

        Ok(Self {
            tls: Arc::new(config).into(),
            name: ServerName::try_from(authority.host().to_owned())?,
            host: authority.host().to_owned(),
            port: authority.port_u16().unwrap_or(443),
            authority: HeaderValue::from_str(authority.as_str())?,
            authorization,
        })
    }

    async fn dial(&self, review: &Review) -> Result<Stream> {
        let conn = TcpStream::connect((self.host.as_str(), self.port)).await?;

        conn.set_nodelay(true)?;
        setsockopt(&conn, sockopt::KeepAlive, &true)?;
        setsockopt(&conn, sockopt::TcpKeepIdle, &30)?;
        setsockopt(&conn, sockopt::TcpKeepInterval, &10)?;
        setsockopt(&conn, sockopt::TcpKeepCount, &3)?;

        let conn = self.tls.connect(self.name.clone(), conn).await?;
        let (mut sender, connection) = client::handshake(TokioIo::new(conn)).await?;

        tokio::spawn(connection.with_upgrades());

        let mut request = Request::get(format!("/_tunnel/{}", review.id))
            .header(HOST, &self.authority)
            .header(AUTHORIZATION, &self.authorization)
            .header(CONNECTION, "upgrade")
            .header(UPGRADE, PROTOCOL);

        if let Some(frame) = &review.frame {
            request = request.header(FRAME, frame.to_string());
        }

        let response = sender.send_request(request.body(Body::empty())?).await?;

        ensure!(
            response.status() == StatusCode::SWITCHING_PROTOCOLS,
            "the relay answered {}",
            response.status()
        );

        Ok(TokioIo::new(upgrade::on(response).await?))
    }
}

/// A review on this machine that the relay publishes.
pub struct Review {
    pub id: Id,
    pub frame: Option<Label>,
    port: AtomicU16,
    /// In seconds since the epoch.
    last_used: AtomicU64,
    /// How many connections wait for a request.
    spares: watch::Sender<usize>,
    connections: Arc<Semaphore>,
    renewed: Notify,
}

struct Spare<'a>(&'a Review);

impl Drop for Spare<'_> {
    fn drop(&mut self) {
        self.0.spares.send_modify(|n| *n -= 1);
    }
}

impl Review {
    pub fn new(id: Id, frame: Option<Label>, port: u16, last_used: u64) -> Self {
        Self {
            id,
            frame,
            port: port.into(),
            last_used: last_used.into(),
            spares: watch::Sender::new(0),
            connections: Arc::new(Semaphore::new(MAX_CONNECTIONS)),
            renewed: Notify::new(),
        }
    }

    pub fn port(&self) -> u16 {
        self.port.load(Ordering::Relaxed)
    }

    pub fn last_used(&self) -> u64 {
        self.last_used.load(Ordering::Relaxed)
    }

    /// Starts the lifetime anew, on `port`, and has dialers that wait try again at once.
    pub fn renew(&self, port: u16) {
        self.port.store(port, Ordering::Relaxed);
        self.touch();
        self.renewed.notify_waiters();
    }

    fn touch(&self) {
        self.last_used.store(now(), Ordering::Relaxed);
    }

    /// Whether the relay has a connection for a request within 5 seconds.
    pub async fn connected(&self) -> bool {
        let mut spares = self.spares.subscribe();

        time::timeout(CONNECTED_TIMEOUT, spares.wait_for(|n| *n > 0))
            .await
            .is_ok()
    }

    /// Starts to keep spares, which end with the returned set. Requests do not end with it.
    pub fn keep_spares(self: &Arc<Self>, reviews: &'static Reviews) -> JoinSet<()> {
        (0..SPARES)
            .map(|n| Arc::clone(self).keep_spare(reviews, n == 0))
            .collect()
    }

    /// Keeps one spare. Of all that do, one `logs` why the relay cannot be reached.
    async fn keep_spare(self: Arc<Self>, reviews: &'static Reviews, logs: bool) {
        let mut failures = 0;

        loop {
            // From here on, so that a renewal while the dialing fails is not missed.
            let renewed = self.renewed.notified();
            let started = Instant::now();
            let Err(e) = self.spare(reviews).await else {
                failures = 0;
                continue;
            };

            if started.elapsed() > MAX_BACKOFF {
                failures = 0;
            }

            if logs && failures == 0 {
                eprintln!("claude-review-relay: review {}: {e:#}", self.id);
            }

            tokio::select! {
                () = time::sleep(backoff(failures)) => failures += 1,
                () = renewed => failures = 0,
            }
        }
    }

    /// Keeps one connection until a request uses it or it is old enough to be replaced.
    async fn spare(self: &Arc<Self>, reviews: &'static Reviews) -> Result<()> {
        let connection = Arc::clone(&self.connections)
            .acquire_owned()
            .await
            .expect("the semaphore is never closed");
        let mut stream = time::timeout(DIAL_TIMEOUT, reviews.dialer.dial(self))
            .await
            .context("the relay did not answer in time")??;

        self.spares.send_modify(|n| *n += 1);

        let spare = Spare(self);
        let opened = time::timeout(RECYCLE, tunnel::opened(&mut stream)).await;

        drop(spare);

        if let Ok(opened) = opened {
            opened.context("the relay closed a waiting connection")?;
            // On its own, so that a request outlives the end of its review.
            tokio::spawn(Arc::clone(self).serve(reviews, stream, connection));
        }

        Ok(())
    }

    async fn serve(
        self: Arc<Self>,
        reviews: &'static Reviews,
        mut stream: Stream,
        _connection: OwnedSemaphorePermit,
    ) {
        self.touch();

        let Some(container) = self.reach(reviews).await else {
            return;
        };
        // Without it small writes only leave later.
        let _ = container.set_nodelay(true);

        if tunnel::acknowledge(&mut stream).await.is_ok() {
            tunnel::pipe(stream, container).await;
        }
    }

    /// Connects to the container, and ends the review when its port refuses that.
    pub async fn reach(self: &Arc<Self>, reviews: &Reviews) -> Option<TcpStream> {
        let port = self.port();
        let connect = TcpStream::connect((Ipv4Addr::LOCALHOST, port));

        match time::timeout(CONTAINER_TIMEOUT, connect).await.ok()? {
            Ok(container) => Some(container),
            Err(e) => {
                if e.kind() == ErrorKind::ConnectionRefused {
                    reviews.end(self, port);
                }

                None
            }
        }
    }
}

/// The current time in seconds since the epoch.
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// The wait after a failure that followed `failures` others: 1 to 2 seconds at first, and 15 to 30
/// in the end.
fn backoff(failures: u32) -> Duration {
    let longest = Duration::from_secs(2)
        .saturating_mul(2_u32.saturating_pow(failures))
        .min(MAX_BACKOFF);
    let random = RandomState::new().build_hasher().finish() as u32;

    longest / 2 + (longest / 2).mul_f64(f64::from(random) / f64::from(u32::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_backoff_stays_between_1_and_30_seconds() {
        for (failures, longest) in [(0, 2), (1, 4), (3, 16), (4, 30), (u32::MAX, 30)] {
            let range = Duration::from_secs(longest) / 2..=Duration::from_secs(longest);

            for _ in 0..100 {
                assert!(range.contains(&backoff(failures)), "{failures}");
            }
        }
    }

    #[test]
    fn the_relay_is_reached_over_https_only() {
        for url in [
            "http://review.example",
            "review.example",
            "/",
            "https://review.example/x",
            "https://review.example/?x",
            "https://user@review.example",
        ] {
            assert!(Dialer::new(&url.parse().unwrap(), "x").is_err(), "{url}");
        }
    }
}
