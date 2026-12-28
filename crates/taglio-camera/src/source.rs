//! The camera interface, pictures on disk and the simulated camera.
use crate::{CameraError, Frame, Intrinsics, PatternSpec, Pose, Result};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use taglio_geometry::Point;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CameraKind {
    File,
    Http,
    External,
    Simulator,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CameraInfo {
    /// Stable identity; calibrations are bound to it.
    pub id: String,
    pub name: String,
    pub kind: CameraKind,
}
/// A source of pictures. All calls block; run them on a worker thread.
pub trait CameraSource: Send {
    /// Cameras this source can open right now.
    fn list(&mut self) -> Result<Vec<CameraInfo>>;
    fn open(&mut self, id: &str) -> Result<()>;
    fn close(&mut self);
    /// The open camera.
    fn info(&self) -> Option<&CameraInfo>;
    /// Known after opening for some sources and after the first picture for all.
    fn resolution(&self) -> Option<(u32, u32)>;
    fn grab(&mut self) -> Result<Frame>;
}

/// An image file, or a folder whose pictures are played in name order over and over.
#[derive(Debug, Clone)]
pub struct FileCamera {
    path: PathBuf,
    files: Vec<PathBuf>,
    next: usize,
    open: Option<CameraInfo>,
    size: Option<(u32, u32)>,
}
const MAX_FILE: u64 = 256 << 20;
impl FileCamera {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into(), files: vec![], next: 0, open: None, size: None }
    }
    fn describe(&self) -> CameraInfo {
        let name = self.path.file_name().unwrap_or(self.path.as_os_str()).to_string_lossy().into_owned();
        CameraInfo { id: format!("file:{}", self.path.display()), name, kind: CameraKind::File }
    }
    fn load(p: &Path) -> Result<Frame> {
        let io = |e: std::io::Error| CameraError::Io(format!("cannot read '{}': {e}", p.display()));
        if std::fs::metadata(p).map_err(io)?.len() > MAX_FILE {
            return Err(CameraError::TooLarge(MAX_FILE as usize));
        }
        Frame::decode(&std::fs::read(p).map_err(io)?)
    }
    /// Pictures played by the open camera.
    pub fn files(&self) -> &[PathBuf] {
        &self.files
    }
}
impl CameraSource for FileCamera {
    fn list(&mut self) -> Result<Vec<CameraInfo>> {
        Ok(if self.path.exists() { vec![self.describe()] } else { vec![] })
    }
    fn open(&mut self, id: &str) -> Result<()> {
        let info = self.describe();
        if id != info.id || !self.path.exists() {
            return Err(CameraError::NoSuchCamera(id.into()));
        }
        let mut files = if self.path.is_dir() {
            let dir = std::fs::read_dir(&self.path).map_err(|e| CameraError::Io(format!("cannot list '{}': {e}", self.path.display())))?;
            dir.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.is_file() && image::ImageFormat::from_path(p).is_ok()).collect()
        } else {
            vec![self.path.clone()]
        };
        files.sort();
        let Some(first) = files.first() else {
            return Err(CameraError::NotFound(format!("'{}' contains no pictures", self.path.display())));
        };
        self.size = Some(Self::load(first)?.size());
        (self.files, self.next, self.open) = (files, 0, Some(info));
        Ok(())
    }
    fn close(&mut self) {
        (self.open, self.size) = (None, None);
    }
    fn info(&self) -> Option<&CameraInfo> {
        self.open.as_ref()
    }
    fn resolution(&self) -> Option<(u32, u32)> {
        self.size
    }
    fn grab(&mut self) -> Result<Frame> {
        if self.open.is_none() || self.files.is_empty() {
            return Err(CameraError::NotOpen);
        }
        let f = Self::load(&self.files[self.next % self.files.len()])?;
        self.next = (self.next + 1) % self.files.len();
        self.size = Some(f.size());
        Ok(f)
    }
}

/// Colour of a flat scene at a point in millimetres.
pub type Scene = Arc<dyn Fn(Point) -> [u8; 3] + Send + Sync>;

/// Dark calibration pattern on white, lower-left feature at `origin`.
pub fn pattern_scene(spec: PatternSpec, origin: Point) -> Scene {
    Arc::new(move |p| if spec.is_dark((p - origin).to_point()) { [25; 3] } else { [230; 3] })
}

/// Vertical eighths of the samples of a pixel; the horizontal ones simply count up. All rows and
/// columns differ, so even edges parallel to the pixel grid are smooth.
const SAMPLES: [u8; 8] = [3, 6, 1, 4, 7, 2, 5, 0];

