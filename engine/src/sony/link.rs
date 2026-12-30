//! Connection to the headphones' control channel: the Bluetooth RFCOMM service the phone
//! app talks to. This file handles the socket and the message framing; what the messages
//! mean lives in headphones.rs.
//!
//! Framing, as documented by the open-source SonyHeadphonesClient and Gadgetbridge
//! projects: 3E type seq len(4, big-endian) payload... checksum 3C, where checksum is the
//! 8-bit sum of type..payload, and any 3C/3D/3E between the markers is sent as 3D
//! followed by the byte with bit 4 cleared.

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

pub const TYPE_ACK: u8 = 0x01;
pub const TYPE_COMMAND1: u8 = 0x0C;

#[derive(Clone, Debug)]
pub struct SonyMessage {
    pub kind: u8,
    pub sequence: u8,
    pub payload: Vec<u8>,
}

pub fn encode(kind: u8, sequence: u8, payload: &[u8]) -> Vec<u8> {
    let len = payload.len() as u32;
    let mut body = Vec::with_capacity(7 + payload.len());
    body.push(kind);
    body.push(sequence);
    body.extend_from_slice(&len.to_be_bytes());
    body.extend_from_slice(payload);
    let sum = body.iter().fold(0u8, |s, &b| s.wrapping_add(b));
    body.push(sum);
    let mut frame = Vec::with_capacity(body.len() + 8);
    frame.push(0x3E);
    for b in body {
        if b == 0x3C || b == 0x3D || b == 0x3E {
            frame.push(0x3D);
            frame.push(b & 0xEF);
        } else {
            frame.push(b);
        }
    }
    frame.push(0x3C);
    frame
}

/// Decodes the bytes between the markers; None if the frame is damaged.
pub fn decode(escaped: &[u8]) -> Option<SonyMessage> {
    let mut body = Vec::with_capacity(escaped.len());
    let mut i = 0;
    while i < escaped.len() {
        let mut b = escaped[i];
        if b == 0x3D {
            i += 1;
            if i >= escaped.len() {
                return None;
            }
            b = escaped[i] | 0x10;
        }
        body.push(b);
        i += 1;
    }
    if body.len() < 7 {
        return None;
    }
    let sum = body[..body.len() - 1]
        .iter()
        .fold(0u8, |s, &b| s.wrapping_add(b));
    if sum != body[body.len() - 1] {
        return None;
    }
    let length = u32::from_be_bytes([body[2], body[3], body[4], body[5]]) as usize;
    if length != body.len() - 7 {
        return None;
    }
    Some(SonyMessage {
        kind: body[0],
        sequence: body[1],
        payload: body[6..6 + length].to_vec(),
    })
}

pub fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{:02X}", b))
        .collect::<Vec<_>>()
        .join(" ")
}

const INVALID: usize = usize::MAX;

struct Inner {
    socket: AtomicUsize,
    closed: AtomicBool,
    send_lock: Mutex<()>,  // one command (send + wait for the ACK) at a time
    write_lock: Mutex<()>, // one frame on the socket at a time
    acked: Mutex<bool>,
    ack_cv: Condvar,
    sequence: AtomicU8,
}

pub type MessageHandler = Box<dyn Fn(SonyMessage) + Send + Sync>;
pub type ClosedHandler = Box<dyn Fn() + Send + Sync>;

pub struct SonyLink {
    inner: Arc<Inner>,
}

impl SonyLink {
    pub fn is_open(&self) -> bool {
        !self.inner.closed.load(Ordering::SeqCst)
            && self.inner.socket.load(Ordering::SeqCst) != INVALID
    }

    /// Sends a command and waits briefly for the headphones to acknowledge it.
    pub fn send(&self, kind: u8, payload: &[u8]) -> bool {
        let _g = self
            .inner
            .send_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if !self.is_open() {
            return false;
        }
        let frame = encode(kind, self.inner.sequence.load(Ordering::SeqCst), payload);
        *self.inner.acked.lock().unwrap_or_else(|e| e.into_inner()) = false;
        if !write(&self.inner, &frame) {
            return false;
        }
        // The acknowledgement carries the next sequence number to use; the reader adopts
        // it. Replies can arrive before the ACK, so they are delivered independently.
        let guard = self.inner.acked.lock().unwrap_or_else(|e| e.into_inner());
        let (guard, _) = self
            .inner
            .ack_cv
            .wait_timeout_while(guard, Duration::from_millis(1500), |acked| !*acked)
            .unwrap_or_else(|e| e.into_inner());
        *guard
    }

    pub fn close(&self) {
        self.inner.closed.store(true, Ordering::SeqCst);
        let s = self.inner.socket.swap(INVALID, Ordering::SeqCst);
        if s != INVALID {
            sys::close(s);
        }
    }
}

impl Drop for SonyLink {
    fn drop(&mut self) {
        self.close();
    }
}

/// Writes one whole frame. The reader thread sends ACKs while a command may be going out
/// on another thread; the lock keeps the two frames from interleaving.
fn write(inner: &Inner, frame: &[u8]) -> bool {
    let _g = inner.write_lock.lock().unwrap_or_else(|e| e.into_inner());
    let s = inner.socket.load(Ordering::SeqCst);
    if s == INVALID {
        return false;
    }
    let mut sent = 0;
    while sent < frame.len() {
        let n = sys::send(s, &frame[sent..]);
        if n <= 0 {
            return false;
        }
        sent += n as usize;
    }
    true
}

