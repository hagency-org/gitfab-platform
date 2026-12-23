//! Executable probe for target qualification. It never binds a non-loopback interface.
use std::{env,io::{Read,Write},net::TcpListener};
fn main() {
    let port=env::var("PORT").unwrap().parse::<u16>().unwrap();
    let tag=env::var("DEMO_RELEASE_VERSION").unwrap();
    let sha=env::var("DEMO_GIT_SHA").unwrap();
    let listener=TcpListener::bind(("127.0.0.1",port)).unwrap();
    for mut s in listener.incoming().flatten(){
        let mut buffer=[0;2048];
        let n=s.read(&mut buffer).unwrap_or(0);
        let path=String::from_utf8_lossy(&buffer[..n]);
        let data=if path.starts_with("GET /health ") {
            r#"{"status":"ok"}"#.to_owned()
        }else if path.starts_with("GET /version "){
            // The negative case deliberately reports a different commit.
            let current=if tag=="v0.0.2" {"incorrect"} else {&sha};
            format!(r#"{{"version":"{tag}","git_sha":"{current}"}}"#)
        }else{"{}".into()};
        let _ = write!(s,"HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",data.len(),data);
    }
}
