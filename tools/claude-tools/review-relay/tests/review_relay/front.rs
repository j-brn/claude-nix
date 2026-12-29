use std::fs;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU16, Ordering};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use tokio::io::{AsyncWriteExt, copy, split};
use tokio::net::{TcpListener, TcpStream};
use tokio::runtime::Runtime;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::crypto::aws_lc_rs;
use tokio_rustls::rustls::pki_types::PrivatePkcs8KeyDer;

/// The TLS end in front of the relay's tunnel listener. Like nginx it closes both sides of a
/// connection as soon as one of them has closed its own.
pub struct Front {
    pub port: u16,
    /// The relay's tunnel port, which changes when the relay starts again.
    pub relay: Arc<AtomicU16>,
    _runtime: Runtime,
}

impl Front {
    /// Listens in front of `relay`, with a new certificate for `localhost` that it writes to
    /// `certificate`.
    pub fn start(relay: u16, certificate: &Path) -> Self {
        let issued = rcgen::generate_simple_self_signed(["localhost".to_owned()]).unwrap();
        let pem = format!(
            "-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n",
            STANDARD.encode(issued.cert.der())
        );
        let key = PrivatePkcs8KeyDer::from(issued.signing_key.serialize_der());

        fs::write(certificate, pem).unwrap();

        let config = ServerConfig::builder_with_provider(aws_lc_rs::default_provider().into())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![issued.cert.der().clone()], key.into())
            .unwrap();
        let runtime = Runtime::new().unwrap();
        let any_port = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
        let listener = runtime.block_on(TcpListener::bind(any_port)).unwrap();
        let port = listener.local_addr().unwrap().port();

        let relay = Arc::new(AtomicU16::new(relay));

        runtime.spawn(accept(
            listener,
            Arc::new(config).into(),
            Arc::clone(&relay),
        ));

        Self {
            port,
            relay,
            _runtime: runtime,
        }
    }
}

async fn accept(listener: TcpListener, tls: TlsAcceptor, relay: Arc<AtomicU16>) {
    loop {
        let (conn, _) = listener.accept().await.unwrap();
        let tls = tls.clone();
        let relay = relay.load(Ordering::SeqCst);

        tokio::spawn(async move {
            let Ok(host) = tls.accept(conn).await else {
                return;
            };
            let Ok(relay) = TcpStream::connect((Ipv4Addr::LOCALHOST, relay)).await else {
                return;
            };
            let (mut from_host, mut to_host) = split(host);
            let (mut from_relay, mut to_relay) = split(relay);

            tokio::select! {
                _ = copy(&mut from_host, &mut to_relay) => {}
                _ = copy(&mut from_relay, &mut to_host) => {}
            }

            let _ = to_host.shutdown().await;
            let _ = to_relay.shutdown().await;
        });
    }
}
