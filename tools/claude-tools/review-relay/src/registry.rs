//! The reviews that the relay knows: whose they are, their frame labels and their free tunnel
//! connections.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use axum::http::StatusCode;
use tokio::io::AsyncReadExt;
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore, oneshot};
use tokio::time::{self, Instant};
use usage_format::{Machine, Sha256Hex};

use crate::http::Refusal;
use crate::tunnel::{self, Id, Label, MAX_CONNECTIONS, MAX_REVIEWS, Stream};

/// Room for the images of a page, which a browser asks for about 100 at a time.
const MAX_WAITING: usize = 128;
/// The most requests of browsers to a machine, each until the browser's connection ends. Fewer than
/// a listener has connections, so that no machine takes them all.
const MAX_REQUESTS: usize = 256;
/// Longer than the 5 minutes after which the host replaces a spare.
const MAX_IDLE: Duration = Duration::from_secs(6 * 60);
/// How long a review without a connection is still registered.
const REGISTERED: Duration = Duration::from_secs(20);
/// How long after its last connection its id and label stay with its machine.
const BOUND: Duration = Duration::from_secs(24 * 60 * 60);
/// How many reviews of a machine that have no connection stay bound to it.
const MAX_UNCONNECTED: usize = 64;
const SPARE_TIMEOUT: Duration = Duration::from_secs(4);

/// Where a free connection sends itself once the host has connected it to the container.
type Taker = oneshot::Sender<(Stream, Slot)>;

struct Review {
    machine: Machine,
    label: Option<Label>,
    connections: usize,
    /// When the last connection closed; it counts only while there is none.
    last_closed: Instant,
    /// The newest is last.
    spares: Vec<oneshot::Sender<Taker>>,
    arrived: Arc<Notify>,
    waiting: Arc<Semaphore>,
    /// Shared by all reviews of the machine.
    requests: Arc<Semaphore>,
}

impl Review {
    fn registered(&self) -> bool {
        self.connections > 0 || self.last_closed.elapsed() < REGISTERED
    }
}

/// The machines with a token, and their reviews.
pub struct Registry {
    machines: BTreeMap<Sha256Hex, Machine>,
    requests: BTreeMap<Machine, Arc<Semaphore>>,
    reviews: Mutex<BTreeMap<Id, Review>>,
}

/// The place of one connection among those of its review, which is free again when it is dropped.
pub struct Slot {
    registry: &'static Registry,
    id: Id,
}

/// A connection that the host has connected to the review's container.
pub struct Tunnel {
    pub stream: Stream,
    pub slot: Slot,
    /// The place of the request among those of the machine.
    pub permit: OwnedSemaphorePermit,
}

impl Registry {
    pub fn new(machines: BTreeMap<Sha256Hex, Machine>) -> Self {
        let requests = machines
            .values()
            .map(|machine| (machine.clone(), Arc::new(Semaphore::new(MAX_REQUESTS))))
            .collect();

        Self {
            machines,
            requests,
            reviews: Mutex::default(),
        }
    }

    /// The machine that `token` belongs to.
    pub fn machine(&self, token: &str) -> Option<&Machine> {
        self.machines.get(&Sha256Hex::of(token.as_bytes()))
    }

    /// Takes a place for a connection of the review `id`. As long as the id is bound, it belongs to
    /// the first machine and has the first label that it was registered with.
    pub fn register(
        &'static self,
        machine: &Machine,
        id: Id,
        label: Option<Label>,
    ) -> Result<Slot, Refusal> {
        let mut reviews = self.reviews();
        let mut connections = 0;

        if let Some(review) = reviews.get(&id) {
            if review.machine != *machine || review.label != label {
                return Err((StatusCode::CONFLICT, "the review is registered otherwise"));
            }

            connections = review.connections;
        } else if label.is_some() && reviews.values().any(|r| r.label == label) {
            return Err((StatusCode::CONFLICT, "another review has the frame label"));
        }

        let connected = |r: &&Review| r.machine == *machine && r.connections > 0;

        if connections == 0 && reviews.values().filter(connected).count() >= MAX_REVIEWS {
            return Err((StatusCode::TOO_MANY_REQUESTS, "too many reviews"));
        }

        if connections >= MAX_CONNECTIONS {
            return Err((StatusCode::TOO_MANY_REQUESTS, "too many connections"));
        }

        let review = reviews.entry(id.clone()).or_insert_with(|| Review {
            machine: machine.clone(),
            label,
            connections,
            last_closed: Instant::now(),
            spares: Vec::new(),
            arrived: Arc::default(),
            waiting: Arc::new(Semaphore::new(MAX_WAITING)),
            requests: Arc::clone(&self.requests[machine]),
        });

        review.connections += 1;
        forget_oldest(&mut reviews, machine);

        Ok(Slot { registry: self, id })
    }

    /// Whether `id` is registered.
    pub fn knows(&self, id: &Id) -> bool {
        self.reviews().get(id).is_some_and(Review::registered)
    }