fn read_loop(inner: Arc<Inner>, on_message: MessageHandler, on_closed: ClosedHandler) {
    let mut buf = [0u8; 2048];
    let mut current: Option<Vec<u8>> = None;
    while !inner.closed.load(Ordering::SeqCst) {
        let s = inner.socket.load(Ordering::SeqCst);
        if s == INVALID {
            break;
        }
        let n = sys::recv(s, &mut buf);
        if n <= 0 {
            break;
        }
        for &b in &buf[..n as usize] {
            if b == 0x3E {
                current = Some(Vec::new());
                continue;
            }
            let Some(cur) = current.as_mut() else {
                continue;
            };
            if b != 0x3C {
                cur.push(b);
                continue;
            }
            let frame = current.take().unwrap_or_default();
            if let Some(m) = decode(&frame) {
                if m.kind == TYPE_ACK {
                    inner.sequence.store(m.sequence, Ordering::SeqCst);
                    *inner.acked.lock().unwrap_or_else(|e| e.into_inner()) = true;
                    inner.ack_cv.notify_all();
                    continue;
                }
                // Every command must be acknowledged with the complement of its sequence.
                let ack = encode(TYPE_ACK, 1u8.wrapping_sub(m.sequence), &[]);
                write(&inner, &ack);
                on_message(m);
            }
        }
    }
    let was_open = !inner.closed.swap(true, Ordering::SeqCst);
    if was_open {
        on_closed();
    }
}

/// The control service on XM4 and later.
pub const SERVICE_V2: u128 = 0x956C7B26_D49A_4BA8_B03F_B17D393CB6E2;

/// Opens the control channel and starts reading it.
pub fn open(
    address: u64,
    service: u128,
    on_message: MessageHandler,
    on_closed: ClosedHandler,
) -> Result<SonyLink, String> {
    let s = sys::connect(address, service)?;
    let inner = Arc::new(Inner {
        socket: AtomicUsize::new(s),
        closed: AtomicBool::new(false),
        send_lock: Mutex::new(()),
        write_lock: Mutex::new(()),
        acked: Mutex::new(false),
        ack_cv: Condvar::new(),
        sequence: AtomicU8::new(0),
    });
    let reader = inner.clone();
    std::thread::Builder::new()
        .name("sony-link".into())
        .spawn(move || read_loop(reader, on_message, on_closed))
        .map_err(|e| e.to_string())?;
    Ok(SonyLink { inner })
}

#[cfg(windows)]
mod sys {
    use windows::core::GUID;
    use windows::Win32::Devices::Bluetooth::{AF_BTH, BTHPROTO_RFCOMM, SOCKADDR_BTH};
    use windows::Win32::Networking::WinSock as ws;
    use windows::Win32::Networking::WinSock::{
        SD_BOTH, SEND_RECV_FLAGS, SOCKADDR, SOCKET, SOCK_STREAM, SOL_SOCKET, SO_SNDTIMEO, WSADATA,
    };

    pub fn connect(address: u64, service: u128) -> Result<usize, String> {
        unsafe {
            let mut data = WSADATA::default();
            ws::WSAStartup(0x0202, &mut data);
            let s = ws::socket(AF_BTH as i32, SOCK_STREAM, BTHPROTO_RFCOMM as i32)
                .map_err(|e| format!("Bluetooth is not available ({}).", e.message()))?;
            let addr = SOCKADDR_BTH {
                addressFamily: AF_BTH,
                btAddr: address,
                serviceClassId: GUID::from_u128(service),
                port: 0,
            };
            if ws::connect(
                s,
                &addr as *const _ as *const SOCKADDR,
                std::mem::size_of::<SOCKADDR_BTH>() as i32,
            ) != 0
            {
                let err = ws::WSAGetLastError().0;
                ws::closesocket(s);
                return Err(format!(
                    "Could not open the control channel (Windows error {}). Close Sony's app on your phone, or turn the headphones off and on.",
                    err
                ));
            }
            let timeout: u32 = 3000;
            ws::setsockopt(s, SOL_SOCKET, SO_SNDTIMEO, Some(&timeout.to_le_bytes()));
            Ok(s.0)
        }
    }

    pub fn send(s: usize, buf: &[u8]) -> i32 {
        unsafe { ws::send(SOCKET(s), buf, SEND_RECV_FLAGS(0)) }
    }

    pub fn recv(s: usize, buf: &mut [u8]) -> i32 {
        unsafe { ws::recv(SOCKET(s), buf, SEND_RECV_FLAGS(0)) }
    }

    pub fn close(s: usize) {
        unsafe {
            ws::shutdown(SOCKET(s), SD_BOTH);
            ws::closesocket(SOCKET(s));
        }
    }
}

#[cfg(not(windows))]
mod sys {
    pub fn connect(_address: u64, _service: u128) -> Result<usize, String> {
        Err("Bluetooth is not available on this system.".into())
    }
    pub fn send(_s: usize, _buf: &[u8]) -> i32 {
        -1
    }
    pub fn recv(_s: usize, _buf: &mut [u8]) -> i32 {
        -1
    }
    pub fn close(_s: usize) {}
}
