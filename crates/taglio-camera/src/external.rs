//! USB cameras through a capture program such as ffmpeg.
//!
//! The program is started directly with a list of arguments, never through a shell, and must write
//! a picture (PNG, JPEG, BMP) or an endless series of JPEG pictures to its standard output.
use crate::http::{find, jpeg_len};
use crate::{CameraError, CameraInfo, CameraKind, CameraSource, Frame, Result};
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, sync_channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Platform {
    /// DirectShow
    Windows,
    /// AVFoundation
    MacOs,
    /// Video4Linux2
    Linux,
}
impl Platform {
    pub fn current() -> Option<Self> {
        match std::env::consts::OS {
            "windows" => Some(Self::Windows),
            "macos" => Some(Self::MacOs),
            "linux" => Some(Self::Linux),
            _ => None,
        }
    }
    fn install_hint(self) -> &'static str {
        match self {
            Self::Windows => {
                "Install ffmpeg (for example 'winget install ffmpeg') and restart Taglio, or enter the full path of ffmpeg.exe"
            }
            Self::MacOs => "Install ffmpeg (for example 'brew install ffmpeg'), or enter its full path such as /opt/homebrew/bin/ffmpeg",
            Self::Linux => "Install the ffmpeg package of your distribution, or enter its full path",
        }
    }
}
/// A capture program and its arguments. `{device}`, `{width}` and `{height}` are replaced inside
/// arguments; one argument always stays one argument.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaptureCommand {
    pub program: String,
    pub args: Vec<String>,
    /// Requested resolution, also used for `{width}` and `{height}`.
    pub size: Option<(u32, u32)>,
    /// The program keeps running and writes JPEG after JPEG. Much faster than one start per
    /// picture.
    pub streaming: bool,
    pub timeout_ms: u64,
    /// Limit for a single picture.
    pub max_bytes: usize,
}
impl CaptureCommand {
    /// ffmpeg preset for this system's camera interface.
    pub fn ffmpeg(platform: Platform, size: Option<(u32, u32)>, streaming: bool) -> Self {
        let mut a: Vec<&str> = vec!["-hide_banner", "-loglevel", "error", "-nostdin"];
        let (format, input) = match platform {
            Platform::Windows => ("dshow", "video={device}"),
            Platform::MacOs => ("avfoundation", "{device}:none"),
            Platform::Linux => ("v4l2", "{device}"),
        };
        a.extend(["-f", format]);
        if platform == Platform::MacOs {
            // Many Mac cameras refuse the interface's default rate.
            a.extend(["-framerate", "30"]);
        }
        if size.is_some() {
            a.extend(["-video_size", "{width}x{height}"]);
        }
        a.extend(["-i", input]);
        if streaming {
            a.extend(["-f", "mjpeg", "-q:v", "3", "-"]);
        } else {
            // The first pictures of a webcam are dark until its exposure has settled.
            a.extend(["-vf", "trim=start_frame=8", "-frames:v", "1", "-f", "image2pipe", "-c:v", "png", "-"]);
        }
        Self {
            program: "ffmpeg".into(),
            args: a.into_iter().map(Into::into).collect(),
            size,
            streaming,
            timeout_ms: 10_000,
            max_bytes: 64 << 20,
        }
    }
    pub fn validate(&self) -> Result<()> {
        if self.program.trim().is_empty() {
            return Err(CameraError::Invalid("the capture program is empty".into()));
        }
        if self.args.iter().chain([&self.program]).any(|a| a.contains('\0')) {
            return Err(CameraError::Invalid("the capture command contains a zero character".into()));
        }
        if self.size.is_none() && self.args.iter().any(|a| a.contains("{width}") || a.contains("{height}")) {
            return Err(CameraError::Invalid("the capture command uses {width} or {height} but no size is set".into()));
        }
        if !(100..=120_000).contains(&self.timeout_ms) || self.max_bytes == 0 {
            return Err(CameraError::Invalid("the capture timeout must be 0.1 to 120 s and the size limit above zero".into()));
        }
        Ok(())
    }
    /// Arguments as they are handed to the program.
    pub fn arguments(&self, device: &str) -> Vec<String> {
        let (w, h) = self.size.unwrap_or_default();
        // The device goes last so that braces in its name are not expanded.
        self.args
            .iter()
            .map(|a| a.replace("{width}", &w.to_string()).replace("{height}", &h.to_string()).replace("{device}", device))
            .collect()
    }
}
fn missing(program: &str) -> CameraError {
    let remedy = match Platform::current() {
        Some(p) if program.to_ascii_lowercase().contains("ffmpeg") => p.install_hint(),
        _ => "Check the program name or enter its full path",
    };
    CameraError::ProgramMissing { program: program.into(), remedy: remedy.into() }
}
fn spawn(program: &str, args: &[String]) -> Result<Child> {
    let mut c = Command::new(program);
    c.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    c.spawn().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => missing(program),
        _ => CameraError::CommandFailed(format!("cannot start '{program}': {e}")),
    })
}
/// Read a pipe on its own thread. Sends the data, or `None` if there was more than `max`.
fn drain(r: Option<impl Read + Send + 'static>, max: usize) -> Receiver<Option<Vec<u8>>> {
    let (tx, rx) = sync_channel(1);
    std::thread::spawn(move || {
        let mut out = vec![];
        if let Some(r) = r {
            // A read error means that the program has gone; its exit status tells more.
            let _ = r.take(max as u64 + 1).read_to_end(&mut out);
        }
        let _ = tx.send((out.len() <= max).then_some(out));
    });
    rx
}
fn stop(c: &mut Child) {
    let _ = c.kill();
    let _ = c.wait();
}
struct Output {
    ok: bool,
    stdout: Vec<u8>,
    stderr: String,
}
fn run(program: &str, args: &[String], timeout_ms: u64, max: usize) -> Result<Output> {
    let end = Instant::now() + Duration::from_millis(timeout_ms);
    let mut child = spawn(program, args)?;
    let (out, err) = (drain(child.stdout.take(), max), drain(child.stderr.take(), 1 << 20));
    let got = match out.recv_timeout(end.saturating_duration_since(Instant::now())) {
        Ok(Some(v)) => Ok(v),
        Ok(None) => Err(CameraError::TooLarge(max)),
        Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => Err(CameraError::Timeout(timeout_ms)),
    };
    let stdout = got.inspect_err(|_| stop(&mut child))?;
    // Output is closed; the program should end now.
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(5)),
            Ok(None) => {
                stop(&mut child);
                return Err(CameraError::Timeout(timeout_ms));
            }
            Err(e) => return Err(CameraError::CommandFailed(e.to_string())),
        }
    };
    let stderr = err.recv_timeout(Duration::from_secs(1)).ok().flatten().unwrap_or_default();
    Ok(Output { ok: status.success(), stdout, stderr: String::from_utf8_lossy(&stderr).into_owned() })
}
/// Last lines of a program's messages, fit for a dialog.
fn tail(s: &str) -> String {
    let v: Vec<&str> = s.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let t = v[v.len().saturating_sub(3)..].join(" | ");
    if t.is_empty() { "the program gave no reason".into() } else { t.chars().take(500).collect() }
}

