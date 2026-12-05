//! JSONL framing (DESIGN 7.5).

use ud_assistant::jsonl::{JsonlError, JsonlReader};

async fn records(input: &[u8], limit: usize) -> Result<Vec<Vec<u8>>, JsonlError> {
    let mut r = JsonlReader::with_limit(input, limit);
    let mut out = Vec::new();
    while let Some(rec) = r.next_record().await? {
        out.push(rec);
    }
    Ok(out)
}

#[tokio::test]
async fn u2028_not_boundary() {
    let input = "{\"a\":\"x\u{2028}y\u{2029}z\"}\n{\"b\":1}\n";
    let got = records(input.as_bytes(), 1024).await.unwrap();
    assert_eq!(got.len(), 2);
    let v: serde_json::Value = serde_json::from_slice(&got[0]).unwrap();
    assert_eq!(v["a"], "x\u{2028}y\u{2029}z");
}

#[tokio::test]
async fn crlf_accepted() {
    let got = records(b"{\"a\":1}\r\n{\"b\":2}\n{\"c\":3}\r\n", 1024)
        .await
        .unwrap();
    assert_eq!(
        got,
        [
            b"{\"a\":1}".to_vec(),
            b"{\"b\":2}".to_vec(),
            b"{\"c\":3}".to_vec()
        ]
    );
    // A lone CR inside a record is kept; only one before the LF goes.
    let got = records(b"a\rb\r\r\n", 1024).await.unwrap();
    assert_eq!(got, [b"a\rb\r".to_vec()]);
}

#[tokio::test]
async fn record_limit_is_exact() {
    let at = [vec![b'x'; 16], b"\r\n".to_vec()].concat();
    assert_eq!(records(&at, 16).await.unwrap(), [vec![b'x'; 16]]);
    let over = [vec![b'x'; 17], b"\n".to_vec()].concat();
    assert_eq!(records(&over, 16).await, Err(JsonlError::TooLarge));
    // Without any LF, reading stops once the limit is passed.
    let endless = vec![b'x'; 1024];
    assert_eq!(records(&endless, 16).await, Err(JsonlError::TooLarge));
    // A last record without LF is still a record.
    assert_eq!(records(b"{}", 16).await.unwrap(), [b"{}".to_vec()]);
}

/// Review P40-C8: only a CR before an LF is dropped; at the end of the
/// stream without LF it is part of the record.
#[tokio::test]
async fn cr_at_eof_kept() {
    assert_eq!(records(b"abc\r", 1024).await.unwrap(), [b"abc\r".to_vec()]);
    assert_eq!(records(b"abcd\r", 4).await, Err(JsonlError::TooLarge));
}
