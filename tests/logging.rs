//! The server binary must not run silent: an operator (or `docker logs`)
//! has to be able to see that it started, where it is listening, and what
//! it answered. The break this catches is a dropped logger init or access
//! log — the server keeps serving while saying nothing.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .expect("bind an ephemeral port")
        .local_addr()
        .expect("local addr")
        .port()
}

fn spawn_reader<R: Read + Send + 'static>(reader: R) -> Arc<Mutex<String>> {
    let captured = Arc::new(Mutex::new(String::new()));
    let sink = Arc::clone(&captured);
    thread::spawn(move || {
        for line in BufReader::new(reader).lines() {
            let Ok(line) = line else { break };
            sink.lock().expect("capture lock").push_str(&line);
            sink.lock().expect("capture lock").push('\n');
        }
    });
    captured
}

fn health_check(child: &mut Child, port: u16, captured: &Arc<Mutex<String>>) {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(status) = child.try_wait().expect("poll the server") {
            panic!(
                "server exited early with {status}; stderr so far:\n{}",
                captured.lock().expect("capture lock")
            );
        }
        if deadline.elapsed() > Duration::from_secs(15) {
            panic!(
                "server never answered /api/health; stderr so far:\n{}",
                captured.lock().expect("capture lock")
            );
        }
        let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port)) else {
            thread::sleep(Duration::from_millis(50));
            continue;
        };
        stream
            .set_read_timeout(Some(Duration::from_millis(500)))
            .expect("set read timeout");
        if stream
            .write_all(b"GET /api/health HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
            .is_err()
        {
            thread::sleep(Duration::from_millis(50));
            continue;
        }
        let mut response = String::new();
        let mut buf = [0u8; 1024];
        loop {
            match stream.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => response.push_str(&String::from_utf8_lossy(&buf[..n])),
                Err(_) => break,
            }
        }
        if response.contains(r#"{"ok":true}"#) {
            return;
        }
        thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn server_binary_logs_startup_and_requests_to_stderr() {
    let dir = tempfile::tempdir().expect("temp data dir");
    let port = free_port();
    let listen = format!("127.0.0.1:{port}");

    let mut child = Command::new(env!("CARGO_BIN_EXE_nubeshelf"))
        .args(["--listen", &listen, "--data-dir"])
        .arg(dir.path())
        // The default level must produce output with no help from the
        // environment, so a stray RUST_LOG in CI cannot silence the binary.
        .env_remove("RUST_LOG")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn the server binary");

    let stderr = spawn_reader(child.stderr.take().expect("stderr pipe"));
    let stdout = spawn_reader(child.stdout.take().expect("stdout pipe"));

    health_check(&mut child, port, &stderr);
    // The access log line is written after the response; give the reader
    // thread a moment to drain it before killing the process.
    thread::sleep(Duration::from_millis(200));

    child.kill().expect("stop the server");
    child.wait().expect("reap the server");
    thread::sleep(Duration::from_millis(200));

    let stderr = stderr.lock().expect("capture lock").clone();
    let stdout = stdout.lock().expect("capture lock").clone();

    // The listen address must be printed as a URL, not a bare
    // `host:port`: VS Code's output-based port detection scans terminal
    // output for URLs, so the bare form is never auto-forwarded.
    let listen_url = format!("http://{listen}");
    assert!(
        stderr.contains(&listen_url),
        "stderr should name the listen URL {listen_url}; got:\n{stderr}"
    );
    assert!(
        stderr.contains("/api/health") && stderr.contains("200"),
        "stderr should carry an access-log line for the health request; got:\n{stderr}"
    );
    assert!(
        stdout.is_empty(),
        "server mode must keep stdout clean (logs go to stderr); got:\n{stdout}"
    );
}
