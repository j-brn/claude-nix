//! Parsing of the sign requests a jail sends: the key, and what the signed data asks for.

use ssh_encoding::{Decode, Reader};

const EXTENSION: u8 = 27;
const SESSION_BIND: &[u8] = b"session-bind@openssh.com";
const USERAUTH_REQUEST: u8 = 50;
const PUBLICKEY: &[u8] = b"publickey";
const HOSTBOUND: &[u8] = b"publickey-hostbound-v00@openssh.com";

pub(crate) struct Malformed;

#[derive(Clone, Copy)]
pub(crate) enum Kind<'a> {
    Sshsig,
    Login(Option<&'a [u8]>),
    Unknown,
}

impl Kind<'_> {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Sshsig => "sshsig",
            Self::Login(_) => "login",
            Self::Unknown => "unknown",
        }
    }
}

impl From<ssh_encoding::Error> for Malformed {
    fn from(_: ssh_encoding::Error) -> Self {
        Self
    }
}

fn string<'a>(reader: &mut &'a [u8]) -> Result<&'a [u8], Malformed> {
    reader.read_prefixed(|prefixed| Ok(*prefixed))
}

pub(crate) fn sign_request(mut body: &[u8]) -> Result<(&[u8], &[u8]), Malformed> {
    let key = string(&mut body)?;
    let data = string(&mut body)?;

    u32::decode(&mut body)?;
    body.ensure_finished()?;

    Ok((key, data))
}

/// Whether `body` is the message by which OpenSSH says that a connection is forwarded from a
/// remote host. One that does not parse counts as forwarded.
pub(crate) fn announces_forwarding(body: &[u8]) -> bool {
    let Some((&EXTENSION, mut rest)) = body.split_first() else {
        return false;
    };

    matches!(string(&mut rest), Ok(SESSION_BIND)) && !matches!(binds_forwarded(rest), Ok(false))
}

fn binds_forwarded(mut data: &[u8]) -> Result<bool, Malformed> {
    for _ in 0..3 {
        string(&mut data)?;
    }

    Ok(u8::decode(&mut data)? != 0)
}

pub(crate) fn classify(data: &[u8]) -> (Kind<'_>, &[u8]) {
    let parsed = match data.strip_prefix(b"SSHSIG") {
        Some(rest) => sshsig_namespace(rest).map(|namespace| (Kind::Sshsig, namespace)),
        None => login_user(data).map(|(user, host)| (Kind::Login(host), user)),
    };

    parsed.unwrap_or((Kind::Unknown, b""))
}

/// `user` as text if it is a plain account name: up to 32 letters, digits, `_`, `.` and `-`, the
/// last two not in front.
pub(crate) fn login_name(user: &[u8]) -> Option<&str> {
    let (first, rest) = user.split_first()?;
    let word = |b: &u8| b.is_ascii_alphanumeric() || *b == b'_';

    if !word(first) || rest.len() > 31 || !rest.iter().all(|b| word(b) || b".-".contains(b)) {
        return None;
    }

    str::from_utf8(user).ok()
}

fn sshsig_namespace(mut data: &[u8]) -> Result<&[u8], Malformed> {
    let namespace = string(&mut data)?;

    for _ in 0..3 {
        string(&mut data)?;
    }

    data.ensure_finished()?;

    Ok(namespace)
}

// Trusts a conforming server to refuse a host-bound login naming a host key other than its own.
fn login_user(mut data: &[u8]) -> Result<(&[u8], Option<&[u8]>), Malformed> {
    string(&mut data)?;

    if u8::decode(&mut data)? != USERAUTH_REQUEST {
        return Err(Malformed);
    }

    let user = string(&mut data)?;

    string(&mut data)?;

    let method = string(&mut data)?;

    if (method != PUBLICKEY && method != HOSTBOUND) || u8::decode(&mut data)? != 1 {
        return Err(Malformed);
    }

    string(&mut data)?;
    string(&mut data)?;

    let host = if method == HOSTBOUND {
        Some(string(&mut data)?)
    } else {
        None
    };

    data.ensure_finished()?;

    Ok((user, host))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_name_is_a_plain_account_name_of_up_to_32_characters() {
        let longest = "u".repeat(32);

        for name in ["root", "a", "_", "9", "deploy-1.x_y", "Git", "a-", &longest] {
            assert_eq!(login_name(name.as_bytes()), Some(name));
        }

        for name in [
            &b""[..],
            &[b'u'; 33],
            b"-root",
            b".root",
            b"ro<ot",
            b"ro ot",
            b"root\n",
            b"\x1b[1mroot",
            b"root\0",
            b"root\x7f",
            b"root@host",
            b"DOMAIN\\root",
            "r\u{f6}\u{f6}t".as_bytes(),
            "ro\u{43e}t".as_bytes(),
            b"root\xff",
        ] {
            assert_eq!(login_name(name), None, "{name:?}");
        }
    }
}
