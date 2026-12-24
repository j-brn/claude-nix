//! The HTTP/1.1 client of the served processes.

use std::collections::BTreeMap;
use std::io::{BufRead, Cursor, Read, Write};
use std::net::{Ipv4Addr, TcpStream};
use std::str;
use std::time::Duration;

/// Connects to `port` on localhost; a read on the connection fails after 10 seconds.
pub fn connect(port: u16) -> TcpStream {
    let conn = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();

    conn.set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    conn
}

/// Reads a request or a reply up to its body: the first line, and the headers by lowercase
/// name with a repeated header's values on lines of their own. `None` when it ends early,
/// is not UTF-8 or is no HTTP head.
pub fn read_head(reader: &mut impl BufRead) -> Option<(String, BTreeMap<String, String>)> {
    let mut head = String::new();

    loop {
        let start = head.len();

        if reader.read_line(&mut head).ok()? == 0 {
            return None;
        }

        if matches!(&head[start..], "\r\n" | "\n") {
            break;
        }
    }

    let mut slots = [httparse::EMPTY_HEADER; 64];
    let parsed = if head.starts_with("HTTP/") {
        let mut response = httparse::Response::new(&mut slots);

        response
            .parse(head.as_bytes())
            .ok()?
            .is_complete()
            .then_some(&*response.headers)?
    } else {
        let mut request = httparse::Request::new(&mut slots);

        request
            .parse(head.as_bytes())
            .ok()?
            .is_complete()
            .then_some(&*request.headers)?
    };
    let mut headers = BTreeMap::new();

    for header in parsed {
        let value = str::from_utf8(header.value).ok()?.to_string();

        headers
            .entry(header.name.to_ascii_lowercase())
            .and_modify(|v: &mut String| *v = format!("{v}\n{value}"))
            .or_insert(value);
    }

    let first = head.lines().next()?.trim_end().to_string();

    Some((first, headers))
}

/// A server's reply, with the headers as [`read_head`] gives them.
pub struct Reply {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub body: String,
}

impl Reply {
    /// The value of the header with this lowercase `name`.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(String::as_str)
    }
}

/// A client of the server on `port`.
pub struct Client {
    pub port: u16,
    /// The headers every request has unless it replaces them.
    pub headers: Vec<(&'static str, String)>,
    /// Sent as `Content-Type` with a request that has a body.
    pub content_type: Option<&'static str>,
}

impl Client {
    /// The bytes of a request, for a test that sends them itself. `headers` replace the client's
    /// own of the same name; an empty value leaves the header out. A `body`, even an empty one,
    /// gets a `Content-Length`.
    pub fn request_bytes(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: Option<&[u8]>,
    ) -> Vec<u8> {
        let length = body.map(|b| b.len().to_string());
        let mut all: Vec<(&str, &str)> = self
            .headers
            .iter()
            .map(|(name, value)| (*name, value.as_str()))
            .collect();

        if let Some(length) = &length {
            all.push(("Content-Length", length));
            all.extend(self.content_type.map(|value| ("Content-Type", value)));
        }

        all.retain(|(n, _)| !headers.iter().any(|(name, _)| name.eq_ignore_ascii_case(n)));
        all.extend(headers.iter().filter(|(_, v)| !v.is_empty()));

        let mut raw = format!("{method} {path} HTTP/1.1\r\n").into_bytes();

        for (name, value) in all {
            raw.extend(format!("{name}: {value}\r\n").into_bytes());
        }

        raw.extend(b"\r\n");
        raw.extend(body.unwrap_or_default());
        raw
    }

    /// [`Client::request_bytes`] for a text body, where an empty one is no body.
    pub fn raw_request(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> String {
        let body = (!body.is_empty()).then_some(body.as_bytes());

        String::from_utf8(self.request_bytes(method, path, headers, body)).unwrap()
    }

    /// Sends the request of [`Client::raw_request`] with `Connection: close` on a connection
    /// of its own and reads the reply until the server closes it.
    pub fn request(&self, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> Reply {
        let mut headers = headers.to_vec();

        headers.push(("Connection", "close"));

        let mut conn = connect(self.port);
        let mut data = Vec::new();

        conn.write_all(self.raw_request(method, path, &headers, body).as_bytes())
            .unwrap();
        conn.read_to_end(&mut data).unwrap();

        let data = String::from_utf8(data).unwrap();
        let (head, body) = data.split_once("\r\n\r\n").unwrap();
        let (status, headers) = read_head(&mut Cursor::new(format!("{head}\r\n\r\n"))).unwrap();

        Reply {
            status: status.split(' ').nth(1).unwrap().parse().unwrap(),
            headers,
            body: body.to_string(),
        }
    }
}
