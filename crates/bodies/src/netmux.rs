//! Network for a VM without a network card: TCP connections multiplexed
//! over a serial port.
//!
//! Inside the VM, `habitat-guest` listens on `127.0.0.1:3128`. Each
//! connection a program opens there becomes a numbered stream on the third
//! serial port. On the host, each stream is connected to the broker's proxy,
//! which decides where it may go. So every byte leaving the VM passes the
//! broker, and nothing inside the VM can reach the network any other way.
//!
//! Frames: stream id (u32, big-endian), kind (u8: 1 open, 2 data, 3 close),
//! length (u32), payload.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;

/// Where programs in the VM find the proxy.
pub const GUEST_PROXY: &str = "127.0.0.1:3128";

const OPEN: u8 = 1;
const DATA: u8 = 2;
const CLOSE: u8 = 3;
const CHUNK: usize = 16 * 1024;

type Writer = Arc<Mutex<Box<dyn Write + Send>>>;
type Streams = Arc<Mutex<HashMap<u32, TcpStream>>>;

fn send(writer: &Writer, id: u32, kind: u8, payload: &[u8]) -> std::io::Result<()> {
    let mut frame = Vec::with_capacity(9 + payload.len());
    frame.extend_from_slice(&id.to_be_bytes());
    frame.push(kind);
    frame.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    frame.extend_from_slice(payload);
    let mut w = writer.lock().unwrap_or_else(|e| e.into_inner());
    w.write_all(&frame)?;
    w.flush()
}

fn receive(reader: &mut impl Read) -> std::io::Result<Option<(u32, u8, Vec<u8>)>> {
    let mut head = [0u8; 9];
    match reader.read_exact(&mut head) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let id = u32::from_be_bytes([head[0], head[1], head[2], head[3]]);
    let len = u32::from_be_bytes([head[5], head[6], head[7], head[8]]) as usize;
    if len > CHUNK {
        return Err(std::io::Error::other("frame too large"));
    }
    let mut payload = vec![0u8; len];
    reader.read_exact(&mut payload)?;
    Ok(Some((id, head[4], payload)))
}

/// Copies a socket into frames until it closes, then sends `close`.
fn pump(writer: Writer, streams: Streams, id: u32, mut socket: TcpStream) {
    let mut buf = vec![0u8; CHUNK];
    loop {
        match socket.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                if send(&writer, id, DATA, &buf[..n]).is_err() {
                    break;
                }
            }
        }
    }
    let _ = send(&writer, id, CLOSE, &[]);
    let _ = streams.lock().map(|mut s| s.remove(&id));
}

/// Delivers frames from the other side to the local sockets. With `dial`,
/// an `open` frame connects a new socket (the host side).
fn deliver(
    mut serial: impl Read,
    writer: Writer,
    streams: Streams,
    dial: Option<&dyn Fn() -> std::io::Result<TcpStream>>,
) -> std::io::Result<()> {
    while let Some((id, kind, payload)) = receive(&mut serial)? {
        match kind {
            OPEN => {
                let Some(dial) = dial else { continue };
                match dial() {
                    Ok(socket) => {
                        let reader = socket.try_clone()?;
                        streams
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .insert(id, socket);
                        let (w, s) = (Arc::clone(&writer), Arc::clone(&streams));
                        thread::spawn(move || pump(w, s, id, reader));
                    }
                    Err(_) => send(&writer, id, CLOSE, &[])?,
                }
            }
            DATA => {
                let socket = streams
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(&id)
                    .and_then(|s| s.try_clone().ok());
                if let Some(mut socket) = socket {
                    if socket.write_all(&payload).is_err() {
                        let _ = socket.shutdown(Shutdown::Both);
                    }
                }
            }
            CLOSE => {
                if let Some(socket) = streams.lock().unwrap_or_else(|e| e.into_inner()).get(&id) {
                    let _ = socket.shutdown(Shutdown::Write);
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Host side: connects every stream from the VM to `127.0.0.1:target`.
/// Runs until the serial connection closes.
pub fn serve_host(serial: TcpStream, target: u16) -> std::io::Result<()> {
    serial.set_nodelay(true)?;
    let writer: Writer = Arc::new(Mutex::new(Box::new(serial.try_clone()?)));
    let streams: Streams = Arc::default();
    let dial = move || TcpStream::connect(("127.0.0.1", target));
    deliver(serial, writer, streams, Some(&dial))
}

/// Guest side: accepts connections on `listener` and sends each as a stream
/// over the serial port. Runs until the serial port fails.
pub fn serve_guest(
    serial_in: impl Read + Send + 'static,
    serial_out: impl Write + Send + 'static,
    listener: TcpListener,
) -> std::io::Result<()> {
    let writer: Writer = Arc::new(Mutex::new(Box::new(serial_out)));
    let streams: Streams = Arc::default();
    {
        let (w, s) = (Arc::clone(&writer), Arc::clone(&streams));
        thread::spawn(move || deliver(serial_in, w, s, None));
    }
    let mut next: u32 = 1;
    for socket in listener.incoming() {
        let Ok(socket) = socket else { continue };
        let id = next;
        next = next.wrapping_add(1).max(1);
        let reader = socket.try_clone()?;
        streams
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id, socket);
        send(&writer, id, OPEN, &[])?;
        let (w, s) = (Arc::clone(&writer), Arc::clone(&streams));
        thread::spawn(move || pump(w, s, id, reader));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streams_cross_the_serial_link_both_ways() {
        // An upstream that upper-cases whatever it gets, one connection at a time.
        let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
        let target = upstream.local_addr().unwrap().port();
        thread::spawn(move || {
            for s in upstream.incoming() {
                let mut s = s.unwrap();
                thread::spawn(move || {
                    let mut buf = [0u8; 64];
                    let n = s.read(&mut buf).unwrap();
                    s.write_all(&buf[..n].to_ascii_uppercase()).unwrap();
                });
            }
        });
        // The "serial port": a local TCP pair.
        let link = TcpListener::bind("127.0.0.1:0").unwrap();
        let link_port = link.local_addr().unwrap().port();
        let guest_end = TcpStream::connect(("127.0.0.1", link_port)).unwrap();
        let (host_end, _) = link.accept().unwrap();
        thread::spawn(move || serve_host(host_end, target));

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let listen = listener.local_addr().unwrap().to_string();
        let (gin, gout) = (guest_end.try_clone().unwrap(), guest_end);
        thread::spawn(move || serve_guest(gin, gout, listener));

        let clients: Vec<_> = (0..3)
            .map(|i| {
                let addr = listen.clone();
                thread::spawn(move || {
                    let mut c = TcpStream::connect(&addr).unwrap();
                    c.write_all(format!("hello {i}").as_bytes()).unwrap();
                    let mut buf = [0u8; 64];
                    let n = c.read(&mut buf).unwrap();
                    String::from_utf8_lossy(&buf[..n]).to_string()
                })
            })
            .collect();
        let mut answers: Vec<String> = clients.into_iter().map(|c| c.join().unwrap()).collect();
        answers.sort();
        assert_eq!(answers, ["HELLO 0", "HELLO 1", "HELLO 2"]);
    }
}
