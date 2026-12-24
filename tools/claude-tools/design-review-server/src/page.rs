//! The page: its state behind one lock, and when it ends.

use std::path::PathBuf;
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::Duration;
use std::{process, thread};

use review_access::Review;

use crate::state::State;

const LIFETIME: Duration = Duration::from_secs(24 * 60 * 60);
const CLOSE_TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) struct Page {
    pub(crate) review: Review,
    pub(crate) frame: String,
    pub(crate) task: String,
    pub(crate) data: PathBuf,
    pub(crate) socket: PathBuf,
    pub(crate) state: Mutex<State>,
    pub(crate) changed: Condvar,
}

impl Page {
    pub(crate) fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .expect("no thread panics while holding the state")
    }

    pub(crate) fn close(&self) {
        let mut state = self.lock();

        state.ending = true;
        self.changed.notify_all();

        // Past the timeout the server ends without the waits that are still writing.
        let _ = self
            .changed
            .wait_timeout_while(state, CLOSE_TIMEOUT, |s| s.waiting > 0);
        // The server ends either way, and the next start replaces a socket left behind.
        let _ = host_service::remove_socket(&self.socket);
    }

    pub(crate) fn end(&self) -> ! {
        self.close();
        process::exit(0)
    }

    pub(crate) fn expire(&self) -> ! {
        loop {
            let idle = self.lock().active.elapsed();

            if idle >= LIFETIME {
                break;
            }

            thread::sleep(LIFETIME - idle);
        }

        eprintln!("design-review-server: no publish or verdict for 24 hours");
        self.end()
    }
}
