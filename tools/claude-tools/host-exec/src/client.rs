//! What the broker's clients in the jail share: sending a request and passing the reply on.

use std::ffi::OsStr;
use std::io::{self, BufReader, Read, Write};
use std::os::unix::net::UnixStream;

use host_service::{EXIT, NOT_RUN, STDOUT};

/// Reports `reason` as the program `name` and returns the exit code of a request that did not run.
pub(crate) fn fail(name: &str, reason: &str) -> i32 {
    // Without a stderr the exit code is all that is left to say.
    let _ = io::stderr().write_all(format!("{name}: {reason}\n").as_bytes());

    NOT_RUN
}

fn send(sock: &OsStr, request: &str) -> io::Result<UnixStream> {
    let mut conn = UnixStream::connect(sock)?;

    conn.write_all(format!("{request}\n").as_bytes())?;

    Ok(conn)
}

/// Sends the JSON object `request` to the broker at `sock` for the program `name`, writes the
/// output it streams back and returns the exit code that ends it.
pub(crate) fn ask(name: &str, sock: &OsStr, request: &str) -> i32 {
    let conn = match send(sock, request) {
        Ok(conn) => conn,
        Err(e) => return fail(name, &format!("broker unreachable: {e}")),
    };
    let mut reader = BufReader::new(conn);
    let mut head = [0; 5];

    while reader.read_exact(&mut head).is_ok() {
        let [tag, len @ ..] = head;
        let mut payload = Vec::new();

        if (&mut reader)
            .take(u64::from(u32::from_be_bytes(len)))
            .read_to_end(&mut payload)
            .is_err()
        {
            break;
        }

        if let (EXIT, Ok(code)) = (tag, <[u8; 4]>::try_from(payload.as_slice())) {
            return i32::from_be_bytes(code);
        }

        let written = if tag == STDOUT {
            let mut out = io::stdout().lock();

            out.write_all(&payload).and_then(|()| out.flush())
        } else {
            io::stderr().write_all(&payload)
        };

        if let Err(e) = written {
            fail(name, &e.to_string());
            return 1;
        }
    }

    fail(name, "broker closed the connection")
}
