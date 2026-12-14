//! A local HTTP server that plays the instance: it answers each request with the next of the
//! answers it was given, and keeps what it received.

#![allow(dead_code)] // Each test file uses a part.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

// Built from parts, so that secret scanners do not take it for a real key.
pub fn key() -> String {
    format!("sk_{}", "0123456789abcdef".repeat(4))
}

#[derive(Debug, Clone)]
pub struct Request {
    pub method: String,
    pub target: String,
    /// By lower-case name.
    pub headers: HashMap<String, String>,
    /// The request's head as it came, for checks of everything in it.
    pub head: String,
    pub body: String,
}

#[derive(Debug, Clone)]
pub enum Answer {
    /// A status, its headers, and its body.
    Http(u16, Vec<(&'static str, String)>, String),
    /// Waits, then answers.
    Late(Duration, Box<Answer>),
    /// Closes the connection without an answer.
    Close,
}

impl Answer {
    pub fn json(status: u16, body: &str) -> Self {
        Self::Http(status, Vec::new(), body.to_owned())
    }

    pub fn stored(stored: u64) -> Self {
        Self::json(
            202,
            &format!(r#"{{"stored":{stored},"tooOld":0,"ignored":0}}"#),
        )
    }

    /// A 429 or 503 with `Retry-After`.
    pub fn retry(status: u16, code: &str, seconds: &str) -> Self {
        Self::Http(
            status,
            vec![("Retry-After", seconds.to_owned())],
            format!(r#"{{"error":"{code}","message":"Try again."}}"#),
        )
    }
}

pub struct Server {
    pub origin: String,
    requests: Arc<Mutex<Vec<Request>>>,
    thread: Option<JoinHandle<()>>,
}

impl Server {
    pub fn start(answers: Vec<Answer>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a free port");
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let kept = Arc::clone(&requests);
        let thread = thread::spawn(move || {
            for answer in answers {
                let (stream, _) = listener.accept().expect("a connection");
                if let Some(request) = read_request(&stream) {
                    kept.lock().unwrap().push(request);
                }
                write_answer(stream, answer);
            }
        });
        Self {
            origin,
            requests,
            thread: Some(thread),
        }
    }

    /// What the server received, once it gave every answer.
    pub fn finish(mut self) -> Vec<Request> {
        self.thread
            .take()
            .unwrap()
            .join()
            .expect("the server to run");
        self.requests.lock().unwrap().clone()
    }
}

fn read_request(stream: &TcpStream) -> Option<Request> {
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut reader = BufReader::new(stream);
    let mut head = String::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).ok()? == 0 {
            return None;
        }
        head.push_str(&line);
        if line == "\r\n" {
            break;
        }
    }
    let mut lines = head.lines();
    let mut start = lines.next()?.split(' ');
    let method = start.next()?.to_owned();
    let target = start.next()?.to_owned();
    let headers: HashMap<String, String> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.to_ascii_lowercase(), value.trim().to_owned()))
        .collect();
    // A GET has no body, and no Content-Length.
    let length: usize = match headers.get("content-length") {
        Some(length) => length.parse().ok()?,
        None => 0,
    };
    let mut body = vec![0; length];
    reader.read_exact(&mut body).ok()?;
    Some(Request {
        method,
        target,
        headers,
        head,
        body: String::from_utf8(body).ok()?,
    })
}

fn write_answer(mut stream: TcpStream, answer: Answer) {
    match answer {
        Answer::Close => {}
        Answer::Late(wait, answer) => {
            thread::sleep(wait);
            write_answer(stream, *answer);
        }
        Answer::Http(status, headers, body) => {
            let mut text = format!(
                "HTTP/1.1 {status} Status\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
                body.len()
            );
            for (name, value) in headers {
                text.push_str(&format!("{name}: {value}\r\n"));
            }
            text.push_str("\r\n");
            text.push_str(&body);
            // The client may have given up already, after its timeout.
            let _ = stream.write_all(text.as_bytes());
        }
    }
}

/// A listener that answers nothing, to check that no request was even tried.
pub struct Silent {
    listener: TcpListener,
    pub origin: String,
}

impl Silent {
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a free port");
        let origin = format!("http://{}", listener.local_addr().unwrap());
        Self { listener, origin }
    }

    pub fn assert_nothing_came(&self) {
        // The system accepts a connection before the program does, so one would be waiting.
        self.listener.set_nonblocking(true).unwrap();
        match self.listener.accept() {
            Err(error) if error.kind() == ErrorKind::WouldBlock => {}
            other => panic!("a connection came: {other:?}"),
        }
    }
}