    /// The registered review with the frame label `label`.
    pub fn labelled(&self, label: &Label) -> Option<Id> {
        self.reviews()
            .iter()
            .find(|(_, review)| review.label.as_ref() == Some(label) && review.registered())
            .map(|(id, _)| id.clone())
    }

    /// A connection to the container of `id`, over the newest spare whose host answers. `None`
    /// when there is none for 4 seconds, or at once when too many requests wait or the machine has
    /// [`MAX_REQUESTS`].
    pub async fn connect(&self, id: &Id) -> Option<Tunnel> {
        let (arrived, waiting, requests) = {
            let reviews = self.reviews();
            let review = reviews.get(id)?;

            (
                Arc::clone(&review.arrived),
                Arc::clone(&review.waiting),
                Arc::clone(&review.requests),
            )
        };
        let _turn = waiting.try_acquire().ok()?;
        let permit = requests.try_acquire_owned().ok()?;
        let connect = async {
            loop {
                let next = arrived.notified();
                let spare = self.reviews().get_mut(id).and_then(|r| r.spares.pop());
                let Some(spare) = spare else {
                    next.await;
                    continue;
                };
                let (taker, taken) = oneshot::channel();

                if spare.send(taker).is_ok()
                    && let Ok(connected) = taken.await
                {
                    return connected;
                }
            }
        };

        let (stream, slot) = time::timeout(SPARE_TIMEOUT, connect).await.ok()?;

        Some(Tunnel {
            stream,
            slot,
            permit,
        })
    }

    /// The reviews that are registered or still bound to their machine.
    fn reviews(&self) -> MutexGuard<'_, BTreeMap<Id, Review>> {
        let mut reviews = self.reviews.lock().expect("no holder of the lock panics");

        reviews.retain(|_, r| r.connections > 0 || r.last_closed.elapsed() < BOUND);

        reviews
    }
}

/// Drops the oldest reviews of `machine` that have no connection and are too many to stay bound.
fn forget_oldest(reviews: &mut BTreeMap<Id, Review>, machine: &Machine) {
    let mut unconnected: Vec<_> = reviews
        .iter()
        .filter(|(_, r)| r.machine == *machine && r.connections == 0)
        .map(|(id, r)| (r.last_closed, id.clone()))
        .collect();

    unconnected.sort();

    for (_, id) in unconnected.iter().rev().skip(MAX_UNCONNECTED) {
        reviews.remove(id);
    }
}

impl Slot {
    /// Offers `stream` to requests until one takes it, the host closes it or it is too old.
    pub async fn keep_spare(self, mut stream: Stream) {
        let taken = self.offer();
        let taker = tokio::select! {
            taker = taken => taker.ok(),
            // The host says nothing before it is asked, so this is a close or a fault.
            _ = stream.read_u8() => None,
            () = time::sleep(MAX_IDLE) => None,
        };

        if let Some(taker) = taker
            && tunnel::open(&mut stream).await.is_ok()
        {
            // Without a receiver the request is gone, and the connection ends with this.
            let _ = taker.send((stream, self));
        }
    }

    fn offer(&self) -> oneshot::Receiver<Taker> {
        let (spare, taken) = oneshot::channel();

        if let Some(review) = self.registry.reviews().get_mut(&self.id) {
            review.spares.push(spare);
            review.arrived.notify_waiters();
        }

        taken
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        if let Some(review) = self.registry.reviews().get_mut(&self.id) {
            review.connections -= 1;
            review.last_closed = Instant::now();
            review.spares.retain(|spare| !spare.is_closed());
        }
    }
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use axum::http::Request;
    use hyper::client::conn::http1 as client;
    use hyper::upgrade;
    use hyper_util::rt::TokioIo;
    use tokio::io::AsyncWriteExt;

    use super::*;

    const LATER: Duration = Duration::from_secs(21);

    fn registry() -> (&'static Registry, Machine, Machine) {
        let machines = ["one", "two"].map(|name| Machine::new(name).unwrap());
        let hashes = machines
            .iter()
            .map(|m| (Sha256Hex::of(m.as_str().as_bytes()), m.clone()))
            .collect();
        let registry = Box::leak(Box::new(Registry::new(hashes)));
        let [one, two] = machines;

        (registry, one, two)
    }

    async fn stream() -> Stream {
        let (relay, mut host) = tokio::io::duplex(1024);
        let (mut sender, connection) = client::handshake(TokioIo::new(relay)).await.unwrap();

        tokio::spawn(connection.with_upgrades());

        let answer = async {
            // An answer before the request would be an error.
            host.read_u8().await.unwrap();
            host.write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: x\r\n\r\n")
                .await
                .unwrap();
        };
        let request = sender.send_request(Request::new(Body::empty()));
        let (response, ()) = tokio::join!(request, answer);

        TokioIo::new(upgrade::on(response.unwrap()).await.unwrap())
    }

