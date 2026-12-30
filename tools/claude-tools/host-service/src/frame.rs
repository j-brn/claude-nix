//! The wire constants of the replies the host brokers send to their clients.

/// The exit code `host-run` reports when the command did not run.
pub const NOT_RUN: i32 = 125;
/// Frame tag for a chunk of the command's stdout.
pub const STDOUT: u8 = b'o';
/// Frame tag for a chunk of the command's stderr or a broker message.
pub const STDERR: u8 = b'e';
/// Frame tag for the exit code, a big-endian i32 that ends the reply.
pub const EXIT: u8 = b'x';
/// Reply of the git relay that sends its client to the prompt route instead.
pub const DECLINED: u8 = b'd';
/// The first argument to the git relay of a request to approve pushes in advance or to revoke that.
pub const PUSH_GRANT: &str = "--push-grant";
