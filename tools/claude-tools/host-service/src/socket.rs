//! The unix socket a host service listens on, its connections, and the signals that end it.

use std::os::fd::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use std::{fs, io, thread};

use nix::errno::Errno;
use nix::sys::socket::{MsgFlags, recv};
use nix::sys::stat::{Mode, umask};
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};

/// Whether the peer of `conn` has closed it or it failed; pending data or none yet means
/// the peer is still there. Reads nothing.
pub fn gone(conn: &UnixStream) -> bool {
    let peeked = recv(
        conn.as_raw_fd(),
        &mut [0; 1],
        MsgFlags::MSG_PEEK | MsgFlags::MSG_DONTWAIT,
    );

    !matches!(peeked, Ok(1..) | Err(Errno::EAGAIN))
}

/// Binds a private socket at `path`, replacing a stale one, and returns it with the
/// [`shutdown_signals`] stream, installed first so an early signal still shuts down cleanly.
///
/// # Errors
///
/// Fails when the handlers, removing the stale socket or the bind fails.
pub fn listen(path: &Path) -> io::Result<(UnixListener, UnixStream)> {
    umask(Mode::from_bits_truncate(0o077));

    let wake = shutdown_signals()?;

    remove_socket(path)?;

    Ok((UnixListener::bind(path)?, wake))
}

/// Removes the socket at `path`; a missing one is not an error.
///
/// # Errors
///
/// Fails when the removal fails for any other reason.
pub fn remove_socket(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// A host service whose connections [`accept`] serves.
pub trait Server: Sync {
    /// Serves one connection on a thread of its own.
    fn handle(&'static self, conn: UnixStream);

    /// Answers a connection over the limit on the accepting thread before it is closed.
    fn overloaded(&self, conn: UnixStream);

    /// Reports a connection dropped because its thread could not be created.
    fn spawn_failed(&self, e: &io::Error);
}

struct Slot(Arc<AtomicUsize>);

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Accepts connections on `listener` on a new thread and hands each to `server` on a thread
/// of its own, at most `limit` at once; the ones over that go to [`Server::overloaded`].
///
/// # Errors
///
/// Fails when the accepting thread cannot be created.
pub fn accept(
    server: &'static impl Server,
    listener: UnixListener,
    limit: usize,
) -> io::Result<()> {
    let open = Arc::new(AtomicUsize::new(0));

    spawn(move || {
        for conn in listener.incoming() {
            let Ok(conn) = conn else {
                // Out of descriptors or memory: wait for some to free up.
                thread::sleep(Duration::from_millis(100));
                continue;
            };
            let slot = Slot(Arc::clone(&open));

            if open.fetch_add(1, Ordering::SeqCst) >= limit {
                drop(slot);
                server.overloaded(conn);
                continue;
            }

            let handled = spawn(move || {
                let _slot = slot;

                server.handle(conn);
            });

            if let Err(e) = handled {
                server.spawn_failed(&e);
            }
        }
    })
}

/// Installs handlers for SIGTERM, SIGHUP and SIGINT and returns a stream that
/// becomes readable once one of them arrives.
///
/// # Errors
///
/// Fails when the stream pair or a handler fails.
pub fn shutdown_signals() -> io::Result<UnixStream> {
    let (wake, waker) = UnixStream::pair()?;

    for signal in [SIGTERM, SIGHUP, SIGINT] {
        signal_hook::low_level::pipe::register(signal, waker.try_clone()?)?;
    }

    Ok(wake)
}

/// Runs `task` on a new thread, reporting a failed spawn instead of panicking.
///
/// # Errors
///
/// Fails when the thread cannot be created.
pub fn spawn(task: impl FnOnce() + Send + 'static) -> io::Result<()> {
    thread::Builder::new().spawn(task).map(drop)
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::Shutdown;
    use std::{env, process};

    use super::*;

    #[test]
    fn gone_only_once_the_peer_closed() {
        let (conn, mut peer) = UnixStream::pair().unwrap();

        assert!(!gone(&conn));
        peer.write_all(b"x").unwrap();
        assert!(!gone(&conn));

        let mut byte = [0; 1];

        (&conn).read_exact(&mut byte).unwrap();
        assert_eq!(&byte, b"x");

        let (conn, peer) = UnixStream::pair().unwrap();

        // A concurrent spawn may still hold a copy of the fd between fork and exec.
        peer.shutdown(std::net::Shutdown::Both).unwrap();
        drop(peer);
        assert!(gone(&conn));
    }

    struct Held;

    impl Server for Held {
        fn handle(&'static self, mut conn: UnixStream) {
            conn.write_all(b"ok").unwrap();
            io::copy(&mut conn, &mut io::sink()).unwrap();
        }

        fn overloaded(&self, mut conn: UnixStream) {
            conn.write_all(b"full").unwrap();
        }

        fn spawn_failed(&self, e: &io::Error) {
            panic!("thread: {e}");
        }
    }

    #[test]
    fn accept_refuses_connections_over_the_limit_until_one_closes() {
        let path = env::current_exe()
            .unwrap()
            .with_file_name(format!("accept-{}.sock", process::id()));
        let reply = |conn: &mut UnixStream| {
            let mut reply = String::new();

            conn.read_to_string(&mut reply).unwrap();
            reply
        };

        remove_socket(&path).unwrap();
        accept(&Held, UnixListener::bind(&path).unwrap(), 1).unwrap();

        let mut first = UnixStream::connect(&path).unwrap();
        let mut over = UnixStream::connect(&path).unwrap();

        first.read_exact(&mut [0; 2]).unwrap();
        assert_eq!(reply(&mut over), "full");

        drop(first);

        let freed = (0..100).any(|_| {
            let mut conn = UnixStream::connect(&path).unwrap();

            conn.shutdown(Shutdown::Write).unwrap();

            reply(&mut conn) == "ok" || {
                thread::sleep(Duration::from_millis(10));
                false
            }
        });

        remove_socket(&path).unwrap();
        assert!(freed);
    }
}
