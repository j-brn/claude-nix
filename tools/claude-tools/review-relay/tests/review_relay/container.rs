use std::collections::BTreeMap;
use std::io::{BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use test_support::read_head;

use crate::fixture::ID;

/// A request as the container got it.
#[derive(Clone)]
pub struct Seen {
    pub line: String,
    pub headers: BTreeMap<String, String>,
    pub body: String,
}

/// The server of a review: it answers one request on each connection.
pub struct Container {
    pub port: u16,
    seen: Arc<Mutex<Vec<Seen>>>,
    stopped: Arc<AtomicBool>,
}

impl Container {
    /// Starts a server whose requests go to `answer`. The connection closes when that returns.
    pub fn start(answer: impl Fn(&Seen, &mut TcpStream) + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let stopped = Arc::new(AtomicBool::new(false));
        let answer = Arc::new(answer);
        let container = Self {
            port,
            seen: Arc::clone(&seen),
            stopped: Arc::clone(&stopped),
        };

        thread::spawn(move || {
            for conn in listener.incoming() {
                if stopped.load(Ordering::SeqCst) {
                    return;
                }

                let seen = Arc::clone(&seen);
                let answer = Arc::clone(&answer);

                thread::spawn(move || {
                    let mut conn = conn.unwrap();

                    if let Some(request) = read_request(&conn) {
                        seen.lock().unwrap().push(request.clone());
                        answer(&request, &mut conn);
                    }
                });
            }
        });

        container
    }

    /// A server that answers every request with the review's id and `text`.
    pub fn plain(text: &'static str) -> Self {
        Self::start(move |_, conn| reply(conn, "", text))
    }

    /// The requests so far.
    pub fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }

    /// The only request so far.
    pub fn only(&self) -> Seen {
        let mut seen = self.seen();

        assert_eq!(seen.len(), 1);

        seen.remove(0)
    }

    /// Closes the port. Connections that are open stay so.
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);

        // The listener only sees the flag at its next connection, and is gone after it.
        while TcpStream::connect((Ipv4Addr::LOCALHOST, self.port)).is_ok() {
            thread::yield_now();
        }
    }
}

impl Drop for Container {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Reads a whole request.
pub fn read_request(conn: &TcpStream) -> Option<Seen> {
    let mut reader = BufReader::new(conn);
    let (line, headers) = read_head(&mut reader)?;
    let length = headers
        .get("content-length")
        .map_or(0, |v| v.parse().unwrap());
    let mut body = vec![0; length];

    reader.read_exact(&mut body).ok()?;

    Some(Seen {
        line,
        headers,
        body: String::from_utf8(body).unwrap(),
    })
}

/// Writes a response with the review's id, the lines `headers` and `body`.
pub fn reply(conn: &mut TcpStream, headers: &str, body: &str) {
    let length = body.len();

    write!(
        conn,
        "HTTP/1.1 200 OK\r\nReview-Id: {ID}\r\nContent-Length: {length}\r\n{headers}\r\n{body}"
    )
    .unwrap();
}
