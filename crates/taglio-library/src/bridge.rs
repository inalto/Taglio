//! Local bridge for external design programs.
//!
//! # Protocol for plug-in authors (version 1)
//!
//! 1. While the bridge is switched on, Taglio writes a small JSON file (`bridge.json` in its data
//!    folder) that only the current user can read:
//!    `{"protocol":1,"port":49321,"token":"<text>","pid":1234}`. Port and token change with every
//!    start. The file is removed when the bridge stops; after a crash it may be stale, and then the
//!    connection is refused.
//! 2. Connect with TCP to `127.0.0.1:<port>`. Taglio never listens on other interfaces.
//! 3. Send one JSON object per line (UTF-8, `\n` at the end, at most 64 KiB) and read one line of
//!    JSON per request, in the same order:
//!
//! ```text
//! -> {"token":"<text>","id":1,"type":"ping"}
//! <- {"id":1,"ok":true,"protocol":1,"app":"Taglio"}
//! -> {"token":"<text>","id":2,"type":"import_file","path":"/home/me/box.svg"}
//! <- {"id":2,"ok":true}
//! <- {"id":2,"ok":false,"error":"not_found","message":"the file does not exist"}
//! ```
//!
//! `id` is an optional number that is sent back. `path` must be absolute and point to an existing
//! regular file with an accepted extension; write the file completely before the request. `ok` for
//! `import_file` means that Taglio took the request, not that the import has finished: the user may
//! still see a dialog.
//!
//! Errors: `unauthorized` and `bad_request` (the connection is closed), `rate_limited`, `bad_path`,
//! `not_found`, `bad_extension`, `too_large`, `busy`, `unknown_type`.
//!
//! The bridge can only ask Taglio to import a file. It cannot start a job or move a machine.
use crate::store::{self, Access, Previous};
use crate::{LibraryError, Result};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub const PROTOCOL: u32 = 1;
const MAX_LINE: usize = 64 << 10;
const MAX_CONNECTIONS: usize = 8;
const POLL: Duration = Duration::from_millis(100);