/// Cameras in the messages of `ffmpeg -list_devices` (dshow, avfoundation) or the output of
/// `ffmpeg -sources v4l2`. Understands both the sectioned and the tagged dshow layout.
pub fn parse_devices(platform: Platform, text: &str) -> Vec<CameraInfo> {
    let mut out: Vec<CameraInfo> = vec![];
    let mut video = false;
    let cam = |id: &str, name: &str| CameraInfo { id: id.into(), name: name.into(), kind: CameraKind::External };
    for line in text.lines() {
        let body = match line.find("] ") {
            Some(i) if line.trim_start().starts_with('[') => line[i + 2..].trim(),
            _ => line.trim(),
        };
        match platform {
            Platform::Windows => {
                if body.contains("DirectShow video devices") {
                    video = true;
                } else if body.contains("DirectShow audio devices") {
                    video = false;
                } else if let Some(alt) = body.strip_prefix("Alternative name ") {
                    // Unique even when two identical cameras are connected.
                    if video && let Some(c) = out.last_mut() {
                        c.id = alt.trim_matches('"').into();
                    }
                } else if let Some((name, rest)) = body.strip_prefix('"').and_then(|b| b.rsplit_once('"')) {
                    match rest.trim() {
                        "(video)" => video = true,
                        "(audio)" | "(none)" => video = false,
                        _ => {}
                    }
                    if video {
                        out.push(cam(name, name));
                    }
                }
            }
            Platform::MacOs => {
                if body.contains("AVFoundation video devices") {
                    video = true;
                } else if body.contains("AVFoundation audio devices") {
                    video = false;
                } else if video
                    && let Some((index, name)) = body.strip_prefix('[').and_then(|b| b.split_once("] "))
                    && index.chars().all(|c| c.is_ascii_digit())
                    && !name.starts_with("Capture screen")
                {
                    // Indices change when cameras are plugged in; names do not.
                    let id = if out.iter().any(|c| c.id == name) { index } else { name };
                    out.push(cam(id, name));
                }
            }
            Platform::Linux => {
                let l = body.trim_start_matches('*').trim();
                if let Some((dev, rest)) = l.split_once(' ')
                    && dev.starts_with("/dev/video")
                {
                    let name = rest.split_once('[').and_then(|(_, r)| r.split_once(']')).map_or(dev, |x| x.0);
                    out.push(cam(dev, name));
                }
            }
        }
    }
    out
}
/// Ask ffmpeg for the connected cameras.
pub fn enumerate(program: &str, platform: Platform) -> Result<Vec<CameraInfo>> {
    let args: &[&str] = match platform {
        Platform::Windows => &["-hide_banner", "-nostdin", "-list_devices", "true", "-f", "dshow", "-i", "dummy"],
        Platform::MacOs => &["-hide_banner", "-nostdin", "-f", "avfoundation", "-list_devices", "true", "-i", ""],
        Platform::Linux => &["-hide_banner", "-sources", "v4l2"],
    };
    // Listing always "fails" because nothing is opened, so the exit status means nothing.
    let o = run(program, &args.iter().map(|s| s.to_string()).collect::<Vec<_>>(), 10_000, 1 << 20)?;
    let mut v = parse_devices(platform, &format!("{}\n{}", o.stderr, String::from_utf8_lossy(&o.stdout)));
    if v.is_empty() && platform == Platform::Linux {
        // Builds without device listing: offer the device nodes themselves.
        v = (0..16)
            .map(|i| format!("/dev/video{i}"))
            .filter(|p| std::path::Path::new(p).exists())
            .map(|p| CameraInfo { id: p.clone(), name: p, kind: CameraKind::External })
            .collect();
    }
    Ok(v)
}

