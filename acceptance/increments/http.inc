use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

const SHA: &str = "0112233445566778899aabbccddeeff001122334";
const OTHER: &str = "0112233445566778899aabbccddeeff00112233e";

// A concurrent spawn can briefly inherit the port reservation before exec.
// Keep other child launches out until this service is actually listening.
static STARTUP: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct Service(Child, u16);
impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
impl Service {
    fn start() -> Self {
        let launch = STARTUP
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let port = TcpListener::bind(("127.0.0.1", 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let proc = Command::new(BIN)
            .arg("serve")
            .env_clear()
            .env("PORT", port.to_string())
            .env("DEMO_RELEASE_VERSION", "v3.8.5")
            .env("DEMO_GIT_SHA", SHA)
            .stdin(Stdio::null())
            .spawn()
            .unwrap();
        let mut s = Self(proc, port);
        let deadline = Instant::now() + Duration::from_secs(10);
        while TcpStream::connect(("127.0.0.1", port)).is_err() {
            assert!(
                Instant::now() < deadline && s.0.try_wait().unwrap().is_none(),
                "service did not start"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        drop(launch);
        assert!(s.send("GET", "/health", "", 200).contains("\"ok\""));
        assert!(s.send("GET", "/version", "", 200).contains(SHA));
        s
    }
    fn send(&self, method: &str, path: &str, body: &str, expected: u16) -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", self.1)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(6)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(6)))
            .unwrap();
        write!(stream,"{method} {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
        let mut raw = String::new();
        stream.take(2_097_152).read_to_string(&mut raw).unwrap();
        let (headers, text) = raw.split_once("\r\n\r\n").unwrap();
        let status = headers
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse::<u16>()
            .unwrap();
        if status == 404
            && expected != 404
            && (path.starts_with("/compare/")
                || path.starts_with("/tasks/view/")
                || path == "/review")
        {
            panic!("GITFAB_BEFORE: no route");
        }
        assert_eq!(status, expected, "{method} {path}");
        text.to_owned()
    }
}
