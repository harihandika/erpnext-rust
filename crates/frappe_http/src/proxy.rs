//! Penerusan permintaan yang belum diport ke server Python (gunicorn Frappe), seperti reverse proxy: metode, path,
//! query, header (termasuk `Host` untuk pemilihan site), dan body diteruskan apa adanya. Header hop-by-hop dibuang
//! dan IP peer ditambahkan ke `X-Forwarded-For`. Hanya HTTP tanpa TLS; websocket (`socket.io`) tidak lewat sini.

use std::net::SocketAddr;

use axum::body::Body;
use axum::extract::{ConnectInfo, Request};
use axum::http::uri::{PathAndQuery, Scheme};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use frappe_core::{Error, Result};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;

/// Server tujuan dan klien HTTP-nya.
pub(crate) struct Proxy {
    base: String,
    client: Client<HttpConnector, Body>,
}

impl Proxy {
    /// `upstream` berupa `http://host:port`; path di dalamnya diabaikan.
    pub(crate) fn new(upstream: &Uri) -> Result<Proxy> {
        let invalid = || {
            Error::validation(format!(
                "Upstream harus berupa http://host:port, bukan {upstream}"
            ))
        };
        if upstream.scheme() != Some(&Scheme::HTTP) {
            return Err(invalid());
        }
        let authority = upstream.authority().ok_or_else(invalid)?;
        Ok(Proxy {
            base: format!("http://{authority}"),
            client: Client::builder(TokioExecutor::new()).build_http(),
        })
    }

    /// Meneruskan `request` dan mengembalikan jawaban server tujuan. Server tujuan yang tidak bisa dihubungi
    /// menghasilkan 502.
    pub(crate) async fn forward(&self, request: Request) -> Response {
        let (mut parts, body) = request.into_parts();
        let path = parts.uri.path_and_query().map_or("/", PathAndQuery::as_str);
        parts.uri = match format!("{}{path}", self.base).parse() {
            Ok(uri) => uri,
            Err(e) => return bad_gateway(&e),
        };
        let peer = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|c| c.0.ip().to_string());
        strip_hop_by_hop(&mut parts.headers);
        if let Some(peer) = peer {
            append_forwarded_for(&mut parts.headers, &peer);
        }
        match self.client.request(Request::from_parts(parts, body)).await {
            Ok(response) => {
                let (mut parts, body) = response.into_parts();
                strip_hop_by_hop(&mut parts.headers);
                Response::from_parts(parts, Body::new(body))
            }
            Err(e) => bad_gateway(&e),
        }
    }
}

fn bad_gateway(e: &dyn std::fmt::Display) -> Response {
    tracing::error!(error = %e, "upstream Python tidak bisa dihubungi");
    let body = r#"{"exc_type": "BadGatewayError"}"#;
    let content_type = [(header::CONTENT_TYPE, HeaderValue::from_static("application/json"))];
    (StatusCode::BAD_GATEWAY, content_type, body).into_response()
}

/// Header hop-by-hop (RFC 9110 bagian 7.6.1), juga yang disebut di header `Connection`.
fn strip_hop_by_hop(headers: &mut HeaderMap) {
    let named: Vec<HeaderName> = headers
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .filter_map(|name| HeaderName::try_from(name.trim()).ok())
        .collect();
    for name in named {
        headers.remove(name);
    }
    for name in [
        header::CONNECTION,
        HeaderName::from_static("keep-alive"),
        header::PROXY_AUTHENTICATE,
        header::PROXY_AUTHORIZATION,
        header::TE,
        header::TRAILER,
        header::TRANSFER_ENCODING,
        header::UPGRADE,
    ] {
        headers.remove(name);
    }
}

fn append_forwarded_for(headers: &mut HeaderMap, peer: &str) {
    let name = HeaderName::from_static("x-forwarded-for");
    let mut hops: Vec<String> = headers
        .get_all(&name)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .map(str::to_string)
        .collect();
    hops.push(peer.to_string());
    if let Ok(value) = HeaderValue::from_str(&hops.join(", ")) {
        headers.insert(name, value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hop_by_hop_headers_are_dropped() {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::CONNECTION,
            HeaderValue::from_static("keep-alive, x-trace"),
        );
        headers.insert("x-trace", HeaderValue::from_static("1"));
        headers.insert("keep-alive", HeaderValue::from_static("timeout=5"));
        headers.insert(header::HOST, HeaderValue::from_static("erp.local"));
        headers.insert("x-forwarded-for", HeaderValue::from_static("203.0.113.9"));
        strip_hop_by_hop(&mut headers);
        append_forwarded_for(&mut headers, "127.0.0.1");
        let names: Vec<&str> = headers.keys().map(HeaderName::as_str).collect();
        assert_eq!(names.len(), 2, "{names:?}");
        assert_eq!(
            headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()),
            Some("203.0.113.9, 127.0.0.1")
        );
    }

    #[test]
    fn upstream_must_be_plain_http() {
        let parse = |s: &str| s.parse::<Uri>().map_err(|e| Error::validation(e.to_string()));
        assert!(
            parse("http://127.0.0.1:8000")
                .and_then(|u| Proxy::new(&u))
                .is_ok()
        );
        assert!(
            parse("https://erp.example.com")
                .and_then(|u| Proxy::new(&u))
                .is_err()
        );
        assert!(parse("/api").and_then(|u| Proxy::new(&u)).is_err());
    }
}
