//! Row-parallel helper. Each block only depends on its index, so results do not depend on scheduling.
use crate::{RasterError, Result};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, mpsc};
use std::time::Duration;

/// Maps the 0..=1 range of one stage into the caller's overall progress.
pub(crate) struct Progress<'a> {
    f: &'a mut dyn FnMut(f64) -> bool,
    lo: f64,
    hi: f64,
}
impl<'a> Progress<'a> {
    pub fn new(f: &'a mut dyn FnMut(f64) -> bool) -> Self {
        Self { f, lo: 0.0, hi: 1.0 }
    }
    pub fn stage(&mut self, lo: f64, hi: f64) -> Progress<'_> {
        let d = self.hi - self.lo;
        Progress { lo: self.lo + d * lo, hi: self.lo + d * hi, f: &mut *self.f }
    }
    pub fn tick(&mut self, t: f64) -> Result<()> {
        if (self.f)(self.lo + (self.hi - self.lo) * t.clamp(0.0, 1.0)) { Ok(()) } else { Err(RasterError::Cancelled) }
    }
}

/// Runs `f(first_row, rows, cancelled)` over blocks of `block` rows of `row_len` items.
pub(crate) fn par_rows<T: Send>(
    data: &mut [T],
    row_len: usize,
    block: usize,
    p: &mut Progress<'_>,
    f: impl Fn(usize, &mut [T], &AtomicBool) + Sync,
) -> Result<()> {
    let (row_len, block) = (row_len.max(1), block.max(1));
    let total = data.len().div_ceil(row_len * block);
    let small = row_len > 1 && data.len() < 8192;
    let workers = if small { 1 } else { std::thread::available_parallelism().map_or(1, |n| n.get()).min(total) };
    let cancel = AtomicBool::new(false);
    p.tick(0.0)?;
    if workers <= 1 {
        for (i, c) in data.chunks_mut(row_len * block).enumerate() {
            f(i * block, c, &cancel);
            p.tick((i + 1) as f64 / total as f64)?;
        }
        return Ok(());
    }
    let queue = Mutex::new(data.chunks_mut(row_len * block).enumerate());
    let (tx, rx) = mpsc::channel();
    let mut result = Ok(());
    std::thread::scope(|s| {
        let (queue, cancel, f) = (&queue, &cancel, &f);
        for _ in 0..workers {
            let tx = tx.clone();
            s.spawn(move || {
                while !cancel.load(Ordering::Relaxed) {
                    let next = queue.lock().unwrap_or_else(|e| e.into_inner()).next();
                    let Some((i, c)) = next else { break };
                    f(i * block, c, cancel);
                    if tx.send(()).is_err() {
                        break;
                    }
                }
            });
        }
        drop(tx);
        let mut done = 0usize;
        loop {
            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(()) => done += 1,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
            if result.is_ok() {
                result = p.tick(done as f64 / total as f64);
                if result.is_err() {
                    cancel.store(true, Ordering::Relaxed);
                }
            }
        }
    });
    result
}
