//! The `http` health check's fetch (DESIGN 14.5 step 4; PLAN Task 28 Part
//! B): `http://<snapshot address>:<port><path>`, plain HTTP/1.1, one `GET`,
//! to that address only, following no redirect, within 5 seconds, reading
//! at most 64 KiB of the body. What the answer must be (a 2xx status of
//! the card's set, an optional text in the body; a 3xx fails) is the
//! desk's judgement, `ud_exec::verify`; this module only fetches.

use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use bytes::Bytes;
use http_body_util::{BodyExt, Empty};

/// How long one fetch may take, connection included (14.5 step 4).
pub const HTTP_TIMEOUT: Duration = Duration::from_secs(5);

/// The most of a body the desk reads (14.5 step 4).
pub const HTTP_BODY_LIMIT: usize = 64 * 1024;

/// What one fetch answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpAnswer {
    pub status: u16,
    /// At most [`HTTP_BODY_LIMIT`] bytes of the body.
    pub body: Vec<u8>,
    /// The body ran past the limit; the rest was not read
    /// (**designer's call**: the check judges the first 64 KiB).
    pub truncated: bool,
}

/// Why a fetch did not answer.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HttpError {
    #[error("the address or path is not usable")]
    Invalid,
    #[error("the address could not be resolved")]
    Resolve,
    #[error("no connection could be made")]
    Connect,
    #[error("no answer within {0:?}")]
    Timeout(Duration),
    #[error("the answer was not HTTP")]
    Protocol,
}

/// The `Host` header's value for `address:port`.
fn authority(address: &str, port: u16) -> String {
    match address.parse::<IpAddr>() {
        Ok(IpAddr::V6(a)) => format!("[{a}]:{port}"),
        _ => format!("{address}:{port}"),
    }
}

/// The `http` check's judgement of one answer (14.5 step 4): a status in
/// the card's set of 2xx statuses (a 3xx always fails: no redirect is
/// followed), and the card's text, if any, in the body the desk read.
pub fn http_verdict(
    answer: &HttpAnswer,
    expect: &ud_core::machine::HttpExpect,
) -> Result<(), String> {
    if (300..400).contains(&answer.status) {
        return Err(format!(
            "the health URL answered a redirect ({}), which is never followed",
            answer.status
        ));
    }
    if !expect.statuses.contains(&answer.status) {
        return Err(format!(
            "the health URL answered {}, not one of {:?}",
            answer.status, expect.statuses
        ));
    }
    if let Some(text) = &expect.body_contains
        && !answer
            .body
            .windows(text.len().max(1))
            .any(|w| w == text.as_bytes())
    {
        return Err(format!(
            "the health URL's body{} does not contain {text:?}",
            if answer.truncated {
                " (its first 64 KiB)"
            } else {
                ""
            }
        ));
    }
    Ok(())
}

/// Fetches `http://<address>:<port><path>` with one `GET`, within
/// `timeout`, connecting to `address` only: an IP literal is used as it
/// is; a name is resolved, and each address it names is tried in turn
/// (**designer's call**: the snapshot's destination may be a name). No
/// redirect is followed: a 3xx is returned as an answer like any other.
pub async fn http_get(
    address: &str,
    port: u16,
    path: &str,
    timeout: Duration,
) -> Result<HttpAnswer, HttpError> {
    if address.is_empty()
        || port == 0
        || !path.starts_with('/')
        || path.bytes().any(|b| !(0x21..0x7f).contains(&b))
    {
        return Err(HttpError::Invalid);
    }
    match tokio::time::timeout(timeout, fetch(address, port, path)).await {
        Ok(r) => r,
        Err(_) => Err(HttpError::Timeout(timeout)),
    }
}