/// SIMULATOR: renders a flat scene through a known lens. No hardware is involved.
#[derive(Clone)]
pub struct SyntheticCamera {
    info: CameraInfo,
    size: (u32, u32),
    pub scene: Scene,
    /// Shown where the camera looks past the scene plane.
    pub background: [u8; 3],
    pub pose: Pose,
    /// Peak brightness noise in grey levels, reproducible.
    pub noise: f64,
    seed: u64,
    open: bool,
    /// Ideal image points of [`SAMPLES`] places inside every pixel.
    rays: Arc<Vec<Option<Point>>>,
}
impl SyntheticCamera {
    pub fn new(name: &str, width: u32, height: u32, lens: Intrinsics, pose: Pose, scene: Scene) -> Result<Self> {
        if width == 0 || height == 0 || width as u64 * height as u64 > 20_000_000 || !lens.is_sane() {
            return Err(CameraError::Invalid("the simulated camera needs a valid lens and up to 20 megapixels".into()));
        }
        let rays = (0..height)
            .flat_map(|y| (0..width).map(move |x| (x as f64 - 0.4375, y as f64 - 0.4375)))
            .flat_map(|(x, y)| (0..8).map(move |k| Point::new(x + k as f64 / 8.0, y + SAMPLES[k] as f64 / 8.0)))
            .map(|p| lens.undistort(p))
            .collect();
        let info = CameraInfo { id: format!("simulator:{name}"), name: format!("SIMULATOR {name}"), kind: CameraKind::Simulator };
        Ok(Self { info, size: (width, height), scene, background: [90; 3], pose, noise: 0.0, seed: 1, open: false, rays: Arc::new(rays) })
    }
}
impl CameraSource for SyntheticCamera {
    fn list(&mut self) -> Result<Vec<CameraInfo>> {
        Ok(vec![self.info.clone()])
    }
    fn open(&mut self, id: &str) -> Result<()> {
        if id != self.info.id {
            return Err(CameraError::NoSuchCamera(id.into()));
        }
        self.open = true;
        Ok(())
    }
    fn close(&mut self) {
        self.open = false;
    }
    fn info(&self) -> Option<&CameraInfo> {
        self.open.then_some(&self.info)
    }
    fn resolution(&self) -> Option<(u32, u32)> {
        self.open.then_some(self.size)
    }
    fn grab(&mut self) -> Result<Frame> {
        if !self.open {
            return Err(CameraError::NotOpen);
        }
        let h = self.pose.homography();
        let inv = h.inverse().ok_or_else(|| CameraError::Invalid("the simulated camera lies in the scene plane".into()))?;
        let colour = |r: &Option<Point>| {
            let hit = r.map(|r| inv.apply(r)).filter(|p| p.is_finite());
            // Only points in front of the camera are seen.
            hit.filter(|p| self.pose.project(*p).is_some()).map_or(self.background, |p| (self.scene)(p))
        };
        let (w, h) = (self.size.0 as usize, self.size.1 as usize);
        let mut rgb = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 8;
                let c: [_; 8] = std::array::from_fn(|k| colour(&self.rays[i + k]));
                self.seed = self.seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                let n = ((self.seed >> 40) as f64 / (1u64 << 24) as f64 * 2.0 - 1.0) * self.noise;
                rgb.extend((0..3).map(|k| (c.iter().map(|c| c[k] as f64).sum::<f64>() / 8.0 + n).round().clamp(0.0, 255.0) as u8));
            }
        }
        Frame::new(self.size.0, self.size.1, rgb)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn folder_plays_in_order() {
        let dir = tempfile::tempdir().unwrap();
        for (n, c) in [("b.png", 2), ("a.png", 1), ("c.png", 3)] {
            std::fs::write(dir.path().join(n), Frame::filled(3, 2, [c; 3]).unwrap().encode_png().unwrap()).unwrap();
        }
        std::fs::write(dir.path().join("notes.txt"), "x").unwrap();
        let mut cam = FileCamera::new(dir.path());
        assert_eq!(cam.grab(), Err(CameraError::NotOpen));
        let id = cam.list().unwrap()[0].id.clone();
        assert!(cam.open("other").is_err());
        cam.open(&id).unwrap();
        assert_eq!(cam.resolution(), Some((3, 2)));
        let seen: Vec<u8> = (0..4).map(|_| cam.grab().unwrap().rgb[0]).collect();
        assert_eq!(seen, [1, 2, 3, 1]);
        assert!(FileCamera::new(dir.path().join("none")).list().unwrap().is_empty());
        std::fs::write(dir.path().join("a.png"), "broken").unwrap();
        assert!(matches!(cam.open(&id), Err(CameraError::Decode(_))));
    }
    #[test]
    fn simulator_is_labelled_and_upright() {
        let scene: Scene = Arc::new(|p| if p.y > 0.0 { [200, 0, 0] } else { [0, 0, 200] });
        let mut c =
            SyntheticCamera::new("t", 40, 30, Intrinsics::ideal(40, 30, 40.0), Pose::looking_at(Point::ZERO, 100.0, 0.0, 0.0, 0.0), scene)
                .unwrap();
        let i = c.list().unwrap().remove(0);
        assert!(i.name.contains("SIMULATOR"));
        c.open(&i.id).unwrap();
        let f = c.grab().unwrap();
        assert_eq!((f.pixel(5, 2), f.pixel(5, 28)), ([200, 0, 0], [0, 0, 200]));
    }
}
