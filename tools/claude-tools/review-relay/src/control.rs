//! The reviews of this machine: the loopback API that registers them, and the file that keeps
//! them over a restart.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::ops::RangeInclusive;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{self, DefaultBodyLimit, Request, State};
use axum::http::header::{AUTHORIZATION, HOST};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::{self, Next};
use axum::response::Response;
use axum::routing::put;
use serde::{Deserialize, Serialize};
use tokio::task::{self, JoinSet};
use tokio::time;

use crate::dial::{Dialer, Review, now};
use crate::http::Refusal;
use crate::tunnel::{Id, Label, MAX_REVIEWS};

const MAX_BODY: usize = 1 << 10;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const LIFETIME: u64 = 24 * 60 * 60;
const SAVE_INTERVAL: Duration = Duration::from_secs(10 * 60);

const BAD_ID: Refusal = (StatusCode::BAD_REQUEST, "invalid id");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Registration {
    port: u16,
    frame: Option<Label>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    id: Id,
    port: u16,
    frame: Option<Label>,
    last_used: u64,
}

struct Entry {
    review: Arc<Review>,
    _spares: JoinSet<()>,
}

/// The registered reviews.
pub struct Reviews {
    pub dialer: Dialer,
    ports: RangeInclusive<u16>,
    state_file: PathBuf,
    entries: Mutex<BTreeMap<Id, Entry>>,
}

impl Reviews {
    pub fn new(dialer: Dialer, ports: RangeInclusive<u16>, state_file: PathBuf) -> Self {
        Self {
            dialer,
            ports,
            state_file,
            entries: Mutex::default(),
        }
    }

    /// Registers the reviews of the state file. What cannot be read or is not valid is named on
    /// stderr and left out.
    pub fn load(&'static self) {
        let saved = match read(&self.state_file) {
            Ok(saved) => saved,
            Err(e) => {
                eprintln!("claude-review-relay: reading the state file: {e}");
                return;
            }
        };

        for saved in saved.into_iter().filter(|s| lives(s.last_used)) {
            let id = saved.id.clone();

            if let Err((_, reason)) = self.register(saved) {
                eprintln!("claude-review-relay: skipped the saved review {id}: {reason}");
            }
        }
    }

    /// Ends reviews that nobody uses, and saves the times of the last use, for as long as the
    /// program runs.
    pub async fn maintain(&self) {
        loop {
            time::sleep(SAVE_INTERVAL).await;

            let mut entries = self.entries();

            if entries.is_empty() {
                continue;
            }

            entries.retain(|_, entry| lives(entry.review.last_used()));
            self.save(&entries);
        }
    }

    /// Ends `review`, unless another has taken its place or it is on another port by now.
    pub fn end(&self, review: &Arc<Review>, port: u16) {
        let mut entries = self.entries();
        let current = entries.get(&review.id);

        if current.is_some_and(|e| Arc::ptr_eq(&e.review, review)) && review.port() == port {
            entries.remove(&review.id);
            self.save(&entries);
        }
    }

    /// Adds a review or renews it, and returns it and whether it is new.
    fn register(&'static self, new: Saved) -> Result<(Arc<Review>, bool), Refusal> {
        if !self.ports.contains(&new.port) {
            return Err((StatusCode::BAD_REQUEST, "the port is outside the range"));
        }

        let mut entries = self.entries();

        if let Some(Entry { review, .. }) = entries.get(&new.id) {
            if review.frame != new.frame {
                return Err((StatusCode::CONFLICT, "the review has another frame"));
            }

            review.renew(new.port);
            self.save(&entries);

            return Ok((Arc::clone(review), false));
        }

        if entries.len() >= MAX_REVIEWS {
            return Err((StatusCode::TOO_MANY_REQUESTS, "too many reviews"));
        }

        let last_used = new.last_used.min(now());
        let review = Arc::new(Review::new(new.id.clone(), new.frame, new.port, last_used));
        let entry = Entry {
            review: Arc::clone(&review),
            _spares: review.keep_spares(self),
        };

        entries.insert(new.id, entry);
        self.save(&entries);

        Ok((review, true))
    }

    /// [`Reviews::register`], where reviews whose containers are gone make room for the new one.
    async fn register_with_room(&'static self, new: Saved) -> Result<(Arc<Review>, bool), Refusal> {
        match self.register(new.clone()) {
            Err((StatusCode::TOO_MANY_REQUESTS, _)) => {}
            registered => return registered,
        }

        let mut probes: JoinSet<_> = self
            .entries()
            .values()
            .map(|entry| Arc::clone(&entry.review))
            .map(|review| async move { drop(review.reach(self).await) })
            .collect();

        while probes.join_next().await.is_some() {}

        self.register(new)
    }