async fn fetch(address: &str, port: u16, path: &str) -> Result<HttpAnswer, HttpError> {
    let addrs: Vec<SocketAddr> = match address.parse::<IpAddr>() {
        Ok(ip) => vec![SocketAddr::new(ip, port)],
        Err(_) => tokio::net::lookup_host((address, port))
            .await
            .map_err(|_| HttpError::Resolve)?
            .collect(),
    };
    let mut tcp = None;
    for a in addrs {
        if let Ok(s) = tokio::net::TcpStream::connect(a).await {
            tcp = Some(s);
            break;
        }
    }
    let tcp = tcp.ok_or(HttpError::Connect)?;
    let (mut sender, conn) =
        hyper::client::conn::http1::handshake(hyper_util::rt::TokioIo::new(tcp))
            .await
            .map_err(|_| HttpError::Protocol)?;
    let driver = tokio::spawn(async move {
        let _ = conn.await;
    });
    let result = async {
        let req = http::Request::builder()
            .method(http::Method::GET)
            .uri(path)
            .header(http::header::HOST, authority(address, port))
            .header(
                http::header::USER_AGENT,
                concat!("update-desk/", env!("CARGO_PKG_VERSION")),
            )
            .header(http::header::CONNECTION, "close")
            .body(Empty::<Bytes>::new())
            .map_err(|_| HttpError::Invalid)?;
        let resp = sender
            .send_request(req)
            .await
            .map_err(|_| HttpError::Protocol)?;
        let status = resp.status().as_u16();
        let mut body = resp.into_body();
        let mut buf = Vec::new();
        let mut truncated = false;
        while let Some(frame) = body.frame().await {
            let frame = frame.map_err(|_| HttpError::Protocol)?;
            if let Ok(data) = frame.into_data() {
                let room = HTTP_BODY_LIMIT - buf.len();
                if data.len() > room {
                    buf.extend_from_slice(&data[..room]);
                    truncated = true;
                    break;
                }
                buf.extend_from_slice(&data);
            }
        }
        Ok(HttpAnswer {
            status,
            body: buf,
            truncated,
        })
    }
    .await;
    driver.abort();
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// A one-shot server on the loopback answering `reply` to one request,
    /// returning its port and the request it read.
    async fn serve(reply: &'static [u8]) -> (u16, tokio::task::JoinHandle<Vec<u8>>) {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let h = tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            let mut req = Vec::new();
            let mut b = [0u8; 1024];
            while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = s.read(&mut b).await.unwrap();
                if n == 0 {
                    break;
                }
                req.extend_from_slice(&b[..n]);
            }
            s.write_all(reply).await.unwrap();
            s.shutdown().await.ok();
            req
        });
        (port, h)
    }

    #[tokio::test]
    async fn fetches_one_get_and_reads_the_body() {
        let (port, h) =
            serve(b"HTTP/1.1 200 OK\r\nContent-Length: 7\r\nConnection: close\r\n\r\nhealthy")
                .await;
        let a = http_get("127.0.0.1", port, "/health?x=1", HTTP_TIMEOUT)
            .await
            .unwrap();
        assert_eq!(a.status, 200);
        assert_eq!(a.body, b"healthy");
        assert!(!a.truncated);
        let req = String::from_utf8(h.await.unwrap()).unwrap();
        assert!(req.starts_with("GET /health?x=1 HTTP/1.1\r\n"), "{req}");
        assert!(
            req.contains(&format!("host: 127.0.0.1:{port}\r\n")),
            "{req}"
        );
    }

    /// A redirect is an answer like any other: never followed.
    #[tokio::test]
    async fn a_redirect_is_returned_not_followed() {
        let (port, h) = serve(
            b"HTTP/1.1 302 Found\r\nLocation: http://192.0.2.1/elsewhere\r\nContent-Length: 0\r\n\r\n",
        )
        .await;
        let a = http_get("127.0.0.1", port, "/", HTTP_TIMEOUT)
            .await
            .unwrap();
        assert_eq!(a.status, 302);
        h.await.unwrap();
    }

    #[tokio::test]
    async fn a_long_body_is_read_to_the_limit() {
        static BIG: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
        let big = BIG.get_or_init(|| {
            let mut v = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
                HTTP_BODY_LIMIT + 100
            )
            .into_bytes();
            v.extend(std::iter::repeat_n(b'a', HTTP_BODY_LIMIT + 100));
            v
        });
        let (port, _h) = serve(big).await;
        let a = http_get("127.0.0.1", port, "/", HTTP_TIMEOUT)
            .await
            .unwrap();
        assert_eq!(a.body.len(), HTTP_BODY_LIMIT);
        assert!(a.truncated);
    }

    #[tokio::test]
    async fn silence_times_out_and_bad_input_is_refused() {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let _keep = tokio::spawn(async move {
            let (_s, _) = l.accept().await.unwrap();
            tokio::time::sleep(Duration::from_secs(30)).await;
        });
        assert_eq!(
            http_get("127.0.0.1", port, "/", Duration::from_millis(200)).await,
            Err(HttpError::Timeout(Duration::from_millis(200)))
        );
        assert_eq!(
            http_get("127.0.0.1", port, "no-slash", HTTP_TIMEOUT).await,
            Err(HttpError::Invalid)
        );
        assert_eq!(
            http_get("127.0.0.1", port, "/a b", HTTP_TIMEOUT).await,
            Err(HttpError::Invalid)
        );
    }
}
