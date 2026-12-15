//! What every request to the server passes first (docs/08 §4.1).
//!
//! The server is loopback-only and has no authentication (SECURITY.md), but a
//! web page in the person's browser can still send requests to `127.0.0.1`. So:
//!
//! - a `Host` that is not a loopback name is refused, against DNS rebinding.
//!   `rmcp` already does this for `/mcp`; this does it for the whole server, from
//!   the same list, which `--allow-remote` empties;
//! - a request carrying `Origin` is refused, whatever it names: only a browser
//!   sends it, and no client of this server is a web page;
//! - a write to the API must say `Content-Type: application/json` and carry
//!   `X-Vybelog-Client`, which a page could only send after a CORS preflight that
//!   this server never answers.

use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::{Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

/// The header a write to the API must carry.
pub const CLIENT_HEADER: &str = "x-vybelog-client";

/// The hosts allowed, as `rmcp`'s `allowed_hosts`: empty allows every host.
#[derive(Debug, Clone)]
pub struct Hosts(
    /// The loopback names (or, with `--allow-remote`, none).
    pub Arc<Vec<String>>,
);

/// The guard as middleware: a refused request gets 403 and why, as JSON.
pub async fn loopback_only(State(hosts): State<Hosts>, req: Request, next: Next) -> Response {
    if let Some(why) = refusal(&hosts.0, &req) {
        return (
            StatusCode::FORBIDDEN,
            axum::Json(serde_json::json!({ "error": why })),
        )
            .into_response();
    }
    next.run(req).await
}

/// Why a request is refused, or `None`.
pub fn refusal(hosts: &[String], req: &Request) -> Option<&'static str> {
    let headers = req.headers();
    if headers.contains_key(header::ORIGIN) {
        return Some("refused: the request comes from a web page (it carries Origin)");
    }
    if !hosts.is_empty() {
        let host = headers
            .get(header::HOST)
            .and_then(|h| h.to_str().ok())
            .or_else(|| req.uri().authority().map(|a| a.as_str()))
            .unwrap_or("");
        if !host_allowed(hosts, host) {
            return Some("refused: the Host is not a loopback name");
        }
    }
    let read = matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS);
    if !read && req.uri().path().starts_with("/api/") {
        let json = headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.starts_with("application/json"));
        if !json || !headers.contains_key(CLIENT_HEADER) {
            return Some(
                "refused: a write needs Content-Type: application/json and X-Vybelog-Client",
            );
        }
    }
    None
}

/// Whether `authority` (`host`, `host:port`, `[::1]:port`) names an allowed host.
fn host_allowed(hosts: &[String], authority: &str) -> bool {
    let authority = authority.trim().to_ascii_lowercase();
    let name = if let Some(rest) = authority.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        authority
            .rsplit_once(':')
            .map_or(authority.as_str(), |(h, port)| {
                if port.bytes().all(|b| b.is_ascii_digit()) {
                    h
                } else {
                    authority.as_str()
                }
            })
    };
    hosts
        .iter()
        .any(|h| h.eq_ignore_ascii_case(name) || h.eq_ignore_ascii_case(&authority))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;

    fn req(method: Method, path: &str, headers: &[(&str, &str)]) -> Request {
        let mut b = axum::http::Request::builder().method(method).uri(path);
        for (k, v) in headers {
            b = b.header(*k, *v);
        }
        b.body(Body::empty()).unwrap()
    }

    fn loopback() -> Vec<String> {
        vec!["localhost".into(), "127.0.0.1".into(), "::1".into()]
    }

    #[test]
    fn loopback_hosts_pass_and_others_do_not() {
        for host in [
            "127.0.0.1",
            "127.0.0.1:8377",
            "localhost:1",
            "[::1]:8377",
            "LOCALHOST",
        ] {
            assert_eq!(
                refusal(
                    &loopback(),
                    &req(Method::GET, "/api/v1/status", &[("host", host)])
                ),
                None,
                "{host}"
            );
        }
        for host in [
            "evil.example",
            "evil.example:8377",
            "127.0.0.1.evil.example",
            "",
        ] {
            assert!(
                refusal(
                    &loopback(),
                    &req(Method::GET, "/api/v1/status", &[("host", host)])
                )
                .is_some(),
                "{host}"
            );
        }
        // `--allow-remote` empties the list: every host passes.
        assert_eq!(
            refusal(&[], &req(Method::GET, "/", &[("host", "evil.example")])),
            None
        );
    }

    #[test]
    fn any_origin_is_refused() {
        for origin in ["https://evil.example", "http://127.0.0.1:3000", "null"] {
            let r = req(
                Method::GET,
                "/mcp",
                &[("host", "127.0.0.1"), ("origin", origin)],
            );
            assert!(refusal(&loopback(), &r).is_some(), "{origin}");
        }
    }

    #[test]
    fn a_write_to_the_api_needs_json_and_the_client_header() {
        let h = |extra: &[(&'static str, &'static str)]| {
            let mut v = vec![("host", "127.0.0.1")];
            v.extend_from_slice(extra);
            v
        };
        assert!(refusal(&loopback(), &req(Method::POST, "/api/v1/answers", &h(&[]))).is_some());
        assert!(
            refusal(
                &loopback(),
                &req(
                    Method::POST,
                    "/api/v1/answers",
                    &h(&[("content-type", "text/plain"), (CLIENT_HEADER, "tui")])
                )
            )
            .is_some()
        );
        assert!(
            refusal(
                &loopback(),
                &req(
                    Method::POST,
                    "/api/v1/answers",
                    &h(&[("content-type", "application/json")])
                )
            )
            .is_some()
        );
        assert_eq!(
            refusal(
                &loopback(),
                &req(
                    Method::POST,
                    "/api/v1/answers",
                    &h(&[("content-type", "application/json"), (CLIENT_HEADER, "tui")])
                )
            ),
            None
        );
        // `/mcp`'s own writes are rmcp's to judge.
        assert_eq!(
            refusal(&loopback(), &req(Method::POST, "/mcp", &h(&[]))),
            None
        );
    }
}
