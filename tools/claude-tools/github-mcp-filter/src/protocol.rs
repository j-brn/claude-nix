//! The protocol on both sides: lines of bounded length, JSON without duplicate keys, and messages.

use std::{fmt, io, mem};

use serde::de::{Deserialize, Deserializer, Error, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};

/// The one version the filter speaks, to the session and to GitHub's server.
pub(crate) const VERSION: &str = "2025-06-18";

/// How many values a line of the session may hold: a small one takes up to 100 times its text.
const MAX_VALUES: usize = 10_000;

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
const INTERNAL_ERROR: i64 = -32603;

/// The error of a JSON-RPC reply.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RpcError {
    pub(crate) code: i64,
    pub(crate) message: String,
}

impl RpcError {
    fn new(code: i64, text: &str) -> Self {
        Self {
            code,
            message: format!("github-mcp-filter: {text}"),
        }
    }

    pub(crate) fn invalid_request(text: &str) -> Self {
        Self::new(INVALID_REQUEST, text)
    }

    pub(crate) fn method_not_found(text: &str) -> Self {
        Self::new(METHOD_NOT_FOUND, text)
    }

    pub(crate) fn invalid_params(text: &str) -> Self {
        Self::new(INVALID_PARAMS, text)
    }

    pub(crate) fn internal(text: &str) -> Self {
        Self::new(INTERNAL_ERROR, text)
    }
}

/// The reply to the request `id`, which is null for a request whose id cannot be told or used.
pub(crate) fn reply(id: &Value, outcome: Result<Value, RpcError>) -> Value {
    match outcome {
        Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
        Err(RpcError { code, message }) => {
            json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
        }
    }
}

/// A message of the session, without its `_meta`.
#[derive(Debug, PartialEq)]
pub(crate) enum Message {
    Request {
        id: Value,
        method: String,
        params: Map<String, Value>,
    },
    Notification {
        method: String,
        params: Map<String, Value>,
    },
}

impl Message {
    /// Reads a line; the error comes with the id to answer it under.
    pub(crate) fn parse(line: &[u8]) -> Result<Self, (Value, RpcError)> {
        let refuse = |error| (Value::Null, error);

        if !is_small(line) {
            let text = format!("a line may have at most {MAX_VALUES} values");

            return Err(refuse(RpcError::invalid_request(&text)));
        }

        let mut message = match strict(line) {
            Ok(Value::Object(message)) => message,
            Ok(_) => {
                let text = "a line must be one JSON object; batches are not supported";

                return Err(refuse(RpcError::invalid_request(text)));
            }
            Err(e) => {
                return Err(refuse(RpcError::new(
                    PARSE_ERROR,
                    &format!("parse error: {e}"),
                )));
            }
        };
        let params = match message.remove("params") {
            None => Some(Map::new()),
            Some(Value::Object(mut params)) => {
                params.remove("_meta");
                Some(params)
            }
            Some(_) => None,
        };
        let versioned = message.get("jsonrpc").is_some_and(|v| v == "2.0");

        match (message.remove("method"), message.remove("id")) {
            (Some(Value::String(method)), None) => Ok(Self::Notification {
                method,
                params: params.unwrap_or_default(),
            }),
            (Some(Value::String(method)), Some(id)) if versioned && is_id(&id) => match params {
                Some(params) => Ok(Self::Request { id, method, params }),
                None => Err((id, RpcError::invalid_params("params must be an object"))),
            },
            _ => Err(refuse(RpcError::invalid_request("invalid request"))),
        }
    }
}

/// Whether a line of the session is small enough to parse. The values are counted in strings too, so
/// the count may be too high but never too low.
pub(crate) fn is_small(line: &[u8]) -> bool {
    let values = line
        .iter()
        .filter(|b| matches!(b, b'{' | b'[' | b',' | b':'));

    values.count() <= MAX_VALUES
}

fn is_id(value: &Value) -> bool {
    value.is_string() || value.is_i64() || value.is_u64()
}

/// Parses JSON in which no object, at any depth, names a key twice: two parsers may disagree on
/// which of the two values counts.
pub(crate) fn strict(data: &[u8]) -> serde_json::Result<Value> {
    serde_json::from_slice(data).map(|Strict(value)| value)
}

struct Strict(Value);

impl<'de> Deserialize<'de> for Strict {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(StrictVisitor).map(Self)
    }
}

struct StrictVisitor;

impl<'de> Visitor<'de> for StrictVisitor {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a JSON value")
    }

    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_bool<E>(self, value: bool) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_i64<E>(self, value: i64) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_u64<E>(self, value: u64) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_f64<E>(self, value: f64) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_str<E>(self, value: &str) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<Value, A::Error> {
        let mut array = Vec::new();

        while let Some(Strict(item)) = items.next_element()? {
            array.push(item);
        }

        Ok(Value::Array(array))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut entries: A) -> Result<Value, A::Error> {
        let mut object = Map::new();

        while let Some((key, Strict(value))) = entries.next_entry::<String, Strict>()? {
            if object.insert(key, value).is_some() {
                return Err(A::Error::custom("duplicate key"));
            }
        }

        Ok(Value::Object(object))
    }
}

