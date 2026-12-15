//! What a request declares about its caller (docs/06 §9.1).
//!
//! A client with no hooks names itself in its endpoint URL
//! (`/mcp/<project>?agent=b2-argon&track=build/b2`) or, where its client
//! sends them, in the headers `X-Vybelog-Agent` and `X-Vybelog-Track`. A header
//! wins over the URL, because a header is set per call and a URL per
//! configuration. Both are free: the request is already parsed for its project.

use axum::http::request::Parts;

/// The header naming the agent.
pub const AGENT_HEADER: &str = "x-vybelog-agent";
/// The header naming the track.
pub const TRACK_HEADER: &str = "x-vybelog-track";

/// The longest a declared value is taken to be: an agent name is stored in a
/// 191-character column, and a longer value is a mistake, not a name.
const MAX_LEN: usize = 191;

/// The agent and the track the request's headers or URL declare, each `None`
/// when it declares nothing usable (absent, blank or too long).
pub fn declared(parts: &Parts) -> (Option<String>, Option<String>) {
    (
        pick(parts, AGENT_HEADER, "agent"),
        pick(parts, TRACK_HEADER, "track"),
    )
}

/// Header first, then the URL's query.
fn pick(parts: &Parts, header: &str, key: &str) -> Option<String> {
    let from_header = parts
        .headers
        .get(header)
        .and_then(|v| v.to_str().ok())
        .and_then(clean);
    from_header.or_else(|| {
        parts
            .uri
            .query()
            .and_then(|q| query_value(q, key))
            .and_then(|v| clean(&v))
    })
}

/// A declared value, trimmed; none when blank or longer than a name can be.
fn clean(raw: &str) -> Option<String> {
    let v = raw.trim();
    (!v.is_empty() && v.len() <= MAX_LEN).then(|| v.to_owned())
}

/// The first value of `key` in a query string, percent-decoded.
fn query_value(query: &str, key: &str) -> Option<String> {
    query.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        (decode(k) == key).then(|| decode(v))
    })
}

/// Percent-decoding, with `+` as a space. A malformed escape is kept as typed.
fn decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len()
                && hex(bytes[i + 1]).is_some()
                && hex(bytes[i + 2]).is_some() =>
            {
                out.push(hex(bytes[i + 1]).unwrap_or(0) << 4 | hex(bytes[i + 2]).unwrap_or(0));
                i += 2;
            }
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex(b: u8) -> Option<u8> {
    (b as char).to_digit(16).map(|d| d as u8)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::Request;

    fn parts(uri: &str, headers: &[(&str, &str)]) -> Parts {
        let mut b = Request::builder().uri(uri);
        for (k, v) in headers {
            b = b.header(*k, *v);
        }
        b.body(()).expect("a request").into_parts().0
    }

    #[test]
    fn the_url_declares_agent_and_track() {
        let p = parts("/mcp/demo?agent=b2-argon&track=build/b2", &[]);
        assert_eq!(
            declared(&p),
            (Some("b2-argon".into()), Some("build/b2".into()))
        );
    }

    #[test]
    fn escapes_decode_and_a_header_beats_the_url() {
        let p = parts(
            "/mcp/demo?agent=a%20b&track=x%2Fy",
            &[("X-Vybelog-Agent", "from-header")],
        );
        assert_eq!(
            declared(&p),
            (Some("from-header".into()), Some("x/y".into()))
        );
        let p = parts("/mcp/demo?agent=a%20b", &[]);
        assert_eq!(declared(&p).0.as_deref(), Some("a b"));
    }

    #[test]
    fn nothing_blank_or_oversized_declares() {
        let long = "a".repeat(300);
        let p = parts(&format!("/mcp/demo?agent=&track={long}"), &[]);
        assert_eq!(declared(&p), (None, None));
        assert_eq!(declared(&parts("/mcp/demo", &[])), (None, None));
    }
}
