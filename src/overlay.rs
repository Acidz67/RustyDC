//! A small web page with the live readings, for OBS Studio to show as a
//! Browser source.
//!
//! The server only answers this computer, and only ever shows readings. There
//! is no way to control the supply through it.

use crate::device::{Decimals, Measurement};
use serde::{Deserialize, Serialize};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const PAGE: &str = include_str!("overlay.html");
const MAX_CONNECTIONS: usize = 16;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Style {
    pub show_watts: bool,
    /// A dark panel behind the figures, instead of nothing.
    pub background: bool,
}

#[derive(Clone, Copy, Default, PartialEq)]
struct State {
    decimals: Option<Decimals>,
    reading: Option<Measurement>,
    style: Style,
}

/// The latest reading, shared between the connection to the supply and the
/// overlay, so that neither depends on the window being visible.
#[derive(Clone, Default)]
pub struct Live(Arc<Mutex<State>>);

impl Live {
    pub fn set_decimals(&self, decimals: Decimals) {
        self.0.lock().unwrap().decimals = Some(decimals);
    }

    pub fn set_reading(&self, reading: Option<Measurement>) {
        self.0.lock().unwrap().reading = reading;
    }

    pub fn set_style(&self, style: Style) {
        self.0.lock().unwrap().style = style;
    }

    /// One line, as the page expects it.
    fn json(&self) -> String {
        #[derive(Serialize)]
        struct Message {
            volts: Option<String>,
            amps: Option<String>,
            watts: Option<String>,
            #[serde(flatten)]
            style: Style,
        }
        let state = *self.0.lock().unwrap();
        let (volts, amps, watts) = match (state.reading, state.decimals) {
            (Some(m), Some(d)) => (
                Some(format!("{:.*}", d.voltage.into(), m.voltage)),
                Some(format!("{:.*}", d.current.into(), m.current)),
                Some(format!("{:.*}", d.power.into(), m.power)),
            ),
            _ => (None, None, None),
        };
        let message = Message {
            volts,
            amps,
            watts,
            style: state.style,
        };
        serde_json::to_string(&message).expect("plain text always serialises")
    }
}

