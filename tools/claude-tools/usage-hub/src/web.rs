//! The HTTP side of the hub: the hosts' listener behind the tokens, and that of the metrics.

use std::fmt::Display;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use anyhow::Error;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Extension, FromRequest, Path, Request, State};
use axum::http::header::{AUTHORIZATION, CONTENT_TYPE, WWW_AUTHENTICATE};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, put};
use hyper::server::conn::http1;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use tokio::net::TcpListener;
use tokio::sync::Semaphore;
use tokio::{task, time};
use usage_format::{DayName, Index, Invalid, MAX_BODY, Machine, TaskIndex, utc_date};

use crate::files::StoreError;
use crate::hub::Hub;
use crate::tokens::Caller;

const JSON: &str = "application/json";
const METRICS: &str = "text/plain; version=0.0.4; charset=utf-8";
const HEAD_TIMEOUT: Duration = Duration::from_secs(10);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const CONNECTION_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_HEAD: usize = 16 << 10;
const MAX_CONNECTIONS: usize = 32;

type Refusal = (StatusCode, String);

/// The routes of the hosts, all of which need a token.
pub fn usage_router(hub: &'static Hub) -> Router {
    Router::new()
        .route("/v1/usage/index", get(index))
        .route("/v1/usage/days/{day}", put(put_day))
        .route("/v1/usage/days/{machine}/{day}", get(day))
        .route("/v1/usage/limits", put(put_limits))
        .route("/v1/usage/tasks/index", get(task_index))
        .route("/v1/usage/tasks/{day}", put(put_task_day))
        .route("/v1/usage/task-names", put(put_task_names))
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .layer(middleware::from_fn_with_state(hub, authenticate))
        .with_state(hub)
}

/// The route of the metrics, which needs no token.
pub fn metrics_router(hub: &'static Hub) -> Router {
    Router::new()
        .route("/metrics", get(metrics))
        .with_state(hub)
}

