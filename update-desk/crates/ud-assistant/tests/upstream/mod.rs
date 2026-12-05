//! A GitHub-like releases endpoint for the card checker's own client: a
//! TLS server on the loopback with `ud-adapters`' test certificate for
//! `registry.example`, reached through a connector that resolves every
//! name to a public test address, so the client's address filter is the
//! application's.
#![allow(dead_code)]

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use ud_adapters::checker_fetch::{CheckerHttp, Connector};

const CA: &[u8] = include_bytes!("../../../ud-adapters/tests/fixtures/checker-tls/ca.der");
const LEAF: &[u8] = include_bytes!("../../../ud-adapters/tests/fixtures/checker-tls/leaf.der");
const LEAF_KEY: &[u8] =
    include_bytes!("../../../ud-adapters/tests/fixtures/checker-tls/leaf.key.der");

/// The base the checker's `Endpoints::github` is set to.
pub const GITHUB: &str = "https://registry.example";

/// The checker's client, reaching a server whose every answer lists one
/// published release, `tag`.
pub async fn releases(tag: &str) -> Arc<CheckerHttp> {
    let body = serde_json::json!([{
        "tag_name": tag, "draft": false, "prerelease": false,
        "published_at": "2026-11-01T00:00:00Z",
    }])
    .to_string();
    let server = json_server(body).await;
    Arc::new(
        CheckerHttp::with_connector(
            Arc::new(ToServer(server)),
            &[CA.to_vec()],
            Duration::from_secs(10),
        )
        .unwrap(),
    )
}

async fn json_server(body: String) -> SocketAddr {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![rustls::pki_types::CertificateDer::from(LEAF.to_vec())],
            rustls::pki_types::PrivateKeyDer::Pkcs8(LEAF_KEY.to_vec().into()),
        )
        .unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            let acceptor = acceptor.clone();
            let body = body.clone();
            tokio::spawn(async move {
                let Ok(mut tls) = acceptor.accept(tcp).await else {
                    return;
                };
                let mut got = Vec::new();
                let mut buf = [0u8; 4096];
                while !got.windows(4).any(|w| w == b"\r\n\r\n") {
                    match tls.read(&mut buf).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => got.extend_from_slice(&buf[..n]),
                    }
                }
                let reply = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = tls.write_all(reply.as_bytes()).await;
                let _ = tls.shutdown().await;
            });
        }
    });
    addr
}

struct ToServer(SocketAddr);

#[async_trait::async_trait]
impl Connector for ToServer {
    async fn resolve(&self, _host: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
        Ok(vec![SocketAddr::new(
            "93.184.216.34".parse().unwrap(),
            port,
        )])
    }

    async fn connect(&self, _addr: SocketAddr) -> std::io::Result<tokio::net::TcpStream> {
        tokio::net::TcpStream::connect(self.0).await
    }
}
