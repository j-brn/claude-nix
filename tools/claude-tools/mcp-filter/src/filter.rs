//! The filter: which requests reach the IDE, and the reply to each.

use std::io::{self, Write};
use std::time::Duration;

use axum::body::Body;
use axum::extract::Request;
use axum::http::header::{CONNECTION, TRANSFER_ENCODING};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, Method, Version};
use axum::response::Response;
use host_service::json_string;
use http_body_util::Limited;
use serde_json::{Map, Value, json};
use tokio::time;

use crate::http::{Answer, Reply, call_upstream, header, media_type, token, values};
use crate::policy::{pick_response, rebuild_params, rebuild_response, rpc_error};

const MAX_REQUEST: usize = 1 << 20;
pub(crate) const CLIENT_TIMEOUT: Duration = Duration::from_secs(300);
const FORWARDED_METHODS: [&str; 4] = ["initialize", "ping", "tools/list", "tools/call"];

pub(crate) struct Filter {
    pub(crate) port: u16,
    pub(crate) upstream: u16,
    pub(crate) roots: Vec<String>,
}

impl Filter {
    pub(crate) async fn handle(&self, request: Request) -> Response {
        use axum::response::IntoResponse;

        let (parts, body) = request.into_parts();
        let reply = match parts.method.as_str() {
            "POST" => self.post(&parts, body).await,
            "DELETE" => self.delete(&parts).await,
            "GET" | "HEAD" | "PUT" | "PATCH" | "OPTIONS" => Reply::status(405),
            _ => Reply::status(501),
        };

        log(&format!(
            "{} {} {}",
            json_string(parts.method.as_str()),
            json_string(&parts.uri.to_string()),
            reply.status
        ));

        let keep =
            parts.method == Method::POST && parts.version == Version::HTTP_11 && reply.status < 400;
        let mut response = reply.into_response();

        if !keep {
            response
                .headers_mut()
                .insert(CONNECTION, HeaderValue::from_static("close"));
        }

        response
    }

    fn route(&self, parts: &Parts) -> Option<Reply> {
        let hosts: Vec<String> = values(&parts.headers, "host").collect();
        let allowed = [
            format!("127.0.0.1:{}", self.port),
            format!("localhost:{}", self.port),
        ];

        match hosts.as_slice() {
            [host] if allowed.contains(host) => {}
            _ => return Some(Reply::status(403)),
        }

        let stream = parts.uri.scheme().is_none()
            && parts.uri.path_and_query().map(|p| p.as_str()) == Some("/stream");

        (!stream).then(|| Reply::status(404))
    }

    async fn delete(&self, parts: &Parts) -> Reply {
        if let Some(refusal) = self.route(parts) {
            return refusal;
        }

        let Some(session) = header(&parts.headers, "mcp-session-id").filter(|s| token(s)) else {
            return Reply::status(400);
        };

        match self.upstream("DELETE", None, Some(&session), None).await {
            Some(answer) if passable(answer.status) => Reply::status(answer.status),
            _ => Reply::status(502),
        }
    }

    async fn post(&self, parts: &Parts, body: Body) -> Reply {
        if let Some(refusal) = self.route(parts) {
            return refusal;
        }

        let session = header(&parts.headers, "mcp-session-id");
        let version = header(&parts.headers, "mcp-protocol-version");
        let message =
            match read_json(&parts.headers, session.as_deref(), version.as_deref(), body).await {
                Ok(message) => message,
                Err(reply) => return reply,
            };
        let (method, id, params) = match self
            .split_request(&message, session.as_deref(), version.as_deref())
            .await
        {
            Ok(parts) => parts,
            Err(reply) => return reply,
        };

        self.forward(method, id, params, session.as_deref(), version.as_deref())
            .await
    }