#[derive(Debug, Clone)]
pub struct BridgeOptions {
    /// Lower case, without the dot.
    pub extensions: Vec<String>,
    pub max_file_size: u64,
    /// Requests of all connections together.
    pub max_requests_per_minute: u32,
    /// Connections without a request are closed after this time.
    pub idle_timeout: Duration,
    /// Allow `\\server\share` paths. Opening one sends Windows credentials to that server.
    pub allow_network_paths: bool,
}
impl Default for BridgeOptions {
    fn default() -> Self {
        let e =
            ["svg", "dxf", "ai", "pdf", "eps", "plt", "hpgl", "png", "jpg", "jpeg", "bmp", "gif", "tif", "tiff", "webp", "stl", "taglio"];
        Self {
            extensions: e.map(Into::into).into(),
            max_file_size: 256 << 20,
            max_requests_per_minute: 120,
            idle_timeout: Duration::from_secs(120),
            allow_network_paths: false,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BridgeEvent {
    /// The file passed all checks. It may still change or disappear before it is read.
    ImportFile(PathBuf),
}
#[derive(Clone, Serialize, Deserialize)]
struct Info {
    protocol: u32,
    port: u16,
    token: String,
    pid: u32,
}
#[derive(Deserialize)]
struct Request {
    #[serde(default)]
    token: String,
    #[serde(default)]
    id: Option<u64>,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    path: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Response {
    #[serde(default)]
    pub id: Option<u64>,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
}

struct Shared {
    token: String,
    options: BridgeOptions,
    events: SyncSender<BridgeEvent>,
    stop: AtomicBool,
    connections: AtomicUsize,
    /// Allowance of the token bucket and when it was last filled.
    bucket: Mutex<(f64, Instant)>,
}
/// Runs until it is dropped.
pub struct BridgeServer {
    shared: Arc<Shared>,
    port: u16,
    info_file: PathBuf,
    thread: Option<JoinHandle<()>>,
}
impl BridgeServer {
    /// `info_file` is normally [`store::Dirs::bridge_file`]. Read the events in the user interface.
    pub fn start(info_file: &Path, options: BridgeOptions) -> Result<(Self, Receiver<BridgeEvent>)> {
        let net = |action| LibraryError::io(action, Path::new("127.0.0.1"));
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(net("listen on"))?;
        let port = listener.local_addr().map_err(net("listen on"))?.port();
        // Two random UUIDs: 244 bits from the operating system's generator.
        let token = format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
        let info = Info { protocol: PROTOCOL, port, token: token.clone(), pid: std::process::id() };
        let json = serde_json::to_vec(&info).map_err(|e| LibraryError::Invalid(e.to_string()))?;
        store::write_atomic_with(info_file, &json, Previous::Discard, Access::Private)?;
        let (events, receiver) = sync_channel(64);
        let bucket = Mutex::new((f64::from(options.max_requests_per_minute), Instant::now()));
        let shared = Arc::new(Shared { token, options, events, stop: AtomicBool::new(false), connections: AtomicUsize::new(0), bucket });
        let s = shared.clone();
        let thread =
            std::thread::Builder::new().name("bridge".into()).spawn(move || accept(&listener, &s)).map_err(net("start the bridge on"))?;
        Ok((Self { shared, port, info_file: info_file.to_owned(), thread: Some(thread) }, receiver))
    }
    pub fn port(&self) -> u16 {
        self.port
    }
}
impl Drop for BridgeServer {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        // Wakes the blocking accept.
        let _ = TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, self.port)), Duration::from_secs(1));
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        // Another instance may have replaced the file.
        if read_info(&self.info_file).is_ok_and(|i| i.token == self.shared.token) {
            let _ = std::fs::remove_file(&self.info_file);
        }
    }
}
fn accept(l: &TcpListener, s: &Arc<Shared>) {
    let mut workers: Vec<JoinHandle<()>> = vec![];
    for c in l.incoming() {
        if s.stop.load(Ordering::SeqCst) {
            break;
        }
        workers.retain(|w| !w.is_finished());
        let Ok(c) = c else {
            // For example too many open files: do not spin.
            std::thread::sleep(POLL);
            continue;
        };
        if s.connections.load(Ordering::SeqCst) >= MAX_CONNECTIONS {
            continue;
        }
        s.connections.fetch_add(1, Ordering::SeqCst);
        let shared = s.clone();
        let run = move || {
            let _ = serve(&c, &shared);
            let _ = c.shutdown(Shutdown::Both);
            shared.connections.fetch_sub(1, Ordering::SeqCst);
        };
        match std::thread::Builder::new().name("bridge connection".into()).spawn(run) {
            Ok(w) => workers.push(w),
            Err(_) => drop(s.connections.fetch_sub(1, Ordering::SeqCst)),
        }
    }
    workers.into_iter().for_each(|w| drop(w.join()));
}
/// The next line, or `None` at the end, when the server stops or the peer is too slow or too long.
fn next_line(r: &mut BufReader<&TcpStream>, s: &Shared) -> Option<Vec<u8>> {
    let (mut line, start) = (vec![], Instant::now());
    loop {
        if s.stop.load(Ordering::SeqCst) || start.elapsed() > s.options.idle_timeout {
            return None;
        }
        let left = (MAX_LINE + 1).checked_sub(line.len()).filter(|n| *n > 0)?;
        match r.take(left as u64).read_until(b'\n', &mut line) {
            Ok(0) => return None,
            Ok(_) if line.last() == Some(&b'\n') => return Some(line),
            Ok(_) => {}
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => {}
            Err(_) => return None,
        }
    }
}
fn serve(c: &TcpStream, s: &Shared) -> std::io::Result<()> {
    // Some systems let accepted sockets inherit non-blocking mode.
    c.set_nonblocking(false)?;
    c.set_read_timeout(Some(POLL))?;
    c.set_write_timeout(Some(Duration::from_secs(5)))?;
    c.set_nodelay(true)?;
    let mut r = BufReader::new(c);
    while let Some(line) = next_line(&mut r, s) {
        let (id, answer) = handle(&line, s);
        let close = matches!(answer, Err(("unauthorized" | "bad_request", _)));
        let resp = match answer {
            Ok(kind) => {
                let ping = kind == "ping";
                Response { id, ok: true, protocol: ping.then_some(PROTOCOL), app: ping.then(|| "Taglio".into()), ..Default::default() }
            }
            Err((code, message)) => {
                Response { id, ok: false, error: Some(code.into()), message: Some(message.into()), ..Default::default() }
            }
        };
        let mut out = serde_json::to_vec(&resp)?;
        out.push(b'\n');
        let mut w = c;
        w.write_all(&out)?;
        if close {
            break;
        }
    }
    Ok(())
}
type Answer = std::result::Result<&'static str, (&'static str, &'static str)>;
fn handle(line: &[u8], s: &Shared) -> (Option<u64>, Answer) {
    // Before anything else, so that guessing tokens is slowed down as well.
    if !s.allow() {
        return (None, Err(("rate_limited", "too many requests; wait a moment")));
    }
    let Ok(q) = serde_json::from_slice::<Request>(line) else { return (None, Err(("bad_request", "the line is not a valid request"))) };
    if !same_secret(&q.token, &s.token) {
        return (q.id, Err(("unauthorized", "the token is wrong; read bridge.json again")));
    }
    let answer = match (q.kind.as_str(), q.path) {
        ("ping", _) => Ok("ping"),
        ("import_file", Some(p)) => check_path(&p, &s.options).and_then(|p| match s.events.try_send(BridgeEvent::ImportFile(p)) {
            Ok(()) => Ok("import_file"),
            Err(TrySendError::Full(_)) => Err(("busy", "Taglio is still working on earlier requests")),
            Err(TrySendError::Disconnected(_)) => Err(("busy", "Taglio does not accept files at the moment")),
        }),
        ("import_file", None) => Err(("bad_path", "the path is missing")),
        _ => Err(("unknown_type", "this request type is not known")),
    };
    (q.id, answer)
}
impl Shared {
    fn allow(&self) -> bool {
        let per_minute = f64::from(self.options.max_requests_per_minute);
        let mut b = self.bucket.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        b.0 = (b.0 + now.duration_since(b.1).as_secs_f64() * per_minute / 60.0).min(per_minute);
        b.1 = now;
        let ok = b.0 >= 1.0;
        if ok {
            b.0 -= 1.0;
        }
        ok
    }
}
/// Time does not depend on where the texts differ: digests of equal length are compared completely.
fn same_secret(a: &str, b: &str) -> bool {
    use sha2::{Digest, Sha256};
    let (a, b) = (Sha256::digest(a.as_bytes()), Sha256::digest(b.as_bytes()));
    let diff = a.iter().zip(b.iter()).fold(0u8, |d, (x, y)| std::hint::black_box(d | (x ^ y)));
    diff == 0
}
fn check_path(p: &str, o: &BridgeOptions) -> std::result::Result<PathBuf, (&'static str, &'static str)> {
    let path = PathBuf::from(p);
    if !path.is_absolute() || p.contains('\0') {
        return Err(("bad_path", "the path must be absolute"));
    }
    // Refused before the file system is asked: looking at a share already contacts the server.
    let b = p.as_bytes();
    let network = cfg!(windows) && b.len() > 1 && matches!(b[0], b'\\' | b'/') && matches!(b[1], b'\\' | b'/');
    if network && !o.allow_network_paths {
        return Err(("bad_path", "network and device paths are not accepted"));
    }
    let ext = path.extension().and_then(|e| e.to_str()).map(str::to_lowercase).unwrap_or_default();
    if !o.extensions.contains(&ext) {
        return Err(("bad_extension", "this file type is not accepted"));
    }
    let m = std::fs::metadata(&path).map_err(|_| ("not_found", "the file does not exist or cannot be read"))?;
    if !m.is_file() {
        return Err(("not_found", "the path is not a regular file"));
    }
    if m.len() > o.max_file_size {
        return Err(("too_large", "the file is too large"));
    }
    Ok(path)
}
fn read_info(p: &Path) -> Result<Info> {
    serde_json::from_slice(&store::read_limited(p, 1 << 16)?).map_err(|e| LibraryError::corrupt(p.display().to_string(), e))
}