/// What the reader thread of a streaming program has seen so far.
#[derive(Default)]
struct Feed {
    latest: Option<Vec<u8>>,
    ended: Option<CameraError>,
}
type Shared = Arc<(Mutex<Feed>, Condvar)>;
fn lock(s: &Shared) -> MutexGuard<'_, Feed> {
    s.0.lock().unwrap_or_else(PoisonError::into_inner)
}
struct Stream {
    child: Child,
    feed: Shared,
    messages: Receiver<Option<Vec<u8>>>,
}
impl Drop for Stream {
    fn drop(&mut self) {
        stop(&mut self.child);
    }
}
fn start_stream(program: &str, args: &[String], max: usize) -> Result<Stream> {
    let mut child = spawn(program, args)?;
    let feed: Shared = Default::default();
    let (out, shared) = (child.stdout.take(), feed.clone());
    let messages = drain(child.stderr.take(), 1 << 20);
    std::thread::spawn(move || {
        let mut end = CameraError::CommandFailed("the capture program stopped".into());
        let mut buf: Vec<u8> = vec![];
        let mut b = vec![0; 64 << 10];
        if let Some(mut out) = out {
            while let Ok(n) = out.read(&mut b) {
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&b[..n]);
                while let Some(i) = find(&buf, &[0xFF, 0xD8, 0xFF])
                    && let Some(n) = jpeg_len(&buf[i..])
                {
                    lock(&shared).latest = Some(buf[i..i + n].to_vec());
                    shared.1.notify_all();
                    buf.drain(..i + n);
                }
                if buf.len() > max {
                    end = CameraError::TooLarge(max);
                    break;
                }
            }
        }
        lock(&shared).ended = Some(end);
        shared.1.notify_all();
    });
    Ok(Stream { child, feed, messages })
}

