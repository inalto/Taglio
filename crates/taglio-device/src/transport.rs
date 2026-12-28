//! Byte transports to a controller. They know nothing about G-code.
use serde::Serialize;
use std::collections::{BTreeMap, VecDeque};
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs, UdpSocket};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use taglio_document::device::Connection;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TransportError {
    #[error("the connection is not open")]
    NotOpen,
    #[error("cannot open {target}: {reason}")]
    Open { target: String, reason: String },
    #[error("the connection was lost: {0}")]
    Disconnected(String),
    #[error("the device did not take the data in time")]
    WriteTimeout,
    #[error("the device sent data that is not text or has no line ends")]
    Malformed,
    #[error("{0} is not supported by this connection")]
    Unsupported(String),
    #[error("the HTTP request failed: {0}")]
    Http(String),
    #[error("the device asks for a user name and a password; enter them in the device settings")]
    SignIn,
    #[error("the address must not contain a password; enter it in its own field")]
    Password,
    #[error("the address '{0}' is not valid")]
    Address(String),
}
type Result<T> = std::result::Result<T, TransportError>;

pub trait Transport: Send {
    /// Human-readable target, for messages and audit records.
    fn name(&self) -> String;
    fn open(&mut self) -> Result<()>;
    fn close(&mut self);
    fn is_open(&self) -> bool;
    /// Forgets data that was received but not read. Does not reset the controller.
    fn reset(&mut self) -> Result<()>;
    /// Writes everything or fails. After an error it is unknown how much arrived.
    fn write(&mut self, data: &[u8]) -> Result<()>;
    /// A single byte that the controller handles ahead of its buffer.
    fn write_realtime(&mut self, byte: u8) -> Result<()> {
        self.write(&[byte])
    }
    /// Next line without its line end, or `None` if none is complete within `timeout`.
    fn read_line(&mut self, timeout: Duration) -> Result<Option<String>>;
    fn is_simulator(&self) -> bool {
        false
    }
    /// Files stored on the controller, if this connection gives access to them.
    fn files(&mut self) -> Option<&mut dyn FileStore> {
        None
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ControllerFile {
    pub name: String,
    /// Some controllers only tell the name.
    pub size: Option<usize>,
    /// Known if the controller calculates it, or if this session wrote the file.
    pub sha256: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FileError {
    #[error("there is no file '{0}' on the controller")]
    NotFound(String),
    #[error("'{0}' is not a valid file name")]
    Name(String),
    #[error("the controller is busy")]
    Busy,
    #[error("the controller storage is full")]
    Full,
    #[error("the controller cannot send stored files back")]
    NoDownload,
    #[error(transparent)]
    Transport(#[from] TransportError),
}
pub trait FileStore {
    fn list(&mut self) -> std::result::Result<Vec<ControllerFile>, FileError>;
    fn upload(&mut self, name: &str, data: &[u8]) -> std::result::Result<(), FileError>;
    /// Starts motion.
    fn run(&mut self, name: &str) -> std::result::Result<(), FileError>;
    fn delete(&mut self, name: &str) -> std::result::Result<(), FileError>;
    fn download(&mut self, _name: &str) -> std::result::Result<Vec<u8>, FileError> {
        Err(FileError::NoDownload)
    }
}

const MAX_LINE: usize = 8192;
/// Collects bytes into lines.
#[derive(Default)]
struct LineBuffer {
    partial: Vec<u8>,
    lines: VecDeque<String>,
}
impl LineBuffer {
    fn push(&mut self, data: &[u8]) -> Result<()> {
        for &b in data {
            match b {
                b'\n' | b'\r' => {
                    if !self.partial.is_empty() {
                        self.lines.push_back(String::from_utf8_lossy(&self.partial).into_owned());
                        self.partial.clear();
                    }
                }
                b => self.partial.push(b),
            }
            if self.partial.len() > MAX_LINE {
                self.partial.clear();
                return Err(TransportError::Malformed);
            }
        }
        Ok(())
    }
    fn clear(&mut self) {
        self.partial.clear();
        self.lines.clear();
    }
}
fn waiting(e: &std::io::Error) -> bool {
    matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted)
}
const WRITE_TIMEOUT: Duration = Duration::from_secs(2);
const MIN_WAIT: Duration = Duration::from_millis(1);

/// Reads with `f` until a line is complete.
fn read_until(
    buf: &mut LineBuffer,
    timeout: Duration,
    mut f: impl FnMut(&mut [u8], Duration) -> std::io::Result<usize>,
    eof_is_loss: bool,
) -> Result<Option<String>> {
    let end = Instant::now() + timeout;
    let mut chunk = [0u8; 2048];
    loop {
        if let Some(l) = buf.lines.pop_front() {
            return Ok(Some(l));
        }
        let left = end.saturating_duration_since(Instant::now()).max(MIN_WAIT);
        match f(&mut chunk, left) {
            Ok(0) if eof_is_loss => return Err(TransportError::Disconnected("the other side closed it".into())),
            Ok(n) => buf.push(&chunk[..n])?,
            Err(e) if waiting(&e) => {}
            Err(e) => return Err(TransportError::Disconnected(e.to_string())),
        }
        if buf.lines.is_empty() && Instant::now() >= end {
            return Ok(None);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PortInfo {
    pub name: String,
    /// Product and manufacturer for USB ports.
    pub description: String,
    pub usb: Option<(u16, u16)>,
}
pub fn list_ports() -> Result<Vec<PortInfo>> {
    let ports = serialport::available_ports()
        .map_err(|e| TransportError::Open { target: "the list of serial ports".into(), reason: e.to_string() })?;
    let mut v: Vec<_> = ports
        .into_iter()
        .map(|p| match p.port_type {
            serialport::SerialPortType::UsbPort(u) => {
                let d: Vec<_> = [u.product, u.manufacturer].into_iter().flatten().collect();
                PortInfo { name: p.port_name, description: d.join(", "), usb: Some((u.vid, u.pid)) }
            }
            _ => PortInfo { name: p.port_name, description: String::new(), usb: None },
        })
        .collect();
    v.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(v)
}
pub struct Serial {
    pub port: String,
    pub baud: u32,
    /// Level of DTR on opening. Many boards restart when it changes.
    pub dtr: bool,
    /// Hardware RTS/CTS flow control.
    pub flow_control: bool,
    handle: Option<Box<dyn serialport::SerialPort>>,
    buf: LineBuffer,
}
impl Serial {
    pub fn new(port: impl Into<String>, baud: u32, dtr: bool, flow_control: bool) -> Self {
        Self { port: port.into(), baud, dtr, flow_control, handle: None, buf: Default::default() }
    }
}
impl Transport for Serial {
    fn name(&self) -> String {
        format!("{} at {} baud", self.port, self.baud)
    }
    fn open(&mut self) -> Result<()> {
        self.close();
        let fail = |e: serialport::Error| TransportError::Open { target: self.port.clone(), reason: e.to_string() };
        let flow = if self.flow_control { serialport::FlowControl::Hardware } else { serialport::FlowControl::None };
        let mut h =
            serialport::new(&self.port, self.baud).flow_control(flow).dtr_on_open(self.dtr).timeout(WRITE_TIMEOUT).open().map_err(fail)?;
        if !self.flow_control {
            // Some USB bridges only forward data while RTS is asserted; not all support setting it.
            if let Err(e) = h.write_request_to_send(true) {
                tracing::warn!("cannot set RTS on {}: {e}", self.port);
            }
        }
        self.handle = Some(h);
        Ok(())
    }
    fn close(&mut self) {
        self.handle = None;
        self.buf.clear();
    }
    fn is_open(&self) -> bool {
        self.handle.is_some()
    }
    fn reset(&mut self) -> Result<()> {
        self.buf.clear();
        let h = self.handle.as_mut().ok_or(TransportError::NotOpen)?;
        h.clear(serialport::ClearBuffer::Input).map_err(|e| TransportError::Disconnected(e.to_string()))
    }
    fn write(&mut self, data: &[u8]) -> Result<()> {
        let h = self.handle.as_mut().ok_or(TransportError::NotOpen)?;
        h.set_timeout(WRITE_TIMEOUT).map_err(|e| TransportError::Disconnected(e.to_string()))?;
        h.write_all(data).map_err(|e| if waiting(&e) { TransportError::WriteTimeout } else { TransportError::Disconnected(e.to_string()) })
    }
    fn read_line(&mut self, timeout: Duration) -> Result<Option<String>> {
        let h = self.handle.as_mut().ok_or(TransportError::NotOpen)?;
        read_until(
            &mut self.buf,
            timeout,
            |b, t| {
                h.set_timeout(t).map_err(std::io::Error::from)?;
                h.read(b)
            },
            false,
        )
    }
}
fn resolve(host: &str, port: u16) -> Result<Vec<std::net::SocketAddr>> {
    let bad = || TransportError::Address(format!("{host}:{port}"));
    let v: Vec<_> = (host, port).to_socket_addrs().map_err(|_| bad())?.collect();
    if v.is_empty() { Err(bad()) } else { Ok(v) }
}
fn connect(host: &str, port: u16, timeout: Duration) -> Result<TcpStream> {
    let mut last = String::new();
    for a in resolve(host, port)? {
        match TcpStream::connect_timeout(&a, timeout) {
            Ok(s) => {
                let set = s.set_nodelay(true).and_then(|_| s.set_write_timeout(Some(WRITE_TIMEOUT)));
                return set.map(|_| s).map_err(|e| TransportError::Disconnected(e.to_string()));
            }
            Err(e) => last = e.to_string(),
        }
    }
    Err(TransportError::Open { target: format!("{host}:{port}"), reason: last })
}
/// Receives in a thread of its own. Reading with a short timeout is not an alternative: on Windows a
/// receive that times out can fail with error 997 and leaves the socket in an undefined state.
struct Receiving(std::sync::mpsc::Receiver<std::io::Result<Vec<u8>>>);
impl Receiving {
    fn start(mut s: TcpStream) -> std::io::Result<Self> {
        let (tx, rx) = std::sync::mpsc::sync_channel(64);
        std::thread::Builder::new().name("tcp-receive".into()).spawn(move || {
            let mut b = [0; 2048];
            loop {
                let r = match s.read(&mut b) {
                    Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                    r => r.map(|n| b[..n].to_vec()),
                };
                let last = r.as_ref().map_or(true, Vec::is_empty);
                if tx.send(r).is_err() || last {
                    return;
                }
            }
        })?;
        Ok(Self(rx))
    }
    fn read(&self, b: &mut [u8], timeout: Duration) -> std::io::Result<usize> {
        use std::sync::mpsc::RecvTimeoutError::*;
        match self.0.recv_timeout(timeout) {
            Ok(r) => r.map(|d| {
                b[..d.len()].copy_from_slice(&d);
                d.len()
            }),
            Err(Timeout) => Err(ErrorKind::TimedOut.into()),
            Err(Disconnected) => Ok(0),
        }
    }
}
pub struct Tcp {
    pub host: String,
    pub port: u16,
    pub connect_timeout: Duration,
    stream: Option<(TcpStream, Receiving)>,
    buf: LineBuffer,
}
impl Tcp {
    pub fn new(host: impl Into<String>, port: u16) -> Self {
        Self { host: host.into(), port, connect_timeout: Duration::from_secs(5), stream: None, buf: Default::default() }
    }
}
impl Transport for Tcp {
    fn name(&self) -> String {
        format!("tcp {}:{}", self.host, self.port)
    }
    fn open(&mut self) -> Result<()> {
        self.close();
        let s = connect(&self.host, self.port, self.connect_timeout)?;
        let r = s.try_clone().and_then(Receiving::start).map_err(|e| TransportError::Disconnected(e.to_string()))?;
        self.stream = Some((s, r));
        Ok(())
    }
    fn close(&mut self) {
        if let Some((s, _)) = self.stream.take() {
            // Ends the receiving thread.
            let _ = s.shutdown(std::net::Shutdown::Both);
        }
        self.buf.clear();
    }
    fn is_open(&self) -> bool {
        self.stream.is_some()
    }
    fn reset(&mut self) -> Result<()> {
        while self.read_line(MIN_WAIT)?.is_some() {}
        self.buf.clear();
        Ok(())
    }
    fn write(&mut self, data: &[u8]) -> Result<()> {
        let (s, _) = self.stream.as_mut().ok_or(TransportError::NotOpen)?;
        s.write_all(data).map_err(|e| if waiting(&e) { TransportError::WriteTimeout } else { TransportError::Disconnected(e.to_string()) })
    }
    fn read_line(&mut self, timeout: Duration) -> Result<Option<String>> {
        let (_, r) = self.stream.as_ref().ok_or(TransportError::NotOpen)?;
        read_until(&mut self.buf, timeout, |b, t| r.read(b, t), true)
    }
}
impl Drop for Tcp {
    fn drop(&mut self) {
        self.close();
    }
}
/// Every write is one datagram. UDP neither guarantees delivery nor order, so a lost packet shows up
/// as a missing acknowledgement; use ping-pong transfer.
pub struct Udp {
    pub host: String,
    pub port: u16,
    /// 0 picks a free port.
    pub local_port: u16,
    socket: Option<UdpSocket>,
    buf: LineBuffer,
}
impl Udp {
    pub fn new(host: impl Into<String>, port: u16, local_port: u16) -> Self {
        Self { host: host.into(), port, local_port, socket: None, buf: Default::default() }
    }
}
impl Transport for Udp {
    fn name(&self) -> String {
        format!("udp {}:{}", self.host, self.port)
    }
    fn open(&mut self) -> Result<()> {
        self.close();
        let a = resolve(&self.host, self.port)?[0];
        let any = if a.is_ipv4() { "0.0.0.0" } else { "::" };
        let s = UdpSocket::bind((any, self.local_port)).and_then(|s| s.connect(a).and_then(|_| s.set_nonblocking(true)).map(|_| s));
        self.socket = Some(s.map_err(|e| TransportError::Open { target: self.name(), reason: e.to_string() })?);
        Ok(())
    }
    fn close(&mut self) {
        self.socket = None;
        self.buf.clear();
    }
    fn is_open(&self) -> bool {
        self.socket.is_some()
    }
    fn reset(&mut self) -> Result<()> {
        while self.read_line(MIN_WAIT)?.is_some() {}
        self.buf.clear();
        Ok(())
    }
    fn write(&mut self, data: &[u8]) -> Result<()> {
        let s = self.socket.as_ref().ok_or(TransportError::NotOpen)?;
        match s.send(data) {
            Ok(n) if n == data.len() => Ok(()),
            Ok(_) => Err(TransportError::Disconnected("the packet was cut short".into())),
            Err(e) => Err(TransportError::Disconnected(e.to_string())),
        }
    }
    fn read_line(&mut self, timeout: Duration) -> Result<Option<String>> {
        let s = self.socket.as_ref().ok_or(TransportError::NotOpen)?;
        read_until(
            &mut self.buf,
            timeout,
            |b, _| {
                // Short receive timeouts are unreliable on Windows, see `Receiving`.
                s.recv(b).inspect_err(|e| {
                    if waiting(e) {
                        std::thread::sleep(MIN_WAIT);
                    }
                })
            },
            false,
        )
    }
}
/// Minimal HTTP/1.1 client for boards that relay commands.
///
/// Supported: `http://host[:port][/path]`; every write becomes one `POST` with a `text/plain` body and
/// `Connection: close`; the lines of a 2xx response body become received lines; [`Http::get`] fetches a
/// status page; bodies with `Content-Length`, chunked, or ended by closing; up to 4 MiB.
///
/// `http://user@host` signs in with the Basic scheme and the password given to [`remember_password`].
/// HTTP does not encrypt, so anyone in the same network can read that password.
///
/// Not supported: TLS, other ways to sign in, cookies, redirects, proxies, compression, web sockets. An empty
/// response is not an acknowledgement: a board that does not answer with `ok` cannot be streamed to.
pub struct Http {
    url: String,
    user: Option<String>,
    host: String,
    port: u16,
    path: String,
    pub timeout: Duration,
    open: bool,
    buf: LineBuffer,
}
static PASSWORDS: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());
/// Keeps the password for an address until the program ends. It is never written anywhere.
pub fn remember_password(url: &str, password: &str) {
    let mut p = PASSWORDS.lock().unwrap_or_else(|e| e.into_inner());
    if password.is_empty() {
        p.remove(url)
    } else {
        p.insert(url.into(), password.into())
    };
}
impl Http {
    pub fn new(url: &str) -> Result<Self> {
        let bad = || TransportError::Address(url.into());
        if url.starts_with("https:") {
            return Err(TransportError::Unsupported("https".into()));
        }
        let rest = url.strip_prefix("http://").ok_or_else(bad)?;
        if rest.contains(|c: char| c.is_whitespace() || c.is_control() || c == '#') {
            return Err(bad());
        }
        let (auth, path) = rest.find('/').map_or((rest, "/"), |i| rest.split_at(i));
        let (user, auth) = auth.rsplit_once('@').map_or((None, auth), |(u, a)| (Some(u), a));
        if user.is_some_and(|u| u.contains(':')) {
            // The address is saved with the device; a password must not be.
            return Err(TransportError::Password);
        }
        if user.is_some_and(str::is_empty) || path.contains('@') {
            return Err(bad());
        }
        let (host, port) = match auth.rsplit_once(':') {
            Some((h, p)) if !p.ends_with(']') => (h, p.parse().map_err(|_| bad())?),
            _ => (auth, 80),
        };
        if host.is_empty() {
            return Err(bad());
        }
        Ok(Self {
            url: url.into(),
            user: user.map(str::to_owned),
            host: host.trim_matches(['[', ']']).into(),
            port,
            path: path.into(),
            timeout: Duration::from_secs(5),
            open: false,
            buf: Default::default(),
        })
    }
    pub fn get(&self, path: &str) -> Result<String> {
        self.request("GET", path, &[])
    }
    pub fn post(&self, path: &str, body: &[u8]) -> Result<String> {
        self.request("POST", path, body)
    }
    fn request(&self, method: &str, path: &str, body: &[u8]) -> Result<String> {
        if !path.starts_with('/') || path.contains(|c: char| c.is_whitespace() || c.is_control()) {
            return Err(TransportError::Address(path.into()));
        }
        let end = Instant::now() + self.timeout;
        let mut s = connect(&self.host, self.port, self.timeout)?;
        let host = if self.host.contains(':') { format!("[{}]", self.host) } else { self.host.clone() };
        let sign_in = self.user.as_ref().map_or(String::new(), |u| {
            use base64::Engine;
            let p = PASSWORDS.lock().unwrap_or_else(|e| e.into_inner()).get(&self.url).cloned().unwrap_or_default();
            format!("Authorization: Basic {}\r\n", base64::engine::general_purpose::STANDARD.encode(format!("{u}:{p}")))
        });
        let head = format!(
            "{method} {path} HTTP/1.1\r\nHost: {host}:{}\r\n{sign_in}Connection: close\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\r\n",
            self.port,
            body.len()
        );
        let lost = |e: std::io::Error| TransportError::Disconnected(e.to_string());
        s.write_all(head.as_bytes()).and_then(|_| s.write_all(body)).map_err(lost)?;
        let (mut data, mut chunk) = (vec![], [0u8; 4096]);
        loop {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(TransportError::Http("no complete answer in time".into()));
            }
            s.set_read_timeout(Some(left)).map_err(lost)?;
            let n = match s.read(&mut chunk) {
                Ok(n) => n,
                Err(e) if waiting(&e) => continue,
                Err(e) => return Err(lost(e)),
            };
            data.extend_from_slice(&chunk[..n]);
            if data.len() > 4 << 20 {
                return Err(TransportError::Http("the answer is too large".into()));
            }
            if let Some(b) = parse_response(&data, n == 0)? {
                return Ok(String::from_utf8_lossy(&b).into_owned());
            }
        }
    }
}
/// Body of a response, or `None` while it is incomplete.
fn parse_response(d: &[u8], eof: bool) -> Result<Option<Vec<u8>>> {
    let err = |m: &str| Err(TransportError::Http(m.into()));
    let Some(h) = d.windows(4).position(|w| w == b"\r\n\r\n") else {
        return if eof { err("the connection closed before the answer was complete") } else { Ok(None) };
    };
    let head = String::from_utf8_lossy(&d[..h]);
    let mut lines = head.lines();
    let status = lines.next().unwrap_or_default();
    let code = status.strip_prefix("HTTP/1.").and_then(|s| s.split(' ').nth(1)).and_then(|c| c.parse::<u16>().ok());
    let Some(code) = code else { return err("this is not an HTTP server") };
    if code == 401 {
        return Err(TransportError::SignIn);
    }
    if !(200..300).contains(&code) {
        return err(&format!("status {code}"));
    }
    let header = |n: &str| {
        head.lines()
            .skip(1)
            .filter_map(|l| l.split_once(':'))
            .find(|(k, _)| k.trim().eq_ignore_ascii_case(n))
            .map(|(_, v)| v.trim().to_ascii_lowercase())
    };
    let mut b = &d[h + 4..];
    if header("transfer-encoding").is_some_and(|v| v.contains("chunked")) {
        let mut out = vec![];
        while let Some(e) = b.windows(2).position(|w| w == b"\r\n") {
            let size =
                std::str::from_utf8(&b[..e]).ok().and_then(|s| usize::from_str_radix(s.split(';').next().unwrap_or("").trim(), 16).ok());
            let Some(size) = size.filter(|s| *s <= 4 << 20) else { return err("bad chunk size") };
            if size == 0 {
                return Ok(Some(out));
            }
            if b.len() < e + 4 + size {
                break;
            }
            out.extend_from_slice(&b[e + 2..e + 2 + size]);
            b = &b[e + 4 + size..];
        }
        return if eof { err("the answer was cut short") } else { Ok(None) };
    }
    match header("content-length") {
        Some(n) => match n.parse::<usize>() {
            Ok(n) if b.len() >= n => Ok(Some(b[..n].to_vec())),
            Ok(_) if eof => err("the answer was cut short"),
            Ok(_) => Ok(None),
            Err(_) => err("bad content length"),
        },
        None if code == 204 => Ok(Some(vec![])),
        None if eof => Ok(Some(b.to_vec())),
        None => Ok(None),
    }
}
impl Transport for Http {
    fn name(&self) -> String {
        format!("http {}:{}", self.host, self.port)
    }
    fn open(&mut self) -> Result<()> {
        connect(&self.host, self.port, self.timeout)?;
        self.buf.clear();
        self.open = true;
        Ok(())
    }
    fn close(&mut self) {
        self.open = false;
        self.buf.clear();
    }
    fn is_open(&self) -> bool {
        self.open
    }
    fn reset(&mut self) -> Result<()> {
        self.buf.clear();
        Ok(())
    }
    fn write(&mut self, data: &[u8]) -> Result<()> {
        if !self.open {
            return Err(TransportError::NotOpen);
        }
        let body = self.request("POST", &self.path, data)?;
        self.buf.push(body.as_bytes())?;
        self.buf.push(b"\n")
    }
    fn read_line(&mut self, timeout: Duration) -> Result<Option<String>> {
        if !self.open {
            return Err(TransportError::NotOpen);
        }
        let l = self.buf.lines.pop_front();
        if l.is_none() {
            std::thread::sleep(timeout);
        }
        Ok(l)
    }
}
/// Transport for a configured connection. `Offline` has none; the simulator is created by its adapter.
pub fn from_connection(c: &Connection) -> Result<Box<dyn Transport>> {
    Ok(match c {
        Connection::Offline => return Err(TransportError::Unsupported("sending to a design-only device".into())),
        Connection::Simulator => return Err(TransportError::Unsupported("opening the simulator without its adapter".into())),
        Connection::Serial { port, baud, dtr, flow_control } => {
            if port.trim().is_empty() || *baud == 0 {
                return Err(TransportError::Address(format!("{port} at {baud} baud")));
            }
            Box::new(Serial::new(port, *baud, *dtr, *flow_control))
        }
        Connection::Tcp { host, port } => Box::new(Tcp::new(host, *port)),
        Connection::Udp { host, port, local_port } => Box::new(Udp::new(host, *port, *local_port)),
        Connection::Http { url } => Box::new(Http::new(url)?),
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    #[test]
    fn http_urls() {
        assert!(Http::new("http://a:81/x").is_ok_and(|h| h.host == "a" && h.port == 81 && h.path == "/x"));
        assert!(matches!(Http::new("https://a"), Err(TransportError::Unsupported(_))));
        assert!(Http::new("http://a b/").is_err() && Http::new("ftp://a").is_err() && Http::new("http://@a/").is_err());
        assert!(matches!(Http::new("http://u:p@a/"), Err(TransportError::Password)));
    }
    #[test]
    fn http_bodies() {
        let r = |s: &str, e| parse_response(s.as_bytes(), e);
        assert_eq!(r("HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nok", false), Ok(None));
        assert_eq!(r("HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nok\n", false), Ok(Some(b"ok\n".to_vec())));
        assert_eq!(
            r("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nok\r\n1\r\n\n\r\n0\r\n\r\n", false),
            Ok(Some(b"ok\n".to_vec()))
        );
        assert!(r("HTTP/1.1 500 No\r\n\r\n", true).is_err());
        assert!(r("HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nok", true).is_err());
    }
    #[test]
    fn http_post_and_get() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let t = std::thread::spawn(move || {
            let mut seen = vec![];
            // The first connection only checks that the board is there.
            for s in l.incoming().take(3).skip(1) {
                let mut s = s.unwrap();
                let (mut d, mut b) = (vec![], [0; 512]);
                while !d.windows(4).any(|w| w == b"\r\n\r\n") || d.starts_with(b"POST") && !d.ends_with(b"G0 X1\n") {
                    let n = s.read(&mut b).unwrap();
                    d.extend_from_slice(&b[..n]);
                }
                s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nok\n").unwrap();
                seen.push(String::from_utf8(d).unwrap());
            }
            seen
        });
        let mut h = Http::new(&format!("http://127.0.0.1:{port}/cmd")).unwrap();
        h.open().unwrap();
        h.write(b"G0 X1\n").unwrap();
        assert_eq!(h.read_line(MIN_WAIT), Ok(Some("ok".into())));
        assert_eq!(h.get("/status").unwrap(), "ok\n");
        let seen = t.join().unwrap();
        assert!(seen[0].starts_with("POST /cmd HTTP/1.1") && seen[1].starts_with("GET /status"));
    }
    #[test]
    fn http_sign_in() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://me@127.0.0.1:{}/", l.local_addr().unwrap().port());
        let t = std::thread::spawn(move || {
            for s in l.incoming().take(2) {
                let mut s = s.unwrap();
                let (mut d, mut b) = (vec![], [0; 512]);
                while !d.windows(4).any(|w| w == b"\r\n\r\n") {
                    let n = s.read(&mut b).unwrap();
                    d.extend_from_slice(&b[..n]);
                }
                // "me:open sesame"
                let ok = String::from_utf8(d).unwrap().contains("Authorization: Basic bWU6b3BlbiBzZXNhbWU=\r\n");
                let a = if ok { "200 OK\r\nContent-Length: 2\r\n\r\nok" } else { "401 No\r\nContent-Length: 0\r\n\r\n" };
                s.write_all(format!("HTTP/1.1 {a}").as_bytes()).unwrap();
            }
        });
        let h = Http::new(&url).unwrap();
        assert_eq!(h.get("/"), Err(TransportError::SignIn));
        remember_password(&url, "open sesame");
        assert_eq!(h.get("/"), Ok("ok".into()));
        assert!(!h.name().contains("me"));
        t.join().unwrap();
    }
    #[test]
    fn udp_round_trip() {
        let s = UdpSocket::bind("127.0.0.1:0").unwrap();
        let mut u = Udp::new("127.0.0.1", s.local_addr().unwrap().port(), 0);
        assert_eq!(u.write(b"x"), Err(TransportError::NotOpen));
        u.open().unwrap();
        u.write(b"?").unwrap();
        let mut b = [0; 8];
        let (n, from) = s.recv_from(&mut b).unwrap();
        assert_eq!(&b[..n], b"?");
        s.send_to(b"ok\r\n", from).unwrap();
        assert_eq!(u.read_line(Duration::from_secs(1)), Ok(Some("ok".into())));
        assert_eq!(u.read_line(MIN_WAIT), Ok(None));
    }
    #[test]
    fn endless_line_is_malformed() {
        let mut b = LineBuffer::default();
        assert_eq!(b.push(&[b'x'; MAX_LINE + 1]), Err(TransportError::Malformed));
    }
}