    /// Saves even without the review, so that a repeated removal tells whether the file is current.
    fn remove(&self, id: &Id) -> bool {
        let mut entries = self.entries();

        entries.remove(id);
        self.save(&entries)
    }

    fn entries(&self) -> MutexGuard<'_, BTreeMap<Id, Entry>> {
        self.entries.lock().expect("no holder of the lock panics")
    }

    /// Returns whether the file was written, and logs a failure. Only a removal has to report it:
    /// otherwise the reviews merely end with the program.
    fn save(&self, entries: &BTreeMap<Id, Entry>) -> bool {
        let saved: Vec<Saved> = entries
            .values()
            .map(|Entry { review, .. }| Saved {
                id: review.id.clone(),
                port: review.port(),
                frame: review.frame.clone(),
                last_used: review.last_used(),
            })
            .collect();

        task::block_in_place(|| write(&self.state_file, &saved))
            .inspect_err(|e| eprintln!("claude-review-relay: writing the state file: {e}"))
            .is_ok()
    }
}

fn lives(last_used: u64) -> bool {
    last_used.saturating_add(LIFETIME) > now()
}

fn read(path: &Path) -> io::Result<Vec<Saved>> {
    // The message of serde_json could repeat a label.
    serde_json::from_slice(&fs::read(path)?)
        .map_err(|e| io::Error::other(format!("invalid at column {}", e.column())))
}

fn write(path: &Path, saved: &[Saved]) -> io::Result<()> {
    let unfinished = path.with_extension("new");

    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&unfinished)?
        .write_all(&serde_json::to_vec(saved)?)?;
    fs::rename(&unfinished, path)
}

struct Control {
    reviews: &'static Reviews,
    host: String,
}

/// The routes of the loopback API on `port`.
pub fn router(reviews: &'static Reviews, port: u16) -> Router {
    let control = Arc::new(Control {
        reviews,
        host: format!("127.0.0.1:{port}"),
    });

    Router::new()
        .route("/v1/reviews/{id}", put(put_review).delete(delete_review))
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .layer(middleware::from_fn_with_state(
            Arc::clone(&control),
            authorize,
        ))
        .with_state(control)
}

/// Admits a request that names this API as its host and has the bearer of the jails. The bearer
/// is no secret; with it a page in a browser needs a permission that it does not get here.
async fn authorize(
    State(control): State<Arc<Control>>,
    request: Request,
    next: Next,
) -> Result<Response, Refusal> {
    let only = |headers: &HeaderMap, name, value: &str| {
        let mut values = headers.get_all(name).iter();

        values.next().is_some_and(|v| v == value) && values.next().is_none()
    };

    if !only(request.headers(), HOST, &control.host) {
        return Err((StatusCode::FORBIDDEN, "wrong host"));
    }

    if !only(request.headers(), AUTHORIZATION, "Bearer claude-jail") {
        return Err((StatusCode::UNAUTHORIZED, "wrong bearer"));
    }

    time::timeout(REQUEST_TIMEOUT, next.run(request))
        .await
        .map_err(|_| (StatusCode::REQUEST_TIMEOUT, "too slow"))
}

async fn put_review(
    State(control): State<Arc<Control>>,
    extract::Path(id): extract::Path<String>,
    body: Bytes,
) -> Result<StatusCode, Refusal> {
    let id = Id::try_from(id).map_err(|_| BAD_ID)?;
    let Registration { port, frame } = serde_json::from_slice(&body)
        .map_err(|_| (StatusCode::BAD_REQUEST, "invalid registration"))?;
    let last_used = now();
    let reviews = control.reviews;
    let (review, new) = reviews
        .register_with_room(Saved {
            id,
            port,
            frame,
            last_used,
        })
        .await?;
    // On its own, so that a caller that hangs up does not leave a review it takes for refused.
    let connected = tokio::spawn(async move {
        let connected = review.connected().await;

        if new && !connected {
            reviews.end(&review, port);
        }

        connected
    });

    if connected.await.expect("the task never panics") {
        Ok(StatusCode::OK)
    } else {
        Err((StatusCode::SERVICE_UNAVAILABLE, "the relay does not answer"))
    }
}

async fn delete_review(
    State(control): State<Arc<Control>>,
    extract::Path(id): extract::Path<String>,
) -> Result<StatusCode, Refusal> {
    let id = Id::try_from(id).map_err(|_| BAD_ID)?;

    if control.reviews.remove(&id) {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            "the state file could not be written",
        ))
    }
}