/// The running server. Dropping it stops it.
pub struct Overlay {
    port: u16,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Overlay {
    /// Port 0 picks any free one.
    pub fn start(port: u16, live: Live) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
        let port = listener.local_addr()?.port();
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let thread = std::thread::spawn(move || accept(&listener, &live, &stopping));
        Ok(Self {
            port,
            stop,
            thread: Some(thread),
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/", self.port)
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // Wakes the thread, which is waiting for a connection.
        let woken = TcpStream::connect((Ipv4Addr::LOCALHOST, self.port)).is_ok();
        if let Some(thread) = self.thread.take()
            && woken
        {
            let _ = thread.join();
        }
    }
}

fn accept(listener: &TcpListener, live: &Live, stop: &Arc<AtomicBool>) {
    let open = Arc::new(AtomicUsize::new(0));
    for stream in listener.incoming() {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        let Ok(stream) = stream else {
            // Usually too many open files; do not spin while that lasts.
            std::thread::sleep(Duration::from_millis(100));
            continue;
        };
        if open.fetch_add(1, Ordering::Relaxed) >= MAX_CONNECTIONS {
            open.fetch_sub(1, Ordering::Relaxed);
            continue;
        }
        let (live, stop, open) = (live.clone(), stop.clone(), open.clone());
        std::thread::spawn(move || {
            // An error here only means that the page was closed.
            let _ = answer(stream, &live, &stop);
            open.fetch_sub(1, Ordering::Relaxed);
        });
    }
}

fn answer(mut stream: TcpStream, live: &Live, stop: &AtomicBool) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    let mut lines = BufReader::new((&stream).take(8192)).lines();
    let request = lines.next().transpose()?.unwrap_or_default();
    let mut local = false;
    for line in lines {
        let line = line?;
        if line.is_empty() {
            break;
        }
        // Refusing other names stops a web site from reading this through a
        // name of its own that points at this computer.
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("host")
        {
            let host = value
                .trim()
                .rsplit_once(':')
                .map_or(value.trim(), |(host, _)| host);
            local = matches!(host, "127.0.0.1" | "localhost");
        }
    }
    let mut words = request.split(' ');
    let (method, target) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
    let path = target.split('?').next().unwrap_or("");
    match (local, method, path) {
        (true, "GET", "/") => respond(&mut stream, "200 OK", "text/html; charset=utf-8", PAGE),
        (true, "GET", "/events") => stream_readings(&mut stream, live, stop),
        (true, ..) => respond(&mut stream, "404 Not Found", "text/plain", "Not found\n"),
        (false, ..) => respond(&mut stream, "403 Forbidden", "text/plain", "Forbidden\n"),
    }
}

fn respond(stream: &mut TcpStream, status: &str, kind: &str, body: &str) -> io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

/// Send each change as it happens, and something every second regardless, so
/// that a closed page is noticed.
fn stream_readings(stream: &mut TcpStream, live: &Live, stop: &AtomicBool) -> io::Result<()> {
    stream.set_nodelay(true)?;
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\n\
         Connection: close\r\n\r\nretry: 1000\n\n"
    )?;
    let mut sent = String::new();
    let mut sent_at = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        let now = live.json();
        if now != sent || sent_at.elapsed() >= Duration::from_secs(1) {
            write!(stream, "data: {now}\n\n")?;
            sent = now;
            sent_at = Instant::now();
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get(overlay: &Overlay, path: &str, host: &str) -> BufReader<TcpStream> {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, overlay.port())).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        write!(stream, "GET {path} HTTP/1.1\r\nHost: {host}\r\n\r\n").unwrap();
        BufReader::new(stream)
    }

    fn status(overlay: &Overlay, path: &str, host: &str) -> String {
        let mut text = String::new();
        get(overlay, path, host).read_line(&mut text).unwrap();
        text.trim().into()
    }

    #[test]
    fn serves_the_page_to_this_computer_only() {
        let overlay = Overlay::start(0, Live::default()).unwrap();
        assert_eq!(status(&overlay, "/", "127.0.0.1:1"), "HTTP/1.1 200 OK");
        assert_eq!(status(&overlay, "/?x=1", "localhost"), "HTTP/1.1 200 OK");
        assert_eq!(
            status(&overlay, "/other", "localhost"),
            "HTTP/1.1 404 Not Found"
        );
        assert_eq!(
            status(&overlay, "/", "example.com"),
            "HTTP/1.1 403 Forbidden"
        );
    }

    #[test]
    fn streams_readings_as_they_change() {
        let live = Live::default();
        let overlay = Overlay::start(0, live.clone()).unwrap();
        let mut lines = get(&overlay, "/events", "127.0.0.1")
            .lines()
            .map(Result::unwrap);
        let mut next = || {
            let line = lines.find(|l| l.starts_with("data: ")).unwrap();
            serde_json::from_str::<serde_json::Value>(&line[6..]).unwrap()
        };
        assert!(next()["volts"].is_null());
        // Both changes at once, or the page could be sent one without the other.
        *live.0.lock().unwrap() = State {
            decimals: Some(Decimals {
                voltage: 2,
                current: 3,
                power: 3,
            }),
            reading: Some(Measurement {
                voltage: 5.0,
                current: 0.25,
                power: 1.25,
            }),
            style: Style {
                show_watts: true,
                background: false,
            },
        };
        let shown = next();
        assert_eq!(
            (&shown["volts"], &shown["amps"]),
            (&"5.00".into(), &"0.250".into())
        );
        assert_eq!(
            (&shown["watts"], &shown["show_watts"]),
            (&"1.250".into(), &true.into())
        );
        live.set_reading(None);
        assert!(next()["amps"].is_null());
    }

    #[test]
    fn stopping_frees_the_port() {
        let overlay = Overlay::start(0, Live::default()).unwrap();
        let port = overlay.port();
        assert!(Overlay::start(port, Live::default()).is_err());
        drop(overlay);
        assert!(TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_err());
    }
}
