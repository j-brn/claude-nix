//! The proxy: what it answers itself, behind the token, and what it forwards to difit.

use std::net::Ipv4Addr;
use std::os;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result};
use axum::Router;
use axum::extract::Request;
use axum::http::header::{CONTENT_SECURITY_POLICY, REFERRER_POLICY};
use axum::http::{HeaderValue, Method, StatusCode};
use axum::response::Response;
use hyper::server::conn::http1 as server;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use review_access::{Access, HostForm, Review, forbid_storing_and_sniffing, forbidden};
use tokio::net::{TcpListener, UnixStream};
use tokio::sync::oneshot;
use tokio::time;

use crate::http::{self, TEXT, page};
use crate::outcome::{self, OnClose};

const BAR: &str = include_str!("bar.js");
const CSP: &str = "default-src 'self'; img-src 'self' data: blob:; style-src 'self' 'unsafe-inline'; connect-src 'self'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'";

pub(crate) struct Proxy {
    pub(crate) review: Review,
    pub(crate) upstream: u16,
}

impl Proxy {
    pub(crate) async fn serve(
        &'static self,
        port: u16,
        signals: os::unix::net::UnixStream,
    ) -> Result<()> {
        let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, port))
            .await
            .context("binding the listener")?;

        eprintln!(
            "human-review-proxy: listening on {}",
            listener.local_addr()?.port()
        );
        signals.set_nonblocking(true)?;

        let signals = UnixStream::from_std(signals)?;

        tokio::spawn(async move {
            // Readable means a signal arrived; a broken wake-up stream ends the review all the same.
            let _ = signals.readable().await;
            outcome::stop(self.upstream).await;
        });

        let mut server = server::Builder::new();

        server.timer(TokioTimer::new());

        loop {
            let Ok((conn, _)) = listener.accept().await else {
                // Out of descriptors or memory: wait for some to free up.
                time::sleep(Duration::from_millis(100)).await;
                continue;
            };
            let (closed, on_close) = oneshot::channel::<()>();
            let on_close: OnClose = Arc::new(Mutex::new(Some(on_close)));
            let router = Router::new()
                .fallback(move |request: Request| self.handle(request, Arc::clone(&on_close)));
            let connection =
                server.serve_connection(TokioIo::new(conn), TowerToHyperService::new(router));

            tokio::spawn(async move {
                // A client that hangs up early is no failure of the proxy.
                let _ = connection.await;
                drop(closed);
            });
        }
    }

    async fn handle(&'static self, request: Request, on_close: OnClose) -> Response {
        let form = self.review.site().form(request.headers());
        let mut response = match &form {
            Some(form) => self.route(form, request, on_close).await,
            None => forbidden(),
        };
        let headers = response.headers_mut();

        headers.insert(CONTENT_SECURITY_POLICY, HeaderValue::from_static(CSP));
        // `no-referrer` would make the browser send `Origin: null` on the page's own form
        // posts and beacons; only the token page, whose URL holds the token, keeps it.
        headers
            .entry(REFERRER_POLICY)
            .or_insert(HeaderValue::from_static("same-origin"));
        forbid_storing_and_sniffing(headers);

        if let Some(form) = &form {
            self.review.identify(form, headers);
        }

        response
    }

    async fn route(
        &'static self,
        form: &HostForm,
        request: Request,
        on_close: OnClose,
    ) -> Response {
        let (mut parts, body) = request.into_parts();

        match self.review.check(form, &mut parts) {
            Access::Forbidden => return forbidden(),
            Access::TokenPage => return self.review.token_page(form, "Human review"),
            Access::Granted => {}
        }

        let path = parts.uri.path();

        if path == "/__hr/bar.js" && parts.method == Method::GET {
            return page(StatusCode::OK, "text/javascript; charset=utf-8", BAR);
        }

        if path == "/__hr/finish" {
            if parts.method != Method::POST {
                return page(StatusCode::METHOD_NOT_ALLOWED, TEXT, "method not allowed");
            }

            return outcome::finish(self.upstream, body, on_close, form).await;
        }

        if path.starts_with("/__hr/") {
            return page(StatusCode::NOT_FOUND, TEXT, "not found");
        }

        let index = parts.method == Method::GET && path == "/";

        http::forward(self.upstream, Request::from_parts(parts, body), index).await
    }
}
