//! Run the actual protected probe twice against a slow-starting local test service.
include!("../../acceptance/increments/http.inc");

const BIN: &str = env!("PROBE_EXE");

fn serve() {
    // Deliberately expose any overlap between launching a child and readiness.
    std::fs::File::create_new("starting").expect("overlapping HTTP service starts");
    std::thread::sleep(Duration::from_millis(120));
    let port = std::env::var("PORT").unwrap().parse::<u16>().unwrap();
    let socket = TcpListener::bind(("127.0.0.1", port)).unwrap();
    std::fs::remove_file("starting").unwrap();
    for mut client in socket.incoming().flatten() {
        use std::io::{BufRead, BufReader};
        let mut lines = BufReader::new(&client).lines().map_while(Result::ok);
        let Some(line) = lines.next() else { continue };
        for header in lines {
            if header.is_empty() {
                break;
            }
        }
        let body = match line.split_whitespace().nth(1).unwrap() {
            "/health" => r#"{"status":"ok"}"#,
            "/version" => SHA,
            "/active" => OTHER,
            _ => panic!("unexpected request"),
        };
        write!(
            client,
            "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
    }
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("serve") {
        return serve();
    }
    let ready = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        let launch = || {
            ready.wait();
            Service::start()
        };
        let second = scope.spawn(launch);
        let a = launch();
        let b = second.join().unwrap();
        assert_ne!(a.1, b.1);
        for service in [a, b] {
            assert_eq!(service.send("GET", "/active", "", 200), OTHER);
        }
    });
}
