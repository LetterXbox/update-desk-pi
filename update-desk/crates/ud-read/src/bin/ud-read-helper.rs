//! The staged read helper (DESIGN 3.7.0): one JSON request on standard
//! input (or as its only argument), one JSON response on standard output.
//! It reads only beneath the request's root, under the read contract, and
//! writes nothing else.

use std::io::{Read, Write};

fn main() {
    let mut args = std::env::args_os().skip(1);
    let req = match (args.next(), args.next()) {
        (None, _) => {
            let mut buf = Vec::new();
            let limit = ud_read::limits::REQUEST_BYTES as u64;
            match std::io::stdin()
                .lock()
                .take(limit + 1)
                .read_to_end(&mut buf)
            {
                Ok(n) if n as u64 <= limit => String::from_utf8(buf).unwrap_or_default(),
                _ => String::new(),
            }
        }
        (Some(req), None) => req.into_string().unwrap_or_default(),
        (Some(_), Some(_)) => {
            eprintln!("usage: ud-read-helper [REQUEST-JSON] < REQUEST-JSON");
            std::process::exit(2);
        }
    };
    let out = ud_read::serve_json(&req);
    let mut stdout = std::io::stdout().lock();
    if stdout
        .write_all(out.as_bytes())
        .and_then(|()| stdout.write_all(b"\n"))
        .and_then(|()| stdout.flush())
        .is_err()
    {
        std::process::exit(1);
    }
}
