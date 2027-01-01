//! A web server for tests.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

/// Answers requests on a port of its own. Returns its address.
pub fn serve(answer: impl Fn(&str, &mut TcpStream) + Send + Sync + 'static) -> String {
    serve_parts(move |path, _, connection| answer(path, connection))
}

/// Like [`serve`], and also gets the byte from which on the answer is wanted.
pub fn serve_parts(answer: impl Fn(&str, usize, &mut TcpStream) + Send + Sync + 'static) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let address = format!("http://{}", listener.local_addr().expect("an address"));
    let answer = Arc::new(answer);
    thread::spawn(move || {
        for mut connection in listener.incoming().flatten() {
            let answer = answer.clone();
            thread::spawn(move || {
                let mut lines = BufReader::new(connection.try_clone().expect("a connection")).lines();
                while let Some(Ok(request)) = lines.next() {
                    let headers = lines.by_ref().map_while(Result::ok).take_while(|line| !line.is_empty());
                    let range = headers.filter_map(|line| Some(line.strip_prefix("range: bytes=")?.to_owned())).last();
                    let from = range.map_or(0, |range| range.trim_end_matches('-').parse().expect("a byte"));
                    answer(request.split(' ').nth(1).expect("a path"), from, &mut connection);
                }
            });
        }
    });
    address
}

/// Sends an answer in this many pieces, with a pause before each.
pub fn send(connection: &mut TcpStream, status: &str, bytes: &[u8], pieces: usize) {
    let _ = write!(connection, "HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n", bytes.len());
    for piece in bytes.chunks(bytes.len().div_ceil(pieces).max(1)) {
        thread::sleep(Duration::from_millis(if pieces > 1 { 40 } else { 0 }));
        let _ = connection.write_all(piece);
    }
}
