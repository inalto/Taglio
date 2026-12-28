//! Network cameras that offer a JPEG snapshot or an MJPEG stream over plain HTTP.
use crate::{CameraError, CameraInfo, CameraKind, CameraSource, Frame, Result};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

const MAX_HEAD: usize = 32 << 10;

/// Reads the first picture from an address on every grab.
#[derive(Debug, Clone)]
pub struct HttpCamera {
    url: Url,
    info: CameraInfo,
    open: bool,
    size: Option<(u32, u32)>,
    /// Limit for one whole grab.
    pub timeout: Duration,
    pub max_bytes: usize,
}
#[derive(Debug, Clone, PartialEq, Eq)]
struct Url {
    host: String,
    port: u16,
    path: String,
}
fn parse_url(s: &str) -> Result<Url> {
    let bad = |m: &str| CameraError::Invalid(format!("camera address '{s}': {m}"));
    let s = s.trim();
    if s.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(bad("spaces are not allowed; write them as %20"));
    }
    if s.len() >= 8 && s.is_char_boundary(8) && s[..8].eq_ignore_ascii_case("https://") {
        return Err(CameraError::Unsupported(
            "encrypted camera addresses (https); use the camera's plain http address on your own network".into(),
        ));
    }
    let rest = match s.get(..7) {
        Some(p) if p.eq_ignore_ascii_case("http://") => &s[7..],
        _ => return Err(bad("it must start with http://")),
    };
    let cut = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (auth, path) = rest.split_at(cut);
    if auth.contains('@') {
        return Err(CameraError::Unsupported(
            "a user name and password in the camera address; allow anonymous snapshots in the camera".into(),
        ));
    }
    let path = path.split('#').next().unwrap_or("");
    let path = if path.starts_with('/') { path.to_owned() } else { format!("/{path}") };
    let after = if auth.starts_with('[') { auth.find(']').ok_or_else(|| bad("the IPv6 address is not closed"))? } else { 0 };
    let (host, port) = match auth[after..].rfind(':') {
        Some(i) => (&auth[..after + i], auth[after + i + 1..].parse().map_err(|_| bad("the port is not a number"))?),
        None => (auth, 80),
    };
    if host.is_empty() || port == 0 {
        return Err(bad("the host or port is missing"));
    }
    Ok(Url { host: host.into(), port, path })
}

/// Length of the JPEG picture at the start of `b`, or `None` while it is incomplete.
/// Walks the segments, so end markers inside embedded thumbnails do not confuse it.
pub(crate) fn jpeg_len(b: &[u8]) -> Option<usize> {
    let mut i = 2;
    loop {
        while *b.get(i)? != 0xFF {
            i += 1;
        }
        while *b.get(i)? == 0xFF {
            i += 1;
        }
        let m = b[i];
        i += 1;
        match m {
            0xD9 => return Some(i),
            // Stuffed bytes, restart markers and stand-alone markers have no length.
            0x00 | 0x01 | 0xD0..=0xD8 => {}
            _ => {
                let n = u16::from_be_bytes([*b.get(i)?, *b.get(i + 1)?]) as usize;
                i += n.max(2);
            }
        }
    }
}
pub(crate) fn find(h: &[u8], n: &[u8]) -> Option<usize> {
    h.windows(n.len()).position(|w| w == n)
}