/// What [`Lines::next`] read.
#[derive(Debug, PartialEq)]
pub(crate) enum Line {
    Whole(Vec<u8>),
    /// A line over the limit, reported as soon as it is; its rest is skipped.
    TooLong,
}

/// The lines of a stream, holding no more than one line of at most `limit` bytes.
pub(crate) struct Lines<R> {
    reader: BufReader<R>,
    limit: usize,
    line: Vec<u8>,
    skipping: bool,
}

impl<R: AsyncRead + Unpin> Lines<R> {
    pub(crate) fn new(reader: R, limit: usize) -> Self {
        Self {
            reader: BufReader::new(reader),
            limit,
            line: Vec::new(),
            skipping: false,
        }
    }

    /// The next line without its newline, or `None` at the end, where a line cut off is dropped.
    /// A call that is dropped while it waits loses nothing.
    pub(crate) async fn next(&mut self) -> io::Result<Option<Line>> {
        loop {
            let chunk = self.reader.fill_buf().await?;

            if chunk.is_empty() {
                return Ok(None);
            }

            let end = chunk.iter().position(|byte| *byte == b'\n');
            let part = &chunk[..end.unwrap_or(chunk.len())];
            let read = part.len() + usize::from(end.is_some());
            let skipped = self.skipping;
            let too_long = !skipped && self.line.len() + part.len() > self.limit;

            if !skipped && !too_long {
                self.line.extend_from_slice(part);
            }

            self.reader.consume(read);
            self.skipping = (skipped || too_long) && end.is_none();

            if too_long {
                self.line = Vec::new();

                return Ok(Some(Line::TooLong));
            }

            if end.is_some() && !skipped {
                return Ok(Some(Line::Whole(mem::take(&mut self.line))));
            }
        }
    }
}

/// Writes `message`, which holds no newline, as one line.
pub(crate) async fn write_line(
    writer: &mut (impl AsyncWrite + Unpin),
    message: &str,
) -> io::Result<()> {
    writer.write_all(message.as_bytes()).await?;
    writer.write_all(b"\n").await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_keys_are_refused_at_any_depth() {
        for line in [
            r#"{"a":1,"a":2}"#,
            r#"{"a":{"b":[{"c":1,"c":1}]}}"#,
            r#"{"a":1,"\u0061":2}"#,
        ] {
            let error = strict(line.as_bytes()).unwrap_err().to_string();

            assert!(error.starts_with("duplicate key"), "{line}: {error}");
        }
    }

    #[test]
    fn other_json_is_read_as_serde_json_reads_it() {
        let text =
            r#"{"a":[null,true,-1,18446744073709551615,1.5,"\ud83d\ude00\n"],"b":{"a":{}},"":[]}"#;
        let plain: Value = serde_json::from_str(text).unwrap();

        assert_eq!(strict(text.as_bytes()).unwrap(), plain);
        assert!(strict(b"{} {}").is_err());
        assert!(strict("[".repeat(1000).as_bytes()).is_err());
    }

    #[test]
    fn only_strings_and_integers_are_ids() {
        for id in ["null", "1.5", "true", "[1]", "{}", "18446744073709551616"] {
            let line = format!(r#"{{"jsonrpc":"2.0","id":{id},"method":"ping"}}"#);
            let (answered, error) = Message::parse(line.as_bytes()).unwrap_err();

            assert_eq!((answered, error.code), (Value::Null, INVALID_REQUEST));
        }

        for id in ["0", "-1", r#""""#, "18446744073709551615"] {
            let line = format!(r#"{{"jsonrpc":"2.0","id":{id},"method":"ping"}}"#);

            assert!(Message::parse(line.as_bytes()).is_ok(), "{id}");
        }
    }

    #[tokio::test]
    async fn a_long_line_is_reported_once_and_the_next_one_is_read() {
        let data = b"12345\n123456\n1\n123456789012345678901234567890\n\nrest";
        let mut lines = Lines::new(&data[..], 5);
        let mut read = Vec::new();

        while let Some(line) = lines.next().await.unwrap() {
            read.push(line);
        }

        let whole = |text: &str| Line::Whole(text.into());

        assert_eq!(
            read,
            [
                whole("12345"),
                Line::TooLong,
                whole("1"),
                Line::TooLong,
                whole("")
            ]
        );
    }

    #[tokio::test]
    async fn an_endless_line_is_reported_before_it_ends() {
        let endless = tokio::io::repeat(b'x');

        assert_eq!(
            Lines::new(endless, 1 << 20).next().await.unwrap(),
            Some(Line::TooLong)
        );
    }
}