/// For `taglio <file>` passing a file to the running instance, and as a reference client.
pub struct BridgeClient {
    stream: BufReader<TcpStream>,
    token: String,
    next: u64,
}
impl BridgeClient {
    pub fn connect(info_file: &Path) -> Result<Self> {
        let i = read_info(info_file)?;
        if i.protocol != PROTOCOL {
            return Err(LibraryError::Invalid(format!("the running Taglio uses bridge protocol {}, not {PROTOCOL}", i.protocol)));
        }
        Self::with_token(i.port, i.token)
    }
    fn with_token(port: u16, token: String) -> Result<Self> {
        let fail = |e| LibraryError::io("connect to Taglio at", Path::new("127.0.0.1"))(e);
        let s = TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, port)), Duration::from_secs(3)).map_err(fail)?;
        s.set_read_timeout(Some(Duration::from_secs(10))).map_err(fail)?;
        Ok(Self { stream: BufReader::new(s), token, next: 1 })
    }
    pub fn ping(&mut self) -> Result<()> {
        self.request("ping", None)
    }
    /// `path` must be absolute.
    pub fn import_file(&mut self, path: &Path) -> Result<()> {
        let p = path.to_str().ok_or_else(|| LibraryError::Invalid("the path is not valid Unicode".into()))?;
        self.request("import_file", Some(p))
    }
    fn request(&mut self, kind: &str, path: Option<&str>) -> Result<()> {
        let id = self.next;
        self.next += 1;
        let r = self.raw(&serde_json::json!({ "token": self.token, "id": id, "type": kind, "path": path }).to_string())?;
        if r.ok && r.id == Some(id) {
            return Ok(());
        }
        let why = format!("{}: {}", r.error.unwrap_or_default(), r.message.unwrap_or_default());
        Err(LibraryError::Invalid(format!("Taglio refused the request ({why})")))
    }
    fn raw(&mut self, line: &str) -> Result<Response> {
        let fail = |e| LibraryError::io("talk to Taglio at", Path::new("127.0.0.1"))(e);
        self.stream.get_mut().write_all(format!("{line}\n").as_bytes()).map_err(fail)?;
        let mut answer = vec![];
        self.stream.by_ref().take(MAX_LINE as u64).read_until(b'\n', &mut answer).map_err(fail)?;
        serde_json::from_slice(&answer).map_err(|e| LibraryError::corrupt("the answer of the bridge", e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Rig {
        dir: tempfile::TempDir,
        server: Option<BridgeServer>,
        events: Receiver<BridgeEvent>,
    }
    impl Rig {
        fn new(o: BridgeOptions) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let (s, events) = BridgeServer::start(&dir.path().join("bridge.json"), o).unwrap();
            Self { dir, server: Some(s), events }
        }
        fn file(&self, name: &str, size: usize) -> PathBuf {
            let p = self.dir.path().join(name);
            std::fs::write(&p, vec![b'x'; size]).unwrap();
            p
        }
        fn client(&self) -> BridgeClient {
            BridgeClient::connect(&self.dir.path().join("bridge.json")).unwrap()
        }
    }
    fn refused(r: Result<()>, code: &str) {
        let e = r.unwrap_err().to_string();
        assert!(e.contains(code), "{e}");
    }
    #[test]
    fn import_and_ping() {
        let mut r = Rig::new(BridgeOptions::default());
        let f = r.file("a.SVG", 10);
        let mut c = r.client();
        c.ping().unwrap();
        c.import_file(&f).unwrap();
        c.import_file(&f).unwrap();
        assert_eq!(r.events.try_iter().collect::<Vec<_>>(), vec![BridgeEvent::ImportFile(f); 2]);
        r.server = None;
        assert!(!r.dir.path().join("bridge.json").exists());
        assert!(c.ping().is_err(), "open connections end with the server");
    }
    #[test]
    fn wrong_token_closes_the_connection() {
        let r = Rig::new(BridgeOptions::default());
        let port = r.server.as_ref().unwrap().port();
        let f = r.file("a.svg", 1);
        let good = r.client().token;
        for bad in ["", "x", &good[1..], &format!("{good}0"), &good.to_uppercase()] {
            let mut c = BridgeClient::with_token(port, bad.into()).unwrap();
            refused(c.import_file(&f), "unauthorized");
            assert!(c.ping().is_err());
        }
        let mut c = r.client();
        assert_eq!(c.raw(r#"{"id":4,"type":"ping"}"#).unwrap().error.as_deref(), Some("unauthorized"));
        assert!(r.events.try_recv().is_err());
    }
    #[test]
    fn web_pages_cannot_talk_to_it() {
        let r = Rig::new(BridgeOptions::default());
        let mut c = r.client();
        assert_eq!(c.raw("POST / HTTP/1.1").unwrap().error.as_deref(), Some("bad_request"));
        assert!(c.raw("{}").is_err());
    }
    #[test]
    fn paths() {
        let r = Rig::new(BridgeOptions { max_file_size: 100, ..Default::default() });
        let mut c = r.client();
        refused(c.import_file(Path::new("a.svg")), "bad_path");
        refused(c.import_file(&r.dir.path().join("none.svg")), "not_found");
        refused(c.import_file(&r.file("a.exe", 1)), "bad_extension");
        refused(c.import_file(&r.file("noext", 1)), "bad_extension");
        refused(c.import_file(&r.file("big.svg", 101)), "too_large");
        std::fs::create_dir(r.dir.path().join("dir.svg")).unwrap();
        refused(c.import_file(&r.dir.path().join("dir.svg")), "not_found");
        #[cfg(windows)]
        refused(c.import_file(Path::new(r"\\server\share\a.svg")), "bad_path");
        refused(c.request("launch", None), "unknown_type");
        refused(c.request("import_file", None), "bad_path");
        assert!(r.events.try_recv().is_err());
        c.ping().unwrap();
    }
    #[test]
    fn limits() {
        let r = Rig::new(BridgeOptions { max_requests_per_minute: 3, ..Default::default() });
        let mut c = r.client();
        (0..3).for_each(|_| c.ping().unwrap());
        refused(c.ping(), "rate_limited");
        let r = Rig::new(BridgeOptions::default());
        let mut c = r.client();
        assert!(c.raw(&"x".repeat(MAX_LINE + 10)).is_err(), "too long a line ends the connection");
        let r = Rig::new(BridgeOptions { idle_timeout: Duration::from_millis(50), ..Default::default() });
        let mut c = r.client();
        std::thread::sleep(Duration::from_millis(600));
        assert!(c.ping().is_err());
    }
    #[test]
    fn full_queue_is_reported() {
        let r = Rig::new(BridgeOptions::default());
        let f = r.file("a.svg", 1);
        let mut c = r.client();
        (0..64).for_each(|_| c.import_file(&f).unwrap());
        refused(c.import_file(&f), "busy");
    }
    #[cfg(unix)]
    #[test]
    fn token_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let r = Rig::new(BridgeOptions::default());
        let m = std::fs::metadata(r.dir.path().join("bridge.json")).unwrap();
        assert_eq!(m.permissions().mode() & 0o777, 0o600);
    }
}