/// Serves `router` on `listener` for as long as the program runs, one request per connection.
pub async fn serve(listener: TcpListener, router: Router) {
    let slots = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    let mut server = http1::Builder::new();

    server
        .timer(TokioTimer::new())
        .header_read_timeout(HEAD_TIMEOUT)
        .keep_alive(false)
        .max_buf_size(MAX_HEAD);

    loop {
        let slot = Arc::clone(&slots)
            .acquire_owned()
            .await
            .expect("the semaphore is never closed");
        let Ok((conn, _)) = listener.accept().await else {
            // Out of descriptors or memory: wait for some to free up.
            time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        let service = TowerToHyperService::new(router.clone());
        let connection = server.serve_connection(TokioIo::new(conn), service);

        tokio::spawn(async move {
            // A client that hangs up early or never reads is no failure of the server.
            let _ = time::timeout(CONNECTION_TIMEOUT, connection).await;

            drop(slot);
        });
    }
}

async fn authenticate(
    State(hub): State<&'static Hub>,
    mut request: Request,
    next: Next,
) -> Response {
    let caller = bearer(request.headers()).and_then(|token| hub.tokens.caller(token));
    let Some(caller) = caller else {
        let headers = [(WWW_AUTHENTICATE, "Bearer")];

        return (StatusCode::UNAUTHORIZED, headers, "unknown token").into_response();
    };

    request.extensions_mut().insert(caller);

    time::timeout(REQUEST_TIMEOUT, next.run(request))
        .await
        // A host gives a day up after a 4xx, and tries it again after a 5xx.
        .unwrap_or_else(|_| (StatusCode::SERVICE_UNAVAILABLE, "too slow").into_response())
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
}

async fn index(
    State(hub): State<&'static Hub>,
    Extension(caller): Extension<&'static Caller>,
) -> Result<Response, Refusal> {
    let index = Index {
        caller: caller.machine.clone(),
        machines: blocking(|| hub.index()).await,
    };
    let json = serde_json::to_vec(&index).map_err(|e| failed("writing the index", e))?;

    Ok(([(CONTENT_TYPE, JSON)], json).into_response())
}

async fn put_day(
    State(hub): State<&'static Hub>,
    Extension(caller): Extension<&'static Caller>,
    Path(day): Path<String>,
    request: Request,
) -> Result<StatusCode, Refusal> {
    let day = storable(&day)?;

    store(caller, request, day, move |body| {
        hub.days.put(&caller.machine, day, body)
    })
    .await
}

async fn put_limits(
    State(hub): State<&'static Hub>,
    Extension(caller): Extension<&'static Caller>,
    request: Request,
) -> Result<StatusCode, Refusal> {
    store(caller, request, "the limits", |body| {
        hub.limits.put(&caller.machine, body)
    })
    .await
}

async fn task_index(
    State(hub): State<&'static Hub>,
    Extension(caller): Extension<&'static Caller>,
) -> Result<Response, Refusal> {
    let stored = blocking(|| hub.task_days.index().remove(&caller.machine)).await;
    let index = TaskIndex {
        days: stored.map(|stored| stored.days).unwrap_or_default(),
    };
    let json = serde_json::to_vec(&index).map_err(|e| failed("writing the task index", e))?;

    Ok(([(CONTENT_TYPE, JSON)], json).into_response())
}

async fn put_task_day(
    State(hub): State<&'static Hub>,
    Extension(caller): Extension<&'static Caller>,
    Path(day): Path<String>,
    request: Request,
) -> Result<StatusCode, Refusal> {
    let day = storable(&day)?;

    store(
        caller,
        request,
        format!("the tasks on {day}"),
        move |body| hub.task_days.put(&caller.machine, day, body),
    )
    .await
}

async fn put_task_names(
    State(hub): State<&'static Hub>,
    Extension(caller): Extension<&'static Caller>,
    request: Request,
) -> Result<StatusCode, Refusal> {
    store(caller, request, "the task names", |body| {
        hub.task_names.put(&caller.machine, body)
    })
    .await
}

fn storable(day: &str) -> Result<DayName, Refusal> {
    let today = utc_date(SystemTime::now().into());

    day.parse()
        .and_then(|day: DayName| day.until_tomorrow(today))
        .map_err(bad_request)
}

async fn store(
    caller: &'static Caller,
    request: Request,
    what: impl Display + Send + 'static,
    put: impl FnOnce(&[u8]) -> Result<(), StoreError> + Send + 'static,
) -> Result<StatusCode, Refusal> {
    let upload = caller.start_upload().await;
    let body = Bytes::from_request(request, &())
        .await
        .map_err(|e| (e.status(), e.body_text()))?;

    blocking(move || {
        let stored = put(&body);

        // In this order, so that no upload starts while the body of the last one is still held.
        drop(body);
        drop(upload);

        stored.map_err(|e| refused(format_args!("storing {what} of {}", caller.machine), e))
    })
    .await?;

    Ok(StatusCode::NO_CONTENT)
}

async fn day(
    State(hub): State<&'static Hub>,
    Path((machine, day)): Path<(String, String)>,
) -> Result<Response, Refusal> {
    let machine = Machine::new(machine).map_err(bad_request)?;
    let day: DayName = day.parse().map_err(bad_request)?;
    let bytes = blocking(move || {
        hub.days
            .read(&machine, day)
            .map_err(|e| failed(format_args!("reading {day} of {machine}"), e))
    })
    .await?
    .ok_or_else(|| (StatusCode::NOT_FOUND, "no such day".to_owned()))?;

    Ok(([(CONTENT_TYPE, JSON)], bytes).into_response())
}

async fn metrics(State(hub): State<&'static Hub>) -> Response {
    ([(CONTENT_TYPE, METRICS)], hub.metrics().await).into_response()
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    task::spawn_blocking(work)
        .await
        .expect("the work never panics")
}

fn bad_request(reason: Invalid) -> Refusal {
    (StatusCode::BAD_REQUEST, reason.to_string())
}

fn refused(operation: impl Display, error: StoreError) -> Refusal {
    match error {
        StoreError::Invalid(reason) => (StatusCode::UNPROCESSABLE_ENTITY, reason.to_string()),
        StoreError::Io(_) => failed(operation, error),
    }
}

fn failed(operation: impl Display, error: impl Into<Error>) -> Refusal {
    eprintln!("claude-usage-hub: {operation}: {:#}", error.into());

    (
        StatusCode::INTERNAL_SERVER_ERROR,
        "internal error".to_owned(),
    )
}
