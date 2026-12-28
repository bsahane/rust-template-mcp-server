//! The real binary: startup, health check, TLS, slow clients and shutdown.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    time::{Duration, Instant},
};

struct Server {
    process: Child,
    port: u16,
    dir: PathBuf,
}

fn command(dir: &Path, vars: &[(&str, &str)]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_template-mcp-server"));
    // A directory without a .env, and none of the developer's own variables.
    command
        .current_dir(dir)
        .env_clear()
        .envs(vars.iter().copied());
    // Lets `make coverage` see what these processes run.
    if let Some(path) = std::env::var_os("LLVM_PROFILE_FILE") {
        command.env("LLVM_PROFILE_FILE", path);
    }
    command
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("mcp-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

impl Server {
    fn start(name: &str, extra: &[(&str, &str)]) -> Self {
        let dir = temp_dir(name);
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let port_text = port.to_string();
        let vars = [&[("ENABLE_AUTH", "false"), ("MCP_PORT", &port_text)], extra].concat();
        let process = command(&dir, &vars).stdout(Stdio::null()).spawn().unwrap();
        let mut server = Self { process, port, dir };
        let deadline = Instant::now() + Duration::from_secs(20);
        // Connecting is not enough: a process that another test is starting can hold a copy of the
        // listener above for a moment.
        while !server.healthcheck(extra).status.success() {
            assert!(
                server.process.try_wait().unwrap().is_none(),
                "server exited early"
            );
            assert!(Instant::now() < deadline, "server did not start");
            std::thread::sleep(Duration::from_millis(50));
        }
        server
    }

    fn connect(&self) -> TcpStream {
        let stream = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        stream
    }

    fn healthcheck(&self, extra: &[(&str, &str)]) -> Output {
        let port = self.port.to_string();
        let vars = [&[("ENABLE_AUTH", "false"), ("MCP_PORT", &port)], extra].concat();
        command(&self.dir, &vars)
            .arg("--healthcheck")
            .output()
            .unwrap()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn bad_configuration_stops_startup() {
    let dir = temp_dir("bad");
    let output = command(&dir, &[]).output().unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(!output.status.success());
    let log = String::from_utf8_lossy(&output.stdout);
    assert!(log.contains("SSO_CLIENT_ID is required"), "{log}");
}

#[test]
fn healthcheck_reflects_the_server() {
    let mut server = Server::start("health", &[]);
    let check = server.healthcheck(&[]);
    assert!(check.status.success(), "{check:?}");
    server.process.kill().unwrap();
    server.process.wait().unwrap();
    assert!(!server.healthcheck(&[]).status.success());
}

#[test]
fn metrics_are_exported() {
    let free = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = free.local_addr().unwrap().port();
    drop(free);
    let server = Server::start("metrics", &[("METRICS_PORT", &port.to_string())]);
    let send = |port: u16, request: &str| {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        response
    };
    let head = "Host: localhost\r\nConnection: close\r\nContent-Type: application/json\r\n\
        Accept: application/json, text/event-stream\r\n";
    let body = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"multiply_numbers","arguments":{"a":1,"b":2}}}"#;
    let length = body.len();
    send(
        server.port,
        &format!("POST /mcp HTTP/1.1\r\n{head}Content-Length: {length}\r\n\r\n{body}"),
    );

    let metrics = send(port, &format!("GET /metrics HTTP/1.1\r\n{head}\r\n"));
    assert!(
        metrics.contains(r#"mcp_tool_calls_total{tool="multiply_numbers",outcome="success"} 1"#),
        "{metrics}"
    );
    assert!(
        metrics.contains(r#"path="/mcp",status="200"} 1"#),
        "{metrics}"
    );
    // Not on the public port.
    assert!(
        send(server.port, &format!("GET /metrics HTTP/1.1\r\n{head}\r\n"))
            .starts_with("HTTP/1.1 404")
    );
}

#[cfg(unix)]
#[test]
fn sigterm_ends_streams_and_exits_cleanly() {
    let mut server = Server::start("term", &[("MCP_TRANSPORT_PROTOCOL", "sse")]);
    let mut stream = server.connect();
    stream
        .write_all(b"GET /sse HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .unwrap();
    assert!(stream.read(&mut [0; 512]).unwrap() > 0);
    let pid = server.process.id().to_string();
    let start = Instant::now();
    assert!(Command::new("kill").arg(&pid).status().unwrap().success());
    assert!(server.process.wait().unwrap().success());
    // Far below the 25 second drain limit: the open stream did not hold it up.
    assert!(start.elapsed() < Duration::from_secs(5));
}

#[test]
fn slow_clients_are_dropped() {
    let server = Server::start("slow", &[]);
    let start = Instant::now();
    let results = [&b""[..], b"GET /health HTTP/1.1\r\nHost: local"].map(|partial| {
        let mut stream = server.connect();
        stream.write_all(partial).unwrap();
        stream
    });
    for mut stream in results {
        // The server closes the connection: end of stream, a reset, or an error response.
        // A timeout here would be WouldBlock, meaning it is still open.
        if let Err(error) = stream.read_to_end(&mut Vec::new()) {
            assert_eq!(error.kind(), std::io::ErrorKind::ConnectionReset);
        }
    }
    assert!(start.elapsed() < Duration::from_secs(15));
}

#[test]
fn tls_serves_https_only() {
    let dir = temp_dir("certs");
    let (cert, key) = (dir.join("cert.pem"), dir.join("key.pem"));
    let created = Command::new("openssl")
        .args([
            "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
        ])
        .args(["-subj", "/CN=localhost", "-keyout"])
        .arg(&key)
        .arg("-out")
        .arg(&cert)
        .output()
        .expect("openssl is needed for this test");
    assert!(created.status.success());
    let tls = [
        ("MCP_SSL_CERTFILE", cert.to_str().unwrap()),
        ("MCP_SSL_KEYFILE", key.to_str().unwrap()),
    ];
    let server = Server::start("tls", &tls);
    let output = server.healthcheck(&tls);
    assert!(output.status.success(), "{output:?}");
    // The same check over plain HTTP must fail.
    assert!(!server.healthcheck(&[]).status.success());
    std::fs::remove_dir_all(&dir).unwrap();
}