/// Camera behind a [`CaptureCommand`].
pub struct ExternalCamera {
    pub command: CaptureCommand,
    platform: Option<Platform>,
    open: Option<CameraInfo>,
    size: Option<(u32, u32)>,
    stream: Option<Stream>,
}
impl ExternalCamera {
    /// `platform` selects how devices are listed; `None` for a program that needs no device.
    pub fn new(command: CaptureCommand, platform: Option<Platform>) -> Result<Self> {
        command.validate()?;
        Ok(Self { command, platform, open: None, size: None, stream: None })
    }
    /// ffmpeg preset for the running system.
    pub fn system(size: Option<(u32, u32)>, streaming: bool) -> Result<Self> {
        let p = Platform::current().ok_or_else(|| {
            CameraError::Unsupported("webcams on this system; use a network camera or enter your own capture command".into())
        })?;
        Self::new(CaptureCommand::ffmpeg(p, size, streaming), Some(p))
    }
    fn capture(&mut self, device: &str) -> Result<Frame> {
        let c = &self.command;
        let args = c.arguments(device);
        if !c.streaming {
            let o = run(&c.program, &args, c.timeout_ms, c.max_bytes)?;
            if !o.ok || o.stdout.is_empty() {
                return Err(CameraError::CommandFailed(tail(&o.stderr)));
            }
            return Frame::decode(&o.stdout);
        }
        if self.stream.is_none() {
            self.stream = Some(start_stream(&c.program, &args, c.max_bytes)?);
        }
        let Some(s) = &self.stream else { return Err(CameraError::NotOpen) };
        let limit = Duration::from_millis(c.timeout_ms);
        let (mut g, _) = s
            .feed
            .1
            .wait_timeout_while(lock(&s.feed), limit, |f| f.latest.is_none() && f.ended.is_none())
            .unwrap_or_else(PoisonError::into_inner);
        let (got, ended) = (g.latest.take(), g.ended.clone());
        drop(g);
        match (got, ended) {
            (Some(b), _) => Frame::decode(&b),
            (None, Some(e)) => {
                let why = s.messages.recv_timeout(Duration::from_millis(500)).ok().flatten().unwrap_or_default();
                // The next grab starts the program again.
                self.stream = None;
                Err(match e {
                    CameraError::CommandFailed(m) => CameraError::CommandFailed(format!("{m}: {}", tail(&String::from_utf8_lossy(&why)))),
                    e => e,
                })
            }
            (None, None) => {
                self.stream = None;
                Err(CameraError::Timeout(self.command.timeout_ms))
            }
        }
    }
}
impl CameraSource for ExternalCamera {
    fn list(&mut self) -> Result<Vec<CameraInfo>> {
        match self.platform {
            Some(p) => enumerate(&self.command.program, p),
            None => {
                Ok(vec![CameraInfo { id: "command".into(), name: format!("Command {}", self.command.program), kind: CameraKind::External }])
            }
        }
    }
    /// Takes one picture to prove that the camera works. The id may also be typed by the user.
    fn open(&mut self, id: &str) -> Result<()> {
        self.close();
        self.command.validate()?;
        if id.is_empty() || id.contains('\0') {
            return Err(CameraError::NoSuchCamera(id.into()));
        }
        self.size = Some(self.capture(id)?.size());
        self.open = Some(CameraInfo { id: id.into(), name: id.into(), kind: CameraKind::External });
        Ok(())
    }
    fn close(&mut self) {
        (self.open, self.size, self.stream) = (None, None, None);
    }
    fn info(&self) -> Option<&CameraInfo> {
        self.open.as_ref()
    }
    fn resolution(&self) -> Option<(u32, u32)> {
        self.size
    }
    fn grab(&mut self) -> Result<Frame> {
        let id = self.open.as_ref().ok_or(CameraError::NotOpen)?.id.clone();
        let f = self.capture(&id)?;
        self.size = Some(f.size());
        Ok(f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    #[test]
    fn device_lists() {
        let old = "[dshow @ 000001] DirectShow video devices (some may be both video and audio devices)\n[dshow @ 000001]  \"HD Webcam\"\n[dshow @ 000001]     Alternative name \"@device_pnp_\\\\?\\usb#1\"\n[dshow @ 000001]  \"HD Webcam\"\n[dshow @ 000001]     Alternative name \"@device_pnp_\\\\?\\usb#2\"\n[dshow @ 000001] DirectShow audio devices\n[dshow @ 000001]  \"Microphone (HD)\"\n[dshow @ 000001]     Alternative name \"@device_cm_x\"\ndummy: Immediate exit requested\n";
        let v = parse_devices(Platform::Windows, old);
        assert_eq!(v.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["@device_pnp_\\\\?\\usb#1", "@device_pnp_\\\\?\\usb#2"]);
        assert_eq!(v[0].name, "HD Webcam");
        let new = "[in#0 @ 0a] \"Integrated Camera\" (video)\n[in#0 @ 0a]   Alternative name \"@pnp_a\"\n[in#0 @ 0a] \"OBS\" (none)\n[in#0 @ 0a]   Alternative name \"@pnp_b\"\n[in#0 @ 0a] \"Mic\" (audio)\nError opening input file dummy.";
        let v = parse_devices(Platform::Windows, new);
        assert_eq!((v.len(), v[0].name.as_str(), v[0].id.as_str()), (1, "Integrated Camera", "@pnp_a"));
        let mac = "[AVFoundation indev @ 0x7f] AVFoundation video devices:\n[AVFoundation indev @ 0x7f] [0] FaceTime HD Camera\n[AVFoundation indev @ 0x7f] [1] USB Cam\n[AVFoundation indev @ 0x7f] [2] USB Cam\n[AVFoundation indev @ 0x7f] [3] Capture screen 0\n[AVFoundation indev @ 0x7f] AVFoundation audio devices:\n[AVFoundation indev @ 0x7f] [0] Built-in Microphone\n: Input/output error";
        let v = parse_devices(Platform::MacOs, mac);
        assert_eq!(v.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["FaceTime HD Camera", "USB Cam", "2"]);
        let linux =
            "Auto-detected sources for video4linux2,v4l2:\n  /dev/video0 [UVC Camera (046d:0825)] (none)\n* /dev/video2 [HD Cam] (none)\n";
        let v = parse_devices(Platform::Linux, linux);
        assert_eq!((v[0].name.as_str(), v[1].id.as_str()), ("UVC Camera (046d:0825)", "/dev/video2"));
        assert!(parse_devices(Platform::Linux, "garbage \" [ ]").is_empty());
    }
    #[test]
    fn device_names_stay_one_argument() {
        for p in [Platform::Windows, Platform::MacOs, Platform::Linux] {
            let c = CaptureCommand::ffmpeg(p, Some((1280, 720)), false);
            c.validate().unwrap();
            let a = c.arguments("My Cam\"; rm -rf / {width} &");
            assert_eq!(a.len(), c.args.len());
            assert!(a.iter().any(|a| a.contains("My Cam\"; rm -rf / {width} &")) && a.contains(&"1280x720".to_string()));
        }
        let mut c = CaptureCommand::ffmpeg(Platform::Linux, None, true);
        c.args.push("{width}".into());
        assert!(c.validate().is_err());
    }
    #[test]
    fn missing_program_names_the_remedy() {
        let mut c = CaptureCommand::ffmpeg(Platform::current().unwrap_or(Platform::Linux), None, false);
        c.program = "ffmpeg-that-does-not-exist".into();
        let mut cam = ExternalCamera::new(c, Platform::current()).unwrap();
        for e in [cam.open("x").unwrap_err(), cam.list().err().unwrap_or(missing("ffmpeg"))] {
            assert!(matches!(e, CameraError::ProgramMissing { .. }) && e.to_string().contains("ffmpeg"), "{e}");
        }
    }
    /// Not a test of its own: the other tests start this binary again as their capture program.
    #[test]
    fn helper_process() {
        let Some(mode) = std::env::args().find_map(|a| a.strip_prefix("helper-").map(str::to_owned)) else { return };
        let mut o = std::io::stdout().lock();
        let j = crate::http::tests::jpeg(77);
        match mode.as_str() {
            "stream" => {
                for _ in 0..3 {
                    o.write_all(&j).unwrap();
                }
                o.flush().unwrap();
                std::thread::sleep(Duration::from_secs(20));
            }
            "sleep" => std::thread::sleep(Duration::from_secs(20)),
            _ => {
                eprintln!("no camera here");
                std::process::exit(3);
            }
        }
    }
    fn helper(mode: &str, streaming: bool) -> ExternalCamera {
        // The test harness treats every free argument as a name filter; the second matches nothing.
        let args = ["external::tests::helper_process", "{device}", "--nocapture", "--test-threads=1"].map(String::from).to_vec();
        let program = std::env::current_exe().unwrap().to_string_lossy().into_owned();
        let c = CaptureCommand {
            program,
            args,
            size: None,
            streaming,
            timeout_ms: if mode == "sleep" { 300 } else { 8000 },
            max_bytes: 1 << 20,
        };
        ExternalCamera::new(c, None).unwrap()
    }
    #[test]
    fn runs_streams_and_stops_programs() {
        let mut s = helper("stream", true);
        // The harness prints text before the pictures, which the stream reader has to skip.
        s.open("helper-stream").unwrap();
        assert_eq!(s.resolution(), Some((16, 8)));
        s.close();
        assert_eq!(s.grab(), Err(CameraError::NotOpen));
        assert_eq!(helper("sleep", false).open("helper-sleep"), Err(CameraError::Timeout(300)));
        assert_eq!(helper("sleep", true).open("helper-sleep"), Err(CameraError::Timeout(300)));
        for streaming in [false, true] {
            let e = helper("fail", streaming).open("helper-fail").unwrap_err();
            assert!(e.to_string().contains("no camera here"), "{e}");
        }
    }
}