/// Socket with one deadline over all reads and a cap on the total size.
struct Conn {
    s: TcpStream,
    end: Instant,
    timeout: Duration,
    left: usize,
    max: usize,
    buf: Vec<u8>,
    eof: bool,
}
impl Conn {
    fn fill(&mut self) -> Result<()> {
        let late = CameraError::Timeout(self.timeout.as_millis() as u64);
        let t = self.end.saturating_duration_since(Instant::now());
        if t.is_zero() {
            return Err(late);
        }
        self.s.set_read_timeout(Some(t)).map_err(|e| CameraError::Io(e.to_string()))?;
        let mut b = [0; 16 << 10];
        match self.s.read(&mut b) {
            Ok(0) => self.eof = true,
            Ok(n) => {
                self.left = self.left.checked_sub(n).ok_or(CameraError::TooLarge(self.max))?;
                self.buf.extend_from_slice(&b[..n]);
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => return Err(late),
            // Windows sometimes reports a timeout this way.
            Err(e) if cfg!(windows) && e.raw_os_error() == Some(997) => return Err(late),
            Err(e) => return Err(CameraError::Io(format!("the connection to the camera broke: {e}"))),
        }
        Ok(())
    }
    fn need(&mut self) -> Result<()> {
        self.fill()?;
        if self.eof { Err(CameraError::Io("the camera closed the connection too early".into())) } else { Ok(()) }
    }
    fn until(&mut self, mark: &[u8], max: usize) -> Result<Vec<u8>> {
        loop {
            if let Some(i) = find(&self.buf, mark) {
                let head = self.buf[..i].to_vec();
                self.buf.drain(..i + mark.len());
                return Ok(head);
            }
            if self.buf.len() > max {
                return Err(CameraError::Io("the camera sent an endless header".into()));
            }
            self.need()?;
        }
    }
    fn take(&mut self, n: usize) -> Result<Vec<u8>> {
        if n > self.max {
            return Err(CameraError::TooLarge(self.max));
        }
        while self.buf.len() < n {
            self.need()?;
        }
        Ok(self.buf.drain(..n).collect())
    }
}
fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines().find_map(|l| l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case(name)).map(|(_, v)| v.trim()))
}
fn length(head: &str) -> Result<Option<usize>> {
    header(head, "content-length").map(|v| v.parse().map_err(|_| CameraError::Io("the camera sent an invalid length".into()))).transpose()
}

