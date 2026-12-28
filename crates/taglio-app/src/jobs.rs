//! Background work with progress and cancellation. Results are applied on the UI thread.
use crate::app::App;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};

type Apply = Box<dyn FnOnce(&mut App) + Send>;
pub struct Job {
    pub title: String,
    pub kind: &'static str,
    state: Arc<Mutex<(String, f64)>>,
    cancel: Arc<AtomicBool>,
    rx: Receiver<Apply>,
}
#[derive(Clone)]
pub struct Reporter {
    state: Arc<Mutex<(String, f64)>>,
    cancel: Arc<AtomicBool>,
    ctx: eframe::egui::Context,
}
impl Reporter {
    /// Report progress; false means the user asked to cancel.
    pub fn tick(&self, stage: &str, f: f64) -> bool {
        if let Ok(mut s) = self.state.lock() {
            if s.0 != stage {
                s.0 = stage.into();
            }
            if (s.1 - f).abs() > 0.005 {
                s.1 = f;
                self.ctx.request_repaint();
            }
        }
        !self.cancel.load(Ordering::Relaxed)
    }
}
impl Job {
    /// Run `f` on a thread. It returns a closure applying the result to the application.
    pub fn spawn(
        ctx: &eframe::egui::Context,
        title: &str,
        kind: &'static str,
        f: impl FnOnce(&Reporter) -> Apply + Send + 'static,
    ) -> Self {
        let state = Arc::new(Mutex::new((String::new(), 0.0)));
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = channel();
        let r = Reporter { state: state.clone(), cancel: cancel.clone(), ctx: ctx.clone() };
        let name = title.to_owned();
        std::thread::spawn(move || {
            let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(&r)));
            let apply = out.unwrap_or_else(|_| {
                Box::new(move |a: &mut App| a.error(format!("{name} failed because of an internal error; nothing was changed")))
            });
            let _ = tx.send(apply);
            r.ctx.request_repaint();
        });
        Self { title: title.into(), kind, state, cancel, rx }
    }
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
    pub fn cancelling(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
    pub fn progress(&self) -> (String, f64) {
        self.state.lock().map(|s| s.clone()).unwrap_or_default()
    }
    pub fn poll(&self) -> Option<Apply> {
        self.rx.try_recv().ok()
    }
}
