//! The two hosts on the TCP port: the shell with the page and its JSON, behind the review's
//! token, and the frame with the published files, behind its host label.

use std::fs;
use std::time::Duration;

use anyhow::{Context, Result};
use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::Request;
use axum::http::header::{
    ACCESS_CONTROL_ALLOW_ORIGIN, CONTENT_SECURITY_POLICY, CONTENT_TYPE, REFERRER_POLICY,
};
use axum::http::request::Parts;
use axum::http::{HeaderName, HeaderValue, Method, StatusCode};
use axum::response::Response;
use http_body_util::{BodyExt, Limited};
use hyper::server::conn::http1 as server;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use review_access::{Access, HostForm, forbid_storing_and_sniffing, forbidden};
use tokio::net::TcpListener;
use tokio::time;

use crate::files;
use crate::page::Page;
use crate::state::{Form, Refused};

const HTML: &str = "text/html; charset=utf-8";
const TEXT: &str = "text/plain; charset=utf-8";
const PAGE: &str = include_str!("page.html");
const PAGE_CSS: &str = include_str!("page.css");
const PAGE_JS: &str = include_str!("page.js");
const NOTICE: &str = include_str!("notice.html");
const HELPER: &str = concat!("\n<script>", include_str!("helper.js"), "</script>\n");
const FOREIGN_CSP: &str =
    "default-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";
const MAX_VERDICT: usize = 256 << 10;

fn page(status: StatusCode, content_type: &'static str, body: impl Into<Bytes>) -> Response {
    let mut response = Response::new(Body::from(body.into()));

    *response.status_mut() = status;
    response
        .headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static(content_type));

    response
}

fn not_found() -> Response {
    page(StatusCode::NOT_FOUND, TEXT, "not found")
}

fn missing(parts: &Parts) -> Response {
    let mut dests = parts.headers.get_all("sec-fetch-dest").iter();
    let in_frame = matches!((dests.next(), dests.next()), (Some(dest), None) if dest == "iframe");

    if parts.method != Method::GET || !in_frame {
        return not_found();
    }

    let path: String = parts
        .uri
        .path()
        .chars()
        .map(|c| if c.is_ascii_graphic() { c } else { '\u{FFFD}' })
        .collect();
    let mut target: String = path.chars().take(200).collect();

    if path.chars().nth(200).is_some() {
        target.push('…');
    }

    // Escaped after the cut, so no entity is cut in half.
    let target = target
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;");

    page(
        StatusCode::NOT_FOUND,
        HTML,
        NOTICE.replacen("{TARGET}", &target, 1),
    )
}

fn header(value: String) -> HeaderValue {
    HeaderValue::try_from(value).expect("labels and ports are plain ASCII")
}

impl Page {
    pub(crate) async fn serve(&'static self, listener: TcpListener) -> Result<()> {
        let router = Router::new().fallback(move |request: Request| self.handle(request));
        let mut server = server::Builder::new();

        server.timer(TokioTimer::new());

        loop {
            let Ok((conn, _)) = listener.accept().await else {
                // Out of descriptors or memory: wait for some to free up.
                time::sleep(Duration::from_millis(100)).await;
                continue;
            };
            let connection = server
                .serve_connection(TokioIo::new(conn), TowerToHyperService::new(router.clone()));

            tokio::spawn(async move {
                // A client that hangs up early is no failure of the server.
                let _ = connection.await;
            });
        }
    }