impl HttpCamera {
    pub fn new(url: &str) -> Result<Self> {
        let u = parse_url(url)?;
        let id = format!("http://{}:{}{}", u.host, u.port, u.path);
        let info = CameraInfo { id, name: format!("Network camera {}", u.host), kind: CameraKind::Http };
        Ok(Self { url: u, info, open: false, size: None, timeout: Duration::from_secs(5), max_bytes: 32 << 20 })
    }
    fn fetch(&self) -> Result<Vec<u8>> {
        let end = Instant::now() + self.timeout;
        let name = self.url.host.trim_matches(['[', ']']);
        let addrs =
            (name, self.url.port).to_socket_addrs().map_err(|e| CameraError::Io(format!("cannot find '{name}' on the network: {e}")))?;
        let mut last = CameraError::Io(format!("'{name}' has no address"));
        let mut stream = None;
        for a in addrs {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                last = CameraError::Timeout(self.timeout.as_millis() as u64);
                break;
            }
            match TcpStream::connect_timeout(&a, left) {
                Ok(s) => {
                    stream = Some(s);
                    break;
                }
                Err(e) if e.kind() == std::io::ErrorKind::TimedOut => last = CameraError::Timeout(self.timeout.as_millis() as u64),
                Err(e) => last = CameraError::Io(format!("cannot connect to the camera at {a}: {e}")),
            }
        }
        let mut s = stream.ok_or(last)?;
        let io = |e: std::io::Error| CameraError::Io(format!("cannot ask the camera for a picture: {e}"));
        s.set_write_timeout(Some(self.timeout)).map_err(io)?;
        let host = if self.url.port == 80 { self.url.host.clone() } else { format!("{}:{}", self.url.host, self.url.port) };
        // One write: some cameras do not wait for a request that arrives in pieces.
        let ask = format!(
            "GET {} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: Taglio\r\nAccept: image/jpeg, multipart/x-mixed-replace, image/*\r\nConnection: close\r\n\r\n",
            self.url.path
        );
        s.write_all(ask.as_bytes()).map_err(io)?;
        let mut c = Conn {
            s,
            end,
            timeout: self.timeout,
            left: self.max_bytes.saturating_add(MAX_HEAD),
            max: self.max_bytes,
            buf: vec![],
            eof: false,
        };
        let head = String::from_utf8_lossy(&c.until(b"\r\n\r\n", MAX_HEAD)?).into_owned();
        let status = head.split_whitespace().nth(1).and_then(|s| s.parse::<u16>().ok());
        match status {
            Some(200) if head.starts_with("HTTP/") => {}
            Some(401 | 403) => {
                return Err(CameraError::Unsupported("cameras that ask for a password; allow anonymous snapshots in the camera".into()));
            }
            Some(n @ 300..=399) => {
                let to = header(&head, "location")
                    .unwrap_or("another address")
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(200)
                    .collect::<String>();
                return Err(CameraError::Io(format!("the camera redirects to {to} (status {n}); enter that address instead")));
            }
            Some(n) => return Err(CameraError::Io(format!("the camera answered with status {n}; check the address"))),
            None => return Err(CameraError::Io("the answer is not HTTP; check the address and port".into())),
        }
        let kind = header(&head, "content-type").unwrap_or("").to_ascii_lowercase();
        let chunked = header(&head, "transfer-encoding").is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
        if kind.starts_with("multipart/") {
            return first_part(&mut c, chunked);
        }
        if kind.starts_with("text/") {
            return Err(CameraError::Io("this address shows a web page, not a picture; use the camera's snapshot address".into()));
        }
        if chunked {
            let mut out = vec![];
            while let Some(b) = chunk(&mut c)? {
                out.extend(b);
            }
            return Ok(out);
        }
        if let Some(n) = length(&head)? {
            return c.take(n);
        }
        while !c.eof {
            c.fill()?;
        }
        Ok(c.buf)
    }
}
/// Next piece of a chunked body, `None` at the end.
fn chunk(c: &mut Conn) -> Result<Option<Vec<u8>>> {
    let line = c.until(b"\r\n", 1024)?;
    let line = String::from_utf8_lossy(&line);
    let n = usize::from_str_radix(line.split(';').next().unwrap_or("").trim(), 16)
        .map_err(|_| CameraError::Io("the camera sent a damaged chunk".into()))?;
    if n == 0 {
        return Ok(None);
    }
    let b = c.take(n)?;
    c.take(2)?;
    Ok(Some(b))
}
/// First complete JPEG of an MJPEG stream. The part length is optional in practice, so the
/// picture's own structure decides where it ends.
fn first_part(c: &mut Conn, chunked: bool) -> Result<Vec<u8>> {
    let mut data = vec![];
    loop {
        if chunked {
            data.extend(chunk(c)?.ok_or_else(|| CameraError::Io("the stream ended before the first picture".into()))?);
        } else {
            // The first part often arrives together with the header.
            if c.buf.is_empty() {
                c.need()?;
            }
            data.append(&mut c.buf);
        }
        if let Some(i) = find(&data, &[0xFF, 0xD8, 0xFF])
            && let Some(n) = jpeg_len(&data[i..])
        {
            return Ok(data[i..i + n].to_vec());
        }
    }
}
impl CameraSource for HttpCamera {
    fn list(&mut self) -> Result<Vec<CameraInfo>> {
        Ok(vec![self.info.clone()])
    }
    /// Fetches one picture to prove that the camera works.
    fn open(&mut self, id: &str) -> Result<()> {
        if id != self.info.id {
            return Err(CameraError::NoSuchCamera(id.into()));
        }
        self.size = Some(Frame::decode(&self.fetch()?)?.size());
        self.open = true;
        Ok(())
    }
    fn close(&mut self) {
        (self.open, self.size) = (false, None);
    }
    fn info(&self) -> Option<&CameraInfo> {
        self.open.then_some(&self.info)
    }
    fn resolution(&self) -> Option<(u32, u32)> {
        self.size
    }
    fn grab(&mut self) -> Result<Frame> {
        if !self.open {
            return Err(CameraError::NotOpen);
        }
        let f = Frame::decode(&self.fetch()?)?;
        self.size = Some(f.size());
        Ok(f)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::net::TcpListener;
    pub(crate) fn jpeg(c: u8) -> Vec<u8> {
        use image::ImageEncoder;
        let mut out = vec![];
        image::codecs::jpeg::JpegEncoder::new(&mut out).write_image(&vec![c; 16 * 8 * 3], 16, 8, image::ExtendedColorType::Rgb8).unwrap();
        out
    }
    /// Serve the same bytes to `n` clients; `hold` keeps the connection open afterwards.
    fn serve(body: Vec<u8>, n: usize, hold: Duration) -> HttpCamera {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for _ in 0..n {
                let (mut s, _) = l.accept().unwrap();
                let mut b = [0; 2048];
                let _ = s.read(&mut b);
                let _ = s.write_all(&body);
                std::thread::sleep(hold);
            }
        });
        let mut c = HttpCamera::new(&format!("http://127.0.0.1:{port}/snap.jpg?x=1")).unwrap();
        c.timeout = Duration::from_millis(1500);
        c
    }
    fn open(c: &mut HttpCamera) -> Result<()> {
        let id = c.list().unwrap()[0].id.clone();
        c.open(&id)
    }
    fn reply(head: &str, body: &[u8]) -> Vec<u8> {
        [format!("HTTP/1.1 200 OK\r\n{head}\r\n\r\n").as_bytes(), body].concat()
    }
    #[test]
    fn addresses() {
        assert_eq!(parse_url("http://cam.local").unwrap(), Url { host: "cam.local".into(), port: 80, path: "/".into() });
        assert_eq!(parse_url("HTTP://[::1]:81/a?b#c").unwrap(), Url { host: "[::1]".into(), port: 81, path: "/a?b".into() });
        assert!(matches!(parse_url("https://x/"), Err(CameraError::Unsupported(_))));
        for s in ["", "ftp://x", "http://", "http://x:99999/", "http://a b/", "http://x/\r\nEvil: 1", "http://u:p@x/", "http://[::1/"] {
            assert!(parse_url(s).is_err(), "{s}");
        }
    }
    #[test]
    fn snapshot_variants() {
        let j = jpeg(120);
        let sized = reply(&format!("Content-Type: image/jpeg\r\nContent-Length: {}", j.len()), &j);
        let to_end = reply("Content-Type: image/jpeg", &j);
        let (a, b) = j.split_at(100);
        let body = [b"64\r\n".as_slice(), a, format!("\r\n{:x};x=y\r\n", b.len()).as_bytes(), b, b"\r\n0\r\n\r\n"].concat();
        let chunked = reply("Content-Type: image/jpeg\r\nTransfer-Encoding: chunked", &body);
        for r in [sized, to_end, chunked] {
            let mut c = serve(r, 2, Duration::ZERO);
            open(&mut c).unwrap();
            assert_eq!(c.resolution(), Some((16, 8)));
            assert!(c.grab().unwrap().rgb[0].abs_diff(120) < 3);
        }
    }
    #[test]
    fn stream_returns_the_first_picture_without_waiting_for_the_end() {
        let part = [b"--b\r\nContent-Type: image/jpeg\r\n\r\n".as_slice(), &jpeg(50), b"\r\n--b\r\n"].concat();
        let mut c = serve(reply("Content-Type: multipart/x-mixed-replace; boundary=b", &part), 1, Duration::from_secs(3));
        let t = Instant::now();
        open(&mut c).unwrap();
        assert!(t.elapsed() < Duration::from_secs(1));
    }
    #[test]
    fn failures_are_explained() {
        let mut slow = serve(b"HTTP/1.1 200 OK\r\n".to_vec(), 1, Duration::from_secs(2));
        slow.timeout = Duration::from_millis(200);
        assert_eq!(open(&mut slow), Err(CameraError::Timeout(200)));
        let mut big = serve(reply("Content-Length: 99999999999", b""), 1, Duration::ZERO);
        assert!(matches!(open(&mut big), Err(CameraError::TooLarge(_))));
        let mut flood = serve(reply("Content-Type: image/jpeg", &vec![0; 200_000]), 1, Duration::ZERO);
        flood.max_bytes = 50_000;
        assert!(matches!(open(&mut flood), Err(CameraError::TooLarge(50_000))));
        for (r, want) in [
            ("HTTP/1.1 404 No\r\n\r\n", "404"),
            ("HTTP/1.1 302 F\r\nLocation: http://y/\r\n\r\n", "http://y/"),
            ("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n\r\n", "web page"),
            ("SSH-2.0 x\r\n\r\n", "not HTTP"),
        ] {
            let e = open(&mut serve(r.as_bytes().to_vec(), 1, Duration::ZERO)).unwrap_err().to_string();
            assert!(e.contains(want), "{e}");
        }
    }
    #[test]
    fn jpeg_length_needs_the_whole_picture() {
        let mut j = jpeg(9);
        let n = j.len();
        assert_eq!(jpeg_len(&j[..n - 1]), None);
        j.extend([1, 2, 3]);
        assert_eq!(jpeg_len(&j), Some(n));
    }
}