    /// Lets `count` requests wait for a connection of the review `n`.
    async fn wait_for(registry: &'static Registry, n: usize, count: usize) {
        for _ in 0..count {
            tokio::spawn(async move { registry.connect(&id(n)).await.is_some() });
        }

        // Time is paused, so this ends only once all of them wait.
        time::sleep(Duration::from_millis(1)).await;
    }

    fn id(n: usize) -> Id {
        Id::try_from(format!("{n:016x}")).unwrap()
    }

    fn label(n: usize) -> Option<Label> {
        Some(Label::try_from(format!("{n:032x}")).unwrap())
    }

    #[tokio::test(start_paused = true)]
    async fn an_id_and_its_label_stay_with_their_machine_for_a_day() {
        let (registry, one, two) = registry();
        let status = |machine, n, l| {
            registry
                .register(machine, id(n), label(l))
                .map(|_| ())
                .err()
        };
        let conflict = |refusal: Option<Refusal>| refusal.unwrap().0 == StatusCode::CONFLICT;

        assert!(status(&one, 1, 1).is_none());
        assert!(registry.knows(&id(1)));
        assert!(conflict(status(&one, 1, 2)));

        time::advance(LATER).await;
        assert!(!registry.knows(&id(1)));
        assert!(registry.labelled(&label(1).unwrap()).is_none());
        assert!(conflict(status(&two, 1, 1)));
        assert!(conflict(status(&two, 2, 1)));

        assert!(conflict(status(&one, 1, 2)));
        assert!(conflict(status(&one, 2, 1)));

        assert!(status(&one, 1, 1).is_none());
        assert!(registry.labelled(&label(1).unwrap()) == Some(id(1)));

        time::advance(BOUND).await;
        assert!(status(&two, 1, 2).is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn a_machine_keeps_64_reviews_without_a_connection() {
        let (registry, one, two) = registry();
        let _oldest = registry.register(&one, id(0), None).ok().unwrap();

        time::advance(Duration::from_millis(1)).await;

        for n in 1..70 {
            assert!(registry.register(&one, id(n), None).is_ok());
            time::advance(Duration::from_millis(1)).await;
        }

        assert!(registry.register(&two, id(4), None).is_ok());
        assert!(registry.register(&two, id(5), None).is_err());
        assert!(registry.knows(&id(0)));
    }

    #[tokio::test(start_paused = true)]
    async fn a_waiting_request_notices_a_registration_after_a_pause() {
        let (registry, one, _) = registry();

        drop(registry.register(&one, id(1), None).ok().unwrap());
        time::advance(Duration::from_secs(18)).await;

        let request = tokio::spawn(async move { registry.connect(&id(1)).await.is_some() });

        time::sleep(Duration::from_secs(3)).await;

        let slot = registry.register(&one, id(1), None).ok().unwrap();
        let taken = time::timeout(Duration::from_millis(500), slot.offer()).await;

        assert!(matches!(taken, Ok(Ok(_))));
        request.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn a_request_without_a_connection_ends_before_a_page_gives_up() {
        let (registry, one, _) = registry();
        let _slot = registry.register(&one, id(1), None).ok().unwrap();
        let start = Instant::now();

        assert!(registry.connect(&id(1)).await.is_none());
        assert!((4..5).contains(&start.elapsed().as_secs()));
    }

    #[tokio::test(start_paused = true)]
    async fn at_most_128_requests_wait_for_a_connection() {
        let (registry, one, _) = registry();
        let _slot = registry.register(&one, id(1), None).ok().unwrap();

        wait_for(registry, 1, MAX_WAITING).await;

        let start = Instant::now();

        assert!(registry.connect(&id(1)).await.is_none());
        assert_eq!(start.elapsed(), Duration::ZERO);
    }

    #[tokio::test(start_paused = true)]
    async fn a_machine_has_at_most_256_requests() {
        let (registry, one, two) = registry();
        let slot = registry.register(&one, id(1), None).ok().unwrap();
        let _slots = [(&one, 2), (&one, 3), (&two, 4)]
            .map(|(machine, n)| registry.register(machine, id(n), None).ok().unwrap());
        let host = async {
            let taker = slot.offer().await.unwrap();

            assert!(taker.send((stream().await, slot)).is_ok());
        };
        let first = id(1);
        let (tunnel, ()) = tokio::join!(registry.connect(&first), host);

        assert!(tunnel.is_some());
        wait_for(registry, 1, MAX_WAITING).await;
        wait_for(registry, 2, MAX_WAITING - 1).await;

        let start = Instant::now();

        assert!(registry.connect(&id(3)).await.is_none());
        assert_eq!(start.elapsed(), Duration::ZERO);
        assert!(registry.connect(&id(4)).await.is_none());
        assert_eq!(start.elapsed(), SPARE_TIMEOUT);

        // The others have given up by now, but a connected request counts on.
        assert_eq!(registry.requests[&one].available_permits(), 255);
        drop(tunnel);
        assert_eq!(registry.requests[&one].available_permits(), 256);
    }
}
