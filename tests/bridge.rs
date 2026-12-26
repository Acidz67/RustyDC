//! The Wi-Fi connection, talking over a real socket to a stand-in for the
//! ESP32 that behaves as `firmware/rustydc_bridge` does.

use rustydc::bridge;
use rustydc::device::Supply;
use rustydc::log::Log;
use rustydc::modbus::{Client, Link};
use rustydc::sim::{SimLink, SimSupply};
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread::sleep;
use std::time::Duration;

const PASSWORD: &str = "correct horse";
const CHALLENGE: &str = "00112233445566778899aabbccddeeff";

/// Serves one connection, then hands the socket to `then` if it got in.
fn bridge(verdict: &'static str, then: impl FnOnce(TcpStream) + Send + 'static) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        writeln!(stream, "RUSTYDC1 {CHALLENGE}").unwrap();
        let mut answer = String::new();
        BufReader::new(stream.try_clone().unwrap())
            .read_line(&mut answer)
            .unwrap();
        if answer.trim_end() != bridge::response(PASSWORD, CHALLENGE) {
            writeln!(stream, "DENIED").unwrap();
            return;
        }
        writeln!(stream, "{verdict}").unwrap();
        if verdict == "OK" {
            then(stream);
        }
    });
    address
}

fn next_request(stream: &mut TcpStream) -> Option<(u8, [u8; 8])> {
    let mut message = [0; 9];
    stream.read_exact(&mut message).ok()?;
    Some((message[0], message[1..].try_into().unwrap()))
}

fn ask(supply: &mut SimLink, request: &[u8]) -> Vec<u8> {
    supply.write_all(request).unwrap();
    let mut reply = vec![];
    let mut buffer = [0; 64];
    while let Ok(n) = supply.read(&mut buffer) {
        reply.extend(&buffer[..n]);
    }
    reply
}

fn framed(number: u8, reply: &[u8]) -> Vec<u8> {
    [&[number, reply.len() as u8], reply].concat()
}

fn client(link: Box<dyn Link>) -> Client {
    Client::new(link, 1, Log::default())
}

fn refusal(address: &str, password: &str) -> ErrorKind {
    bridge::open(address, password).err().unwrap().kind()
}

#[test]
fn controls_a_supply() {
    let address = bridge("OK", |mut stream| {
        let mut supply = SimLink::new(SimSupply::rs305p());
        while let Some((number, request)) = next_request(&mut stream) {
            // In two pieces, as a network may deliver it.
            let message = framed(number, &ask(&mut supply, &request));
            stream.write_all(&message[..4]).unwrap();
            sleep(Duration::from_millis(2));
            stream.write_all(&message[4..]).unwrap();
        }
    });
    let link = bridge::open(&address, PASSWORD).unwrap();
    let mut supply = Supply::identify(client(link)).unwrap();
    assert_eq!(supply.identity.title(), "RS305P");
    supply.set_voltage(8.0).unwrap();
    supply.set_output(true).unwrap();
    assert_eq!(supply.measure().unwrap().voltage, 8.0);
}

#[test]
fn a_late_reply_is_not_taken_for_the_next_one() {
    let address = bridge("OK", |mut stream| {
        let mut supply = SimLink::new(SimSupply::rs305p());
        let (first, request) = next_request(&mut stream).unwrap();
        let late = framed(first, &ask(&mut supply, &request));
        let (second, request) = next_request(&mut stream).unwrap();
        stream.write_all(&late).unwrap();
        sleep(Duration::from_millis(20));
        let reply = ask(&mut supply, &request);
        stream.write_all(&framed(second, &reply)).unwrap();
        let _ = next_request(&mut stream);
    });
    let mut client = client(bridge::open(&address, PASSWORD).unwrap());
    client.attempts = 1;
    client.timeout = Duration::from_millis(50);
    client.read(0x03, 1).unwrap_err();
    client.timeout = Duration::from_secs(5);
    // Register 3 holds the model, 305, and register 1 the output, off.
    assert_eq!(client.read(0x01, 1).unwrap(), [0]);
}

#[test]
fn a_closed_connection_is_noticed() {
    let address = bridge("OK", drop);
    let mut client = client(bridge::open(&address, PASSWORD).unwrap());
    let error = client.read(0x01, 1).unwrap_err();
    assert!(matches!(error, rustydc::modbus::Error::Io(_)), "{error}");
}

#[test]
fn refusals_are_told_apart() {
    assert_eq!(
        refusal(&bridge("OK", drop), "wrong"),
        ErrorKind::PermissionDenied
    );
    assert_eq!(
        refusal(&bridge("BUSY", drop), PASSWORD),
        ErrorKind::ResourceBusy
    );
    assert_eq!(
        refusal(&bridge("HELLO", drop), PASSWORD),
        ErrorKind::InvalidData
    );
    assert_eq!(refusal("no-such-host.invalid", ""), ErrorKind::NotFound);
}
