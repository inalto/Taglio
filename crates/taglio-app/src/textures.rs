//! Screen versions of images. They show the processed result, not the source pixels.
use eframe::egui::{self, TextureHandle, TextureId};
use std::collections::HashMap;
use std::result::Result;
use std::sync::mpsc::{Receiver, Sender, channel};
use taglio_document::*;

type Ready = (ShapeId, String, Result<taglio_raster::Preview, String>);
pub struct Textures {
    ready: HashMap<ShapeId, (String, Option<TextureHandle>)>,
    pending: HashMap<ShapeId, String>,
    pub errors: HashMap<ShapeId, String>,
    tx: Sender<Ready>,
    rx: Receiver<Ready>,
}
impl Default for Textures {
    fn default() -> Self {
        let (tx, rx) = channel();
        Self { ready: HashMap::new(), pending: HashMap::new(), errors: HashMap::new(), tx, rx }
    }
}
const SIDE: usize = 1400;
impl Textures {
    pub fn clear(&mut self) {
        *self = Self::default();
    }
    /// Current texture, possibly of the previous settings while a new one is prepared.
    pub fn get(&mut self, id: ShapeId, kind: &ShapeKind, p: &Project, ctx: &egui::Context) -> Option<TextureId> {
        while let Ok((id, key, r)) = self.rx.try_recv() {
            if self.pending.get(&id) == Some(&key) {
                self.pending.remove(&id);
            }
            match r {
                Ok(v) if v.width > 0 => {
                    let img = egui::ColorImage::from_rgba_unmultiplied([v.width, v.height], &v.rgba);
                    let t = ctx.load_texture(format!("img{key}"), img, egui::TextureOptions::LINEAR);
                    self.errors.remove(&id);
                    self.ready.insert(id, (key, Some(t)));
                }
                Ok(_) => {
                    self.ready.insert(id, (key, None));
                }
                Err(e) => {
                    self.errors.insert(id, e);
                    self.ready.insert(id, (key, None));
                }
            }
        }
        let (res, key) = match kind {
            ShapeKind::Bitmap(b) => {
                (b.image, content_hash(&(b.image, &b.settings, b.width, b.height, &p.resources.get(&b.image).map(|r| &r.sha256))))
            }
            ShapeKind::Model(m) => (m.source, content_hash(&(m, &p.resources.get(&m.source).map(|r| &r.sha256)))),
            _ => return None,
        };
        let bytes = p.resources.get(&res).filter(|r| !r.is_missing()).map(|r| r.bytes.clone());
        let current = self.ready.get(&id).is_some_and(|r| r.0 == key);
        if !current
            && self.pending.get(&id) != Some(&key)
            && let Some(bytes) = bytes
        {
            self.pending.insert(id, key.clone());
            let (tx, kind, ctx) = (self.tx.clone(), kind.clone(), ctx.clone());
            std::thread::spawn(move || {
                let size = |w: f64, h: f64| {
                    let k = SIDE as f64 / w.max(h).max(1e-6);
                    (((w * k) as usize).max(1), ((h * k) as usize).max(1))
                };
                let r = match &kind {
                    ShapeKind::Bitmap(b) => {
                        let (c, r) = size(b.width, b.height);
                        taglio_raster::render_bitmap(&bytes, &b.settings, b.width, b.height, c, r, &mut |_| true)
                    }
                    ShapeKind::Model(m) => {
                        let (c, r) = size(m.width, m.height);
                        taglio_raster::render_model(&bytes, m, c / 2, r / 2, &mut |_| true)
                    }
                    _ => return,
                };
                let _ = tx.send((id, key, r.map(|s| taglio_raster::preview_rgba(&s, SIDE, [40, 34, 30])).map_err(|e| e.to_string())));
                ctx.request_repaint();
            });
        }
        self.ready.get(&id).and_then(|r| r.1.as_ref()).map(TextureHandle::id)
    }
}