    async fn split_request<'a>(
        &self,
        message: &'a Value,
        session: Option<&str>,
        version: Option<&str>,
    ) -> Result<(&'a str, &'a Value, Value), Reply> {
        let empty = Map::new();
        let params = match message.get("params") {
            None => Some(&empty),
            Some(Value::Object(params)) => Some(params),
            Some(_) => None,
        };
        let method = message.get("method").and_then(Value::as_str);
        let valid = message["jsonrpc"] == "2.0" && message.get("id").is_none_or(is_id);
        let (Some(method), Some(params), true) = (method, params, valid) else {
            return Err(Reply::json(
                400,
                rpc_error(&Value::Null, -32600, "claude-mcp-filter: invalid request"),
            ));
        };
        let Some(id) = message.get("id") else {
            return Err(self.notify(method, params, session, version).await);
        };

        if !FORWARDED_METHODS.contains(&method) {
            log(&format!("blocked method {}", json_string(method)));

            let text = format!(
                "claude-mcp-filter: method {} is blocked",
                json_string(method)
            );

            return Err(Reply::json(200, rpc_error(id, -32601, &text)));
        }

        match rebuild_params(method, params, &self.roots) {
            Ok(params) => Ok((method, id, params)),
            Err(e) => {
                log(&format!("refused: {e}"));

                Err(Reply::json(
                    200,
                    rpc_error(id, -32602, &format!("claude-mcp-filter: {e}")),
                ))
            }
        }
    }

    async fn forward(
        &self,
        method: &str,
        id: &Value,
        params: Value,
        session: Option<&str>,
        version: Option<&str>,
    ) -> Reply {
        let request = with_params(
            json!({"jsonrpc": "2.0", "id": id, "method": method}),
            params,
        );
        let Some(answer) = self
            .upstream("POST", Some(&request), session, version)
            .await
        else {
            return Reply::json(
                502,
                rpc_error(id, -32603, "claude-mcp-filter: upstream unavailable"),
            );
        };

        if answer.status != 200 {
            return Reply::status(if (400..600).contains(&answer.status) {
                answer.status
            } else {
                502
            });
        }

        match pick_response(&answer.content_type, &answer.data, id)
            .and_then(|message| rebuild_response(method, id, message))
        {
            Ok(body) => Reply {
                status: 200,
                body: Some(body),
                session: answer.session,
            },
            Err(e) => {
                log(&format!("bad upstream response: {e}"));

                Reply::json(
                    502,
                    rpc_error(id, -32603, "claude-mcp-filter: bad upstream response"),
                )
            }
        }
    }

    async fn notify(
        &self,
        method: &str,
        params: &Map<String, Value>,
        session: Option<&str>,
        version: Option<&str>,
    ) -> Reply {
        let forwarded = match (method, params.get("requestId")) {
            ("notifications/initialized", _) => json!({}),
            ("notifications/cancelled", Some(id)) if is_id(id) => json!({"requestId": id}),
            _ => return Reply::status(202),
        };
        let message = with_params(json!({"jsonrpc": "2.0", "method": method}), forwarded);

        match self
            .upstream("POST", Some(&message), session, version)
            .await
        {
            Some(answer) if passable(answer.status) => Reply::status(if answer.status < 300 {
                202
            } else {
                answer.status
            }),
            _ => Reply::status(502),
        }
    }

    async fn upstream(
        &self,
        verb: &str,
        body: Option<&Value>,
        session: Option<&str>,
        version: Option<&str>,
    ) -> Option<Answer> {
        call_upstream(self.upstream, verb, body, session, version)
            .await
            .inspect_err(|e| log(&format!("upstream failed: {e}")))
            .ok()
    }
}

async fn read_json(
    headers: &HeaderMap,
    session: Option<&str>,
    version: Option<&str>,
    body: Body,
) -> Result<Value, Reply> {
    use http_body_util::BodyExt;

    if media_type(header(headers, "content-type").as_deref()) != "application/json" {
        return Err(Reply::status(415));
    }

    // hyper drops Content-Length when Transfer-Encoding is present, so this check comes first.
    if headers.contains_key(TRANSFER_ENCODING) {
        return Err(Reply::status(400));
    }

    let lengths: Vec<String> = values(headers, "content-length").collect();
    let Some(first) = lengths.first() else {
        return Err(Reply::status(411));
    };
    let length: Option<usize> = Some(first)
        .filter(|l| l.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|l| l.parse().ok());
    let framed = lengths.iter().all(|l| l == first);
    let Some(length) = length.filter(|_| framed) else {
        return Err(Reply::status(400));
    };

    if length > MAX_REQUEST {
        return Err(Reply::status(413));
    }

    if session.is_some_and(|s| !token(s)) || version.is_some_and(|v| !token(v)) {
        return Err(Reply::status(400));
    }

    let message: Option<Value> =
        match time::timeout(CLIENT_TIMEOUT, Limited::new(body, MAX_REQUEST).collect()).await {
            Ok(Ok(data)) => serde_json::from_slice(&data.to_bytes()).ok(),
            _ => None,
        };

    message.ok_or_else(|| {
        Reply::json(
            400,
            rpc_error(&Value::Null, -32700, "claude-mcp-filter: parse error"),
        )
    })
}

fn log(line: &str) {
    let _ = writeln!(io::stderr(), "mcp-filter: {line}");
}

fn is_id(value: &Value) -> bool {
    value.is_string() || value.is_i64() || value.is_u64()
}

fn with_params(mut message: Value, params: Value) -> Value {
    if params != json!({}) {
        message["params"] = params;
    }

    message
}

fn passable(status: u16) -> bool {
    matches!(status, 200 | 202 | 204 | 400..600)
}
