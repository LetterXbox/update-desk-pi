//! proc: `update-desk serve` on a LAN address over plain HTTP (DESIGN 14.8).

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Kills the server however the test ends.
struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// Starts the desk on `0.0.0.0:<port>` and returns it once it answers on
/// the port, with the setup code it printed (owner decision 62), or `None`
/// if it exited first (the port was taken meanwhile).
fn start(
    state: &std::path::Path,
    home: &std::path::Path,
    port: u16,
) -> Option<(Server, Option<String>)> {
    let origin = format!("http://192.0.2.10:{port}");
    let mut child = Command::new(env!("CARGO_BIN_EXE_update-desk"))
        .arg("serve")
        .arg("--state")
        .arg(state)
        .args(["--bind", &format!("0.0.0.0:{port}"), "--origin", &origin])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", home)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let stdout = child.stdout.take().unwrap();
    let mut server = Server(child);
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut code = None;
    loop {
        match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(line) if line.starts_with("Update Desk listening on") => {
                assert_eq!(line, format!("Update Desk listening on {origin}"));
                break;
            }
            Ok(line) if line.starts_with("No password is set") => {
                code = line.rsplit(' ').next().map(str::to_owned);
            }
            Ok(_) => {}
            // Output closed: the process ended before it listened.
            Err(mpsc::RecvTimeoutError::Disconnected) => return None,
            Err(mpsc::RecvTimeoutError::Timeout) => panic!("the server did not start"),
        }
    }
    // The listener comes up just after that line; a bind failure ends the
    // process instead.
    loop {
        if server.0.try_wait().unwrap().is_some() {
            return None;
        }
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return Some((server, code));
        }
        assert!(Instant::now() < deadline, "the server never listened");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// A non-loopback `--bind` without TLS or a proxy, which the old startup
/// refused, starts and serves the desk's own page.
#[test]
fn lan_bind_starts_without_tls_or_proxy() {
    let d = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let ((server, _), port) = (0..5)
        .find_map(|_| {
            let port = free_port();
            start(&d.path().join("state"), d.path(), port).map(|s| (s, port))
        })
        .expect("no free port after 5 attempts");

    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    write!(
        stream,
        "GET / HTTP/1.1\r\nHost: 192.0.2.10:{port}\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    // Only Update Desk answers like this: its page, a session cookie for
    // plain HTTP (no Secure flag) and its CSRF meta tag.
    let (head, body) = response.split_once("\r\n\r\n").unwrap_or((&response, ""));
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    let cookie = head
        .lines()
        .find(|l| {
            l.to_ascii_lowercase()
                .starts_with("set-cookie: ud_session=")
        })
        .unwrap_or_else(|| panic!("no session cookie: {head}"));
    assert!(!cookie.contains("Secure"), "{cookie}");
    assert!(body.contains(r#"name="ud-csrf""#), "not the desk's page");
    drop(server);
}

/// One request on its own connection: the response's head and body.
fn http(port: u16, request: &str) -> (String, String) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    stream.write_all(request.as_bytes()).unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    let (head, body) = response.split_once("\r\n\r\n").unwrap_or((&response, ""));
    (head.to_owned(), body.to_owned())
}

/// Owner decisions 52 and 62, audit A-M1, through the real binary: without
/// a password `serve` prints a one-time setup code; a request to another
/// name is refused; the first password is set in Settings only with that
/// code, once.
#[test]
fn setup_code_printed_and_needed_for_the_first_password() {
    let d = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let ((server, code), port) = (0..5)
        .find_map(|_| {
            let port = free_port();
            start(&d.path().join("state"), d.path(), port).map(|s| (s, port))
        })
        .expect("no free port after 5 attempts");
    let code = code.expect("a setup code in the startup output");
    assert_eq!(code.len(), 32, "{code}");
    assert!(code.bytes().all(|b| b.is_ascii_hexdigit()), "{code}");
    let host = format!("192.0.2.10:{port}");
    let origin = format!("http://{host}");

    // DNS rebinding: another name gets nothing.
    let (head, _) = http(
        port,
        &format!("GET / HTTP/1.1\r\nHost: attacker.example:{port}\r\nConnection: close\r\n\r\n"),
    );
    assert!(head.starts_with("HTTP/1.1 403"), "{head}");
    assert!(
        head.to_ascii_lowercase()
            .contains("x-ud-refusal: host_rejected"),
        "{head}"
    );

    let (head, body) = http(
        port,
        &format!("GET / HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n"),
    );
    let cookie = head
        .lines()
        .find_map(|l| {
            l.to_ascii_lowercase().starts_with("set-cookie: ").then(|| {
                l["set-cookie: ".len()..]
                    .split(';')
                    .next()
                    .unwrap()
                    .to_owned()
            })
        })
        .unwrap_or_else(|| panic!("no session cookie: {head}"));
    let i = body.find(r#"name="ud-csrf" content=""#).unwrap() + r#"name="ud-csrf" content=""#.len();
    let csrf = &body[i..i + body[i..].find('"').unwrap()];
    let set = |code: &str| {
        let json = format!(
            r#"{{"setup_code":"{code}","password":"correct horse battery staple","confirm":"correct horse battery staple"}}"#
        );
        http(
            port,
            &format!(
                "POST /api/auth/password HTTP/1.1\r\nHost: {host}\r\nOrigin: {origin}\r\n\
                 Cookie: {cookie}\r\nX-UD-CSRF: {csrf}\r\nContent-Type: application/json\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{json}",
                json.len()
            ),
        )
        .0
    };
    let head = set(&"0".repeat(32));
    assert!(head.starts_with("HTTP/1.1 403"), "{head}");
    let head = set(&code);
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    drop(server);
    let s = ud_store::Store::open(&d.path().join("state")).unwrap();
    assert!(s.owner_exists().unwrap());
}

/// Review P216-C4 (designer's call, coordinator): a state directory whose
/// path OpenSSH would misread in its `known_hosts` option refuses to
/// start, with and without `--pi-updates`, saying to use a plain path;
/// nothing is created there.
#[test]
fn state_directory_ssh_would_misread_refuses_start() {
    let d = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    for name in ["state dir", "state%h", "state$x", "state~", "state'q"] {
        let state = d.path().join(name);
        for pi in [false, true] {
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_update-desk"));
            cmd.arg("serve")
                .arg("--state")
                .arg(&state)
                .args(["--bind", "127.0.0.1:0"]);
            if pi {
                cmd.arg("--pi-updates");
            }
            let out = cmd
                .env_clear()
                .env("PATH", "/usr/bin:/bin")
                .env("HOME", d.path())
                .stdin(Stdio::null())
                .output()
                .unwrap();
            assert!(!out.status.success(), "{name} {pi}");
            let err = String::from_utf8_lossy(&out.stderr);
            assert!(
                err.contains("use a plain path for --state"),
                "{name} {pi}: {err}"
            );
            assert!(!state.exists(), "{name} {pi}: nothing created");
        }
    }
}