    async fn handle(&'static self, request: Request) -> Response {
        let (mut parts, body) = request.into_parts();
        let shell = self.review.site();

        let mut response = if let Some(form) = shell.form(&parts.headers) {
            let frame = self.frame.csp_source(&form);
            let mut response = self.shell(&form, parts, body).await;
            let headers = response.headers_mut();

            headers.insert(CONTENT_SECURITY_POLICY, header(format!("default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src {frame}; frame-src {frame}; form-action 'self'; base-uri 'none'; frame-ancestors 'none'")));
            // `no-referrer` would make the browser send `Origin: null` on the page's own
            // posts; only the token page, whose URL holds the token, keeps it.
            headers
                .entry(REFERRER_POLICY)
                .or_insert(HeaderValue::from_static("same-origin"));
            self.review.identify(&form, headers);
            response
        } else if let Some(form) = self.frame.form(&parts.headers) {
            let shell = shell.origin(&form);
            let frame = self.frame.csp_source(&form);
            let mut response = if let Some(uri) = self.frame.strip_prefix(&form, &parts.uri) {
                parts.uri = uri;
                self.frame(&parts)
            } else {
                forbidden()
            };
            let headers = response.headers_mut();

            headers.insert(CONTENT_SECURITY_POLICY, header(format!("default-src 'none'; script-src {frame} 'unsafe-inline'; style-src {frame} 'unsafe-inline'; img-src {frame} data: blob:; font-src {frame} data:; media-src {frame}; connect-src 'none'; form-action 'none'; base-uri 'none'; frame-src 'none'; frame-ancestors {shell}; sandbox allow-scripts; webrtc 'block'")));
            headers.insert(ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
            headers.insert(REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
            headers.insert(
                HeaderName::from_static("x-dns-prefetch-control"),
                HeaderValue::from_static("off"),
            );
            self.review.identify(&form, headers);
            response
        } else {
            let mut response = forbidden();

            response.headers_mut().insert(
                CONTENT_SECURITY_POLICY,
                HeaderValue::from_static(FOREIGN_CSP),
            );
            response
        };

        forbid_storing_and_sniffing(response.headers_mut());

        response
    }

    async fn shell(&self, form: &HostForm, mut parts: Parts, body: Body) -> Response {
        match self.review.check(form, &mut parts) {
            Access::Forbidden => return forbidden(),
            Access::TokenPage => return self.review.token_page(form, "Design review"),
            Access::Granted => {}
        }

        match (&parts.method, parts.uri.path()) {
            (&Method::GET, "/") => page(StatusCode::OK, HTML, PAGE),
            (&Method::GET, "/page.css") => {
                page(StatusCode::OK, "text/css; charset=utf-8", PAGE_CSS)
            }
            (&Method::GET, "/page.js") => {
                page(StatusCode::OK, "text/javascript; charset=utf-8", PAGE_JS)
            }
            (&Method::GET, "/__dr/state") => page(
                StatusCode::OK,
                "application/json",
                self.lock()
                    .view(&self.task, &self.frame.base(form))
                    .to_string(),
            ),
            (&Method::POST, "/__dr/verdict") => self.verdict(body).await,
            _ => not_found(),
        }
    }

    async fn verdict(&self, body: Body) -> Response {
        let Ok(body) = Limited::new(body, MAX_VERDICT).collect().await else {
            return page(
                StatusCode::PAYLOAD_TOO_LARGE,
                TEXT,
                "the verdict is larger than 256 KiB",
            );
        };
        let form: Form = match serde_json::from_slice(&body.to_bytes()).context("the verdict") {
            Ok(form) => form,
            Err(e) => return page(StatusCode::BAD_REQUEST, TEXT, format!("{e:#}")),
        };
        let decided = self.lock().decide(form);

        match decided {
            Ok(()) => {
                self.changed.notify_all();
                page(StatusCode::OK, TEXT, "ok")
            }
            Err(Refused::Invalid(reason)) => page(StatusCode::BAD_REQUEST, TEXT, reason),
            Err(Refused::Conflict(reason)) => page(StatusCode::CONFLICT, TEXT, reason),
        }
    }

    fn frame(&self, parts: &Parts) -> Response {
        let Some((revision, path)) = parts
            .uri
            .path()
            .strip_prefix("/r/")
            .and_then(|rest| rest.split_once('/'))
        else {
            return missing(parts);
        };
        let Some(content_type) = files::content_type(path) else {
            return missing(parts);
        };

        if parts.method != Method::GET {
            return not_found();
        }

        let dests: Vec<&HeaderValue> = parts.headers.get_all("sec-fetch-dest").iter().collect();
        let allowed = match dests.as_slice() {
            [dest] if dest.as_bytes() == b"document" => false,
            [dest] if path.ends_with(".html") => dest.as_bytes() == b"iframe",
            [dest] if path.ends_with(".svg") => dest.as_bytes() == b"image",
            [_] => true,
            // Fails closed: a request that names no single destination could be a page load.
            _ => false,
        };

        if !allowed {
            return page(StatusCode::FORBIDDEN, TEXT, "Forbidden.");
        }

        let canonical = !revision.starts_with('0') && revision.bytes().all(|b| b.is_ascii_digit());
        let Some(revision) = revision.parse::<u64>().ok().filter(|_| canonical) else {
            return missing(parts);
        };

        if !self.lock().has(revision) {
            return missing(parts);
        }

        let base = self.data.join("r").join(revision.to_string());

        match files::regular(&base, path).and_then(|file| fs::read(file).ok()) {
            Some(mut content) => {
                if content_type == HTML {
                    content.extend_from_slice(HELPER.as_bytes());
                }

                page(StatusCode::OK, content_type, content)
            }
            None => missing(parts),
        }
    }
}
