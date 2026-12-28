//! Jobs on the memory card of a Marlin board, with the documented commands M20 to M30 and M524.
//!
//! Writing works only after the board has confirmed that the file is open: until then every line would
//! be executed. Lines carry numbers and checksums, and nothing is started that this session did not
//! write completely, because Marlin cannot tell the content of a file.
use super::*;
use crate::transport::ControllerFile;

/// Marlin's command length including the line number and the checksum.
const MAX_COMMAND: usize = 95;
const PROGRESS_INTERVAL: Duration = Duration::from_secs(2);

#[derive(Debug, Clone)]
pub(super) struct Stored {
    sha256: String,
    /// Characters and number of the lines. Boards end them with one or two characters.
    text: usize,
    lines: usize,
}
impl Stored {
    fn fits(&self, size: usize) -> bool {
        size == self.text + self.lines || size == self.text + 2 * self.lines
    }
}
pub(super) struct Writing {
    name: String,
    lines: std::vec::IntoIter<String>,
    number: usize,
    file: Stored,
}
pub(super) enum Card {
    List { inside: bool, complete: bool, files: Vec<ControllerFile>, check: Option<String> },
    Open(Writing, bool),
    Write(Writing),
    Close(Writing, bool),
    Select { name: String, size: Option<usize> },
    Delete { name: String, done: bool },
}
impl Card {
    pub(super) fn transfer(&self) -> Option<(String, f64)> {
        match self {
            Card::Open(w, _) | Card::Write(w) | Card::Close(w, _) => Some((w.name.clone(), w.number as f64 / w.file.lines.max(1) as f64)),
            _ => None,
        }
    }
}
/// Marlin stores names in the old form with eight and three characters.
fn card_name(n: &str) -> Result<String, FileError> {
    let up = n.trim().to_ascii_uppercase();
    let (base, ext) = up.split_once('.').unwrap_or((&up, "GCO"));
    let ok = |s: &str, max: usize| {
        (1..=max).contains(&s.len()) && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '~')
    };
    if ok(base, 8) && ok(ext, 3) && ext.starts_with('G') { Ok(format!("{base}.{ext}")) } else { Err(FileError::Name(n.into())) }
}
/// Program line without the number and checksum of its own.
fn bare(l: String) -> String {
    match l.strip_prefix('N').and_then(|r| r.split_once(' ')) {
        Some((n, rest)) if n.parse::<u64>().is_ok() => rest.rsplit_once('*').map_or(rest, |x| x.0).trim().to_owned(),
        _ => l,
    }
}
fn numbered(n: usize, l: &str) -> String {
    let t = format!("N{n} {l}");
    let sum = t.bytes().fold(0, |a, b| a ^ b);
    format!("{t}*{sum}")
}
impl Engine {
    pub(super) fn card_command(&mut self, c: Command) -> Done {
        self.need(Capability::ControllerFiles, "files on the controller")?;
        match c {
            Command::ListFiles => {
                self.idle()?;
                self.begin(Activity::Files, "list files")?;
                self.card_list(None)
            }
            Command::Upload { name, job } => {
                self.idle()?;
                self.check_job(&job)?;
                let name = card_name(&name)?;
                let (mut lines, mut at) = (vec![], 0);
                while let Some((l, next)) = next_job_line(&job.payload, at) {
                    at = next;
                    let l = bare(l);
                    if l.to_ascii_uppercase().contains("M29") {
                        return Err(SessionError::Job("it contains M29, which would end the file early".into()));
                    }
                    if l.starts_with("M110") || l.is_empty() {
                        continue;
                    }
                    lines.push(l);
                    if numbered(lines.len(), &lines[lines.len() - 1]).len() > MAX_COMMAND {
                        return Err(SessionError::Job(format!("line {} is too long for the memory card", lines.len())));
                    }
                }
                let file = Stored { sha256: job.sha256.clone(), text: lines.iter().map(String::len).sum(), lines: lines.len() };
                // Whatever had this name is about to be replaced.
                self.stored.remove(&name);
                self.begin(Activity::Files, format!("write file {name}"))?;
                self.queue(numbered(0, "M110 N0"), Kind::Command)?;
                self.queue(format!("M28 {name}"), Kind::Command)?;
                self.card = Some(Card::Open(Writing { name, lines: lines.into_iter(), number: 0, file }, false));
                Ok(())
            }
            Command::RunFile { name, job, token } => {
                self.redeem(&job, &token)?;
                if self.stored.get(&name).is_none_or(|s| s.sha256 != job.sha256) {
                    return Err(SessionError::Job(
                        "the file on the controller was not written from this job in this session; upload it again".into(),
                    ));
                }
                self.begin(Activity::Files, format!("select file {name} for {} plan {}", job.sha256, job.plan_hash))?;
                self.queue(format!("M23 {name}"), Kind::Command)?;
                self.card = Some(Card::Select { name, size: None });
                Ok(())
            }
            Command::DeleteFile(name) => {
                self.idle()?;
                let name = card_name(&name)?;
                self.begin(Activity::Files, format!("delete file {name}"))?;
                self.stored.remove(&name);
                self.queue(format!("M30 {name}"), Kind::Command)?;
                self.card = Some(Card::Delete { name, done: false });
                Ok(())
            }
            _ => Err(FileError::NoDownload.into()),
        }
    }
    fn card_list(&mut self, check: Option<String>) -> Done {
        self.queue("M20", Kind::Command)?;
        self.card = Some(Card::List { inside: false, complete: false, files: vec![], check });
        Ok(())
    }
    /// Next line of a file, one at a time so that a damaged one can never be followed by others.
    pub(super) fn feed_card(&mut self) {
        if !self.pending.is_empty() || !self.inflight.is_empty() || self.now() < self.deaf_until {
            return;
        }
        let Some(Card::Write(w)) = &mut self.card else { return };
        let text = match w.lines.next() {
            Some(l) => {
                w.number += 1;
                numbered(w.number, &l)
            }
            None => {
                if let Some(Card::Write(w)) = self.card.take() {
                    self.card = Some(Card::Close(w, false));
                }
                "M29".into()
            }
        };
        self.pending.push_back(Line { text, kind: Kind::Command, tries: 0 });
    }
    /// Lines to send ahead of the abort block.
    pub(super) fn card_abort(&mut self) -> Vec<String> {
        let mut v = vec![];
        if let Some(Card::Open(w, _) | Card::Write(w) | Card::Close(w, _)) = &self.card {
            let name = w.name.clone();
            // Otherwise the abort commands would be written to the file.
            v.push("M29".to_owned());
            self.warn(format!("the file {name} on the memory card is incomplete; delete it"));
        }
        if std::mem::take(&mut self.card_job) {
            // Stop the motion, stop reading the card, then stop what was read in between.
            v.extend(["M410".to_owned(), "M524".into()]);
        }
        v
    }
    fn card_failed(&mut self, why: String) {
        self.pending.clear();
        self.inflight.clear();
        self.deaf_until = self.now() + Duration::from_secs(1);
        let v = self.card_abort();
        self.card = None;
        self.set_activity(None);
        self.warn(why);
        if !v.is_empty()
            && let Err(e) = self.transport.write((v.join("\n") + "\n").as_bytes())
        {
            self.lose(&e.to_string(), true);
        }
    }
    /// Handles messages about the card. Returns true if nothing else should look at the line.
    pub(super) fn card_line(&mut self, l: &str) -> bool {
        if self.card_job {
            return self.card_progress(l);
        }
        let known = |name: &str, size: Option<usize>, stored: &BTreeMap<String, Stored>| {
            stored.get(name).filter(|s| size.is_some_and(|n| s.fits(n))).map(|s| s.sha256.clone())
        };
        let answer = |prefix: &str, name: &str| {
            l.strip_prefix(prefix)
                .is_some_and(|r| r.trim_start_matches([':', ' ']).split_whitespace().next().is_some_and(|n| n.eq_ignore_ascii_case(name)))
        };
        match &mut self.card {
            None => return false,
            Some(Card::List { inside, complete, files, .. }) => {
                if l.starts_with("Begin file list") {
                    *inside = true;
                } else if l.starts_with("End file list") {
                    (*inside, *complete) = (false, true);
                } else if *inside && !l.starts_with("echo:") {
                    let mut w = l.split_whitespace();
                    if let Some(name) = w.next() {
                        let size = w.next().and_then(|s| s.parse().ok());
                        files.push(ControllerFile { name: name.into(), size, sha256: known(name, size, &self.stored) });
                    }
                    return true;
                }
            }
            Some(Card::Open(w, open)) => *open |= answer("Writing to file", &w.name),
            Some(Card::Close(_, saved)) => *saved |= l.starts_with("Done saving file"),
            Some(Card::Select { name, size }) => {
                if answer("File opened", name) {
                    *size = l.rsplit_once("Size:").and_then(|x| x.1.trim().parse().ok());
                }
            }
            Some(Card::Delete { name, done }) => *done |= answer("File deleted", name),
            Some(Card::Write(_)) => {}
        }
        if l.starts_with("Error:") || l.starts_with("Resend:") {
            self.emit(Event::Response(l.into()));
            self.card_failed(format!("the controller reports: {l}"));
            return true;
        }
        false
    }
    fn card_progress(&mut self, l: &str) -> bool {
        let Some(j) = &mut self.job else { return false };
        if let Some((a, b)) = l.strip_prefix("SD printing byte ").and_then(|r| r.split_once('/'))
            && let (Ok(a), Ok(b)) = (a.trim().parse::<f64>(), b.trim().parse::<f64>())
        {
            self.not_running = 0;
            j.progress.fraction = (a / b.max(1.0)).clamp(0.0, 1.0);
            j.progress.elapsed = self.clock.elapsed().saturating_sub(j.started);
            let p = j.progress.clone();
            self.emit(Event::Progress(p));
            return true;
        }
        if l.starts_with("Done printing file") {
            j.file_end = true;
            self.card_job = false;
            self.settle = Settle::default();
        } else if l.starts_with("Not SD printing") {
            self.not_running += 1;
            if self.not_running >= 3 {
                self.failed("the controller stopped reading the memory card without reporting the end of the file");
            }
        }
        false
    }
    pub(super) fn ask_card_progress(&mut self) {
        if self.now().saturating_sub(self.last_status) >= PROGRESS_INTERVAL {
            self.last_status = self.now();
            self.pending.push_back(Line { text: "M27".into(), kind: Kind::Query, tries: 0 });
        }
    }
    /// The controller finished the last command of the current step.
    pub(super) fn card_acknowledged(&mut self) {
        if !self.pending.is_empty() || !self.inflight.is_empty() {
            return;
        }
        let done = |e: &mut Self| {
            e.card = None;
            e.set_activity(None);
        };
        match self.card.take() {
            Some(Card::List { complete: true, files, check, .. }) => {
                if let Some(name) = check {
                    let right = files.iter().find(|f| f.name == name).is_some_and(|f| match (f.size, self.stored.get(&name)) {
                        (Some(n), Some(s)) => s.fits(n),
                        _ => true,
                    });
                    if right {
                        self.note(AuditKind::Job, format!("uploaded {name}"));
                    } else {
                        self.stored.remove(&name);
                        self.warn(format!("the file {name} on the memory card is not complete; delete it and upload it again"));
                    }
                }
                done(self);
                self.emit(Event::Files(files));
            }
            Some(Card::List { .. }) => self.card_failed("the controller did not list its files; is a memory card inserted?".into()),
            Some(Card::Open(w, true)) => self.card = Some(Card::Write(w)),
            Some(Card::Open(w, false)) => {
                self.card_failed(format!("the controller did not open the file {}; is a memory card inserted?", w.name));
            }
            Some(Card::Close(w, true)) => {
                self.stored.insert(w.name.clone(), w.file);
                if self.card_list(Some(w.name)).is_err() {
                    done(self);
                }
            }
            Some(Card::Close(w, false)) => self.card_failed(format!("the controller did not confirm that it saved {}", w.name)),
            Some(Card::Select { name, size }) => {
                if size.is_none_or(|n| self.stored.get(&name).is_none_or(|s| !s.fits(n))) {
                    return self.card_failed(format!("the file {name} on the memory card is missing or was changed; upload it again"));
                }
                done(self);
                self.note(AuditKind::Job, format!("started file {name}"));
                self.begin_job(vec![], true);
                (self.card_job, self.not_running, self.last_status) = (true, 0, self.now());
                self.pending.push_back(Line { text: "M24".into(), kind: Kind::Command, tries: 0 });
            }
            Some(Card::Delete { name, done: ok }) => {
                if !ok {
                    return self.card_failed(format!("the controller could not delete {name}"));
                }
                self.note(AuditKind::Command, format!("deleted file {name}"));
                if self.card_list(None).is_err() {
                    done(self);
                }
            }
            c @ Some(Card::Write(_)) => self.card = c,
            None => {}
        }
    }
}
