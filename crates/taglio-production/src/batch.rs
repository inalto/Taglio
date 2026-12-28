//! Repeat marking: a persistable state machine that never skips or repeats a serial number on
//! its own.
//!
//! Protocol for the caller, on every event:
//! 1. call [`BatchRunner::handle`],
//! 2. store the runner ([`BatchRunner::to_json`]) durably,
//! 3. only then carry out the returned actions.
//!
//! Before an item starts, an *intent* is in the journal; after its confirmed completion a
//! *commit*. If the program dies in between, nobody knows whether the part was marked, so
//! [`BatchRunner::recover`] stops with a question to the operator:
//!
//! * `Retry` marks the same serial number again (the part was not marked, or was replaced),
//! * `Skip` gives the number up: it is recorded as skipped and never used again,
//! * `Abort` ends the run.
//!
//! The counter advances only through a commit or an explicit `Skip`.
use crate::feeder::{FeedMove, Feeder, FeederLimits, validate};
use crate::{ProductionError, Result, from_json, invalid, to_json};
use serde::{Deserialize, Serialize};
use taglio_document::{FeederSettings, RepeatSettings, Trigger};

/// Completed entries beyond this number are removed from the journal.
const JOURNAL: usize = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BatchState {
    Idle,
    WaitingTrigger,
    Running,
    Feeding,
    Settling,
    Paused,
    Faulted,
    Cancelled,
    Done,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Decision {
    Retry,
    Skip,
    Abort,
}
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// Begin, or go on after a cancellation between two items.
    Start,
    Pause,
    Resume,
    Cancel,
    /// Anything that went wrong, with a message for the operator.
    Fault(String),
    /// The operator confirmed that the next part is in place.
    OperatorGo,
    /// Level of a controller input. Report changes and, if possible, also unchanged levels.
    Input {
        number: u8,
        high: bool,
    },
    /// The controller confirmed that the item is complete.
    ItemCompleted {
        index: u32,
    },
    FeedCompleted,
    WaitElapsed,
    Decide(Decision),
}
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// Mark one item. `serial_offset` is added to the start value of variable text.
    StartItem {
        index: u32,
        serial_offset: u32,
    },
    PauseItem,
    ResumeItem,
    /// Beam off and stop all motion now.
    Stop,
    /// `step` of `of` movements for this part.
    Feed {
        movement: FeedMove,
        step: u32,
        of: u32,
    },
    /// Report [`Event::WaitElapsed`] after this time.
    Wait {
        millis: f64,
    },
    /// Report levels of this input.
    WatchInput {
        number: u8,
    },
    PromptOperator(Prompt),
    /// Store the counter in the project. The value is absolute, so repeating it does no harm.
    WriteCounter {
        value: u32,
    },
    Finished {
        completed: u32,
        skipped: u32,
    },
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Prompt {
    /// Place part `index` (from 0), then confirm.
    LoadPart { index: u32 },
    /// Answer with [`Event::Decide`].
    Decide { message: String, options: Vec<Decision> },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Record {
    Intent { index: u32, serial: u32, attempt: u32 },
    Commit { index: u32, serial: u32 },
    Skip { index: u32, serial: u32 },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum Stage {
    Waiting,
    Item,
    Feeding { done: u32 },
    Settling,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
enum Phase {
    Idle,
    Active(Stage),
    Faulted { during: Stage, message: String },
    Cancelled { during: Option<Stage> },
    Done,
}
/// See the module documentation. File format version 1.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatchRunner {
    version: u32,
    repeat: RepeatSettings,
    feeder: FeederSettings,
    limits: FeederLimits,
    phase: Phase,
    paused: bool,
    /// The current stage was entered while paused and has not begun.
    deferred: bool,
    completed: u32,
    skipped: u32,
    attempt: u32,
    /// Last seen level of the trigger input; unknown at first, so a level that is already high
    /// does not count as an edge.
    input: Option<bool>,
    journal: Vec<Record>,
}

impl BatchRunner {
    pub fn new(repeat: &RepeatSettings, feeder: &FeederSettings, limits: FeederLimits) -> Result<Self> {
        let r = Self {
            version: 1,
            repeat: repeat.clone(),
            feeder: feeder.clone(),
            limits,
            phase: Phase::Idle,
            paused: false,
            deferred: false,
            completed: 0,
            skipped: 0,
            attempt: 0,
            input: None,
            journal: vec![],
        };
        r.check_settings()?;
        Ok(r)
    }
    fn check_settings(&self) -> Result<()> {
        if self.repeat.count == 0 {
            return invalid("the number of parts must be at least one");
        }
        if self.repeat.counter.checked_add(self.repeat.count).is_none() {
            return invalid("the counter would exceed its largest value");
        }
        if self.feeder.enabled {
            validate(&self.feeder, &self.limits)?;
        }
        Ok(())
    }
    pub fn state(&self) -> BatchState {
        match &self.phase {
            Phase::Idle => BatchState::Idle,
            Phase::Active(_) if self.paused => BatchState::Paused,
            Phase::Active(Stage::Waiting) => BatchState::WaitingTrigger,
            Phase::Active(Stage::Item) => BatchState::Running,
            Phase::Active(Stage::Feeding { .. }) => BatchState::Feeding,
            Phase::Active(Stage::Settling) => BatchState::Settling,
            Phase::Faulted { .. } => BatchState::Faulted,
            Phase::Cancelled { .. } => BatchState::Cancelled,
            Phase::Done => BatchState::Done,
        }
    }
    /// Index of the current or next item in this run.
    pub fn index(&self) -> u32 {
        self.completed + self.skipped
    }
    /// Counter value for the project: the number of serials used up so far.
    pub fn counter(&self) -> u32 {
        self.repeat.counter + self.index()
    }
    pub fn completed(&self) -> u32 {
        self.completed
    }
    pub fn skipped(&self) -> u32 {
        self.skipped
    }
    pub fn journal(&self) -> &[Record] {
        &self.journal
    }
    pub fn fault(&self) -> Option<&str> {
        if let Phase::Faulted { message, .. } = &self.phase { Some(message) } else { None }
    }
    /// The question the operator has to answer before anything can go on.
    pub fn pending_decision(&self) -> Option<Prompt> {
        let (during, message) = match &self.phase {
            Phase::Faulted { during, message } => (*during, message.clone()),
            Phase::Cancelled { during: Some(d @ Stage::Item) } => (*d, "The run was cancelled while a part was being marked.".into()),
            Phase::Cancelled { during: Some(d @ Stage::Feeding { .. }) } => {
                (*d, "The run was cancelled while the feeder was moving.".into())
            }
            _ => return None,
        };
        let (question, skip) = match during {
            Stage::Item => (
                format!(
                    " Part {} (serial offset {}) may be marked partly or completely. Retry marks the same number again, Skip gives the number up.",
                    self.index() + 1,
                    self.counter()
                ),
                true,
            ),
            Stage::Feeding { .. } => {
                (" The part may have moved. Retry feeds again, Skip continues as if the feeder had finished.".to_string(), true)
            }
            Stage::Settling | Stage::Waiting => (" Nothing is being marked. Retry continues.".to_string(), false),
        };
        let options = if skip { vec![Decision::Retry, Decision::Skip, Decision::Abort] } else { vec![Decision::Retry, Decision::Abort] };
        Some(Prompt::Decide { message: message + &question, options })
    }
    fn finished(&self) -> bool {
        self.index() >= self.repeat.count || self.repeat.stop_at.is_some_and(|s| self.counter() >= s)
    }
    fn record(&mut self, r: Record) {
        self.journal.push(r);
        if self.journal.len() > JOURNAL * 2 {
            self.journal.drain(..JOURNAL);
        }
    }
    fn begin_item(&mut self) -> Vec<Action> {
        self.attempt += 1;
        self.record(Record::Intent { index: self.index(), serial: self.counter(), attempt: self.attempt });
        self.phase = Phase::Active(Stage::Item);
        vec![Action::StartItem { index: self.index(), serial_offset: self.counter() }]
    }
    /// Go to a stage; its actions wait while the run is paused.
    fn enter(&mut self, s: Stage) -> Vec<Action> {
        self.phase = Phase::Active(s);
        self.deferred = self.paused;
        if self.paused {
            return vec![];
        }
        match s {
            Stage::Waiting => match self.repeat.trigger {
                Trigger::Immediate => self.begin_item(),
                Trigger::Operator => vec![Action::PromptOperator(Prompt::LoadPart { index: self.index() })],
                Trigger::Input(number) => vec![Action::WatchInput { number }],
            },
            Stage::Item => self.begin_item(),
            Stage::Feeding { done } => {
                let f = &self.feeder;
                vec![Action::Feed {
                    movement: FeedMove { axis: f.axis, distance: f.distance, speed: f.speed },
                    step: done + 1,
                    of: f.repeats,
                }]
            }
            Stage::Settling => vec![Action::Wait { millis: self.feeder.settle_ms }],
        }
    }
    /// The current serial is used up; store the counter and go on.
    fn next_item(&mut self) -> Vec<Action> {
        self.attempt = 0;
        let mut a = vec![Action::WriteCounter { value: self.counter() }];
        if self.finished() {
            self.phase = Phase::Done;
            (self.paused, self.deferred) = (false, false);
            a.push(Action::Finished { completed: self.completed, skipped: self.skipped });
        } else {
            let next = if self.feeder.enabled { Stage::Feeding { done: 0 } } else { Stage::Waiting };
            a.extend(self.enter(next));
        }
        a
    }
    fn fed(&mut self, done: u32) -> Vec<Action> {
        let next = if done + 1 < self.feeder.repeats {
            Stage::Feeding { done: done + 1 }
        } else if self.feeder.settle_ms > 0.0 {
            Stage::Settling
        } else {
            Stage::Waiting
        };
        self.enter(next)
    }
    /// Process one event. An error means that the event does not fit the state; nothing has
    /// changed then.
    pub fn handle(&mut self, e: Event) -> Result<Vec<Action>> {
        let refuse = |s: &Self| Err(ProductionError::Rejected(format!("this is not possible while the run is {:?}", s.state())));
        let running = self.phase == Phase::Active(Stage::Item);
        match (e, self.phase.clone()) {
            (Event::Start, Phase::Idle) => {
                if self.finished() {
                    self.phase = Phase::Done;
                    return Ok(vec![Action::Finished { completed: 0, skipped: 0 }]);
                }
                Ok(self.enter(Stage::Waiting))
            }
            (Event::Start, Phase::Cancelled { during: Some(s @ (Stage::Waiting | Stage::Settling)) }) => Ok(self.enter(s)),
            (Event::Start, Phase::Cancelled { during: Some(_) }) => {
                Err(ProductionError::Rejected("decide first what happens with the interrupted part: retry, skip or abort".into()))
            }
            (Event::Pause, Phase::Active(_)) if !self.paused => {
                self.paused = true;
                Ok(if running { vec![Action::PauseItem] } else { vec![] })
            }
            (Event::Resume, Phase::Active(s)) if self.paused => {
                self.paused = false;
                if self.deferred {
                    return Ok(self.enter(s));
                }
                Ok(if running { vec![Action::ResumeItem] } else { vec![] })
            }
            (Event::Cancel, Phase::Active(s)) => {
                self.phase = Phase::Cancelled { during: Some(s) };
                (self.paused, self.deferred) = (false, false);
                Ok(vec![Action::Stop])
            }
            (Event::Cancel, Phase::Faulted { during, .. }) => {
                self.phase = Phase::Cancelled { during: Some(during) };
                Ok(vec![Action::Stop])
            }
            (Event::Fault(message), Phase::Active(during)) => {
                self.phase = Phase::Faulted { during, message };
                (self.paused, self.deferred) = (false, false);
                let mut a = vec![Action::Stop];
                a.extend(self.pending_decision().map(Action::PromptOperator));
                Ok(a)
            }
            (Event::OperatorGo, Phase::Active(Stage::Waiting)) if !self.paused && self.repeat.trigger == Trigger::Operator => {
                Ok(self.begin_item())
            }
            (Event::Input { number, high }, phase) => {
                if self.repeat.trigger != Trigger::Input(number) {
                    return Ok(vec![]);
                }
                // Edges at other times are ignored: the part was not ready.
                let edge = self.input.replace(high) == Some(false) && high;
                Ok(if edge && phase == Phase::Active(Stage::Waiting) && !self.paused { self.begin_item() } else { vec![] })
            }
            (Event::ItemCompleted { index }, Phase::Active(Stage::Item)) => {
                if index != self.index() {
                    return Err(ProductionError::Rejected(format!(
                        "completion of part {} was reported, but part {} is being marked",
                        u64::from(index) + 1,
                        self.index() + 1
                    )));
                }
                self.record(Record::Commit { index, serial: self.counter() });
                self.completed += 1;
                Ok(self.next_item())
            }
            (Event::FeedCompleted, Phase::Active(Stage::Feeding { done })) if !self.deferred => Ok(self.fed(done)),
            (Event::WaitElapsed, Phase::Active(Stage::Settling)) if !self.deferred => Ok(self.enter(Stage::Waiting)),
            (Event::Decide(d), Phase::Faulted { during, .. } | Phase::Cancelled { during: Some(during) }) => match (d, during) {
                (Decision::Abort, _) => {
                    self.phase = Phase::Cancelled { during: None };
                    Ok(vec![Action::Stop, Action::Finished { completed: self.completed, skipped: self.skipped }])
                }
                (Decision::Retry, s) => Ok(self.enter(s)),
                (Decision::Skip, Stage::Item) => {
                    self.record(Record::Skip { index: self.index(), serial: self.counter() });
                    self.skipped += 1;
                    Ok(self.next_item())
                }
                (Decision::Skip, Stage::Feeding { done }) => Ok(self.fed(done)),
                (Decision::Skip, _) => {
                    Err(ProductionError::Rejected("nothing is being marked, so there is nothing to skip; choose retry or abort".into()))
                }
            },
            _ => refuse(self),
        }
    }
    pub fn to_json(&self) -> Result<String> {
        to_json(self)
    }
    /// Load a stored run after a restart. Never starts anything: the result is paused, faulted
    /// with a question, or at rest. The actions repeat the last counter value and the question.
    pub fn recover(json: &str) -> Result<(Self, Vec<Action>)> {
        let mut r: Self = from_json(json)?;
        r.check_settings()?;
        r.verify()?;
        r.input = None;
        match r.phase.clone() {
            Phase::Active(during @ (Stage::Item | Stage::Feeding { .. })) if !r.deferred => {
                r.phase = Phase::Faulted { during, message: "The program ended unexpectedly.".into() };
                r.paused = false;
            }
            Phase::Active(_) => (r.paused, r.deferred) = (true, true),
            _ => {}
        }
        let mut a = vec![Action::WriteCounter { value: r.counter() }];
        a.extend(r.pending_decision().map(Action::PromptOperator));
        Ok((r, a))
    }
    /// The journal, the counts and the phase must tell the same story.
    fn verify(&self) -> Result<()> {
        let used = self.completed.checked_add(self.skipped).filter(|n| *n <= self.repeat.count);
        let open = match &self.phase {
            Phase::Active(s) => Some(*s),
            Phase::Faulted { during, .. } => Some(*during),
            Phase::Cancelled { during } => *during,
            _ => None,
        };
        let story = match (self.journal.last(), used) {
            (_, None) => false,
            (None, Some(n)) => n == 0 && open != Some(Stage::Item),
            (Some(Record::Intent { index, serial, .. }), Some(n)) => {
                *index == n && *serial == self.counter() && (open == Some(Stage::Item) || self.phase == Phase::Cancelled { during: None })
            }
            (Some(Record::Commit { index, serial } | Record::Skip { index, serial }), Some(n)) => {
                index + 1 == n && serial.checked_add(1) == Some(self.counter()) && open != Some(Stage::Item)
            }
        };
        if story {
            Ok(())
        } else {
            Err(ProductionError::BadFile(
                "the stored run is inconsistent; check the last marked part and start a new run with the right counter".into(),
            ))
        }
    }
}

/// The machine as seen by [`drive`]. All calls block until the work is done.
pub trait Station {
    /// Mark one item and return after the controller has confirmed its completion.
    fn mark(&mut self, index: u32, serial_offset: u32) -> std::result::Result<(), String>;
    fn feeder(&mut self) -> Option<&mut dyn Feeder>;
    fn wait(&mut self, millis: f64);
    fn stop(&mut self);
    fn store_counter(&mut self, value: u32) -> std::result::Result<(), String>;
}
/// Process an event and everything that follows from it without a person, on a worker thread.
/// `persist` must store the runner durably; if it fails, nothing more is carried out. Returns the
/// actions that need the operator or the application.
pub fn drive(
    r: &mut BatchRunner,
    first: Event,
    station: &mut dyn Station,
    persist: &mut dyn FnMut(&BatchRunner) -> std::result::Result<(), String>,
) -> Result<Vec<Action>> {
    let mut left = vec![];
    let mut next = Some(first);
    while let Some(e) = next.take() {
        let actions = r.handle(e)?;
        persist(r).map_err(|m| ProductionError::Rejected(format!("the state of the run could not be saved, so it was stopped: {m}")))?;
        for a in actions {
            let result = match a {
                Action::StartItem { index, serial_offset } => {
                    station.mark(index, serial_offset).map(|_| Some(Event::ItemCompleted { index }))
                }
                Action::Feed { movement, .. } => match station.feeder() {
                    Some(f) => f.advance(&movement).map(|_| Some(Event::FeedCompleted)).map_err(|e| e.to_string()),
                    None => Err("no feeder is connected".into()),
                },
                Action::Wait { millis } => {
                    station.wait(millis);
                    Ok(Some(Event::WaitElapsed))
                }
                Action::WriteCounter { value } => {
                    station.store_counter(value).map(|_| None).map_err(|m| format!("the counter could not be saved: {m}"))
                }
                Action::Stop => {
                    station.stop();
                    Ok(None)
                }
                other => {
                    left.push(other);
                    Ok(None)
                }
            };
            match result {
                Ok(Some(e)) => next = Some(e),
                Ok(None) => {}
                Err(m) => {
                    // After the last item there is no run left that could be interrupted.
                    if r.state() == BatchState::Done {
                        return Err(ProductionError::Rejected(m));
                    }
                    next = Some(Event::Fault(m));
                    break;
                }
            }
        }
    }
    Ok(left)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feeder::{FeederError, SimulatedFeeder};
    use proptest::prelude::*;
    fn runner(count: u32, trigger: Trigger, feeder: bool) -> BatchRunner {
        let r = RepeatSettings { enabled: true, count, counter: 7, stop_at: None, trigger };
        BatchRunner::new(&r, &FeederSettings { enabled: feeder, repeats: 2, ..Default::default() }, FeederLimits::default()).unwrap()
    }
    fn starts(a: &[Action]) -> Vec<u32> {
        a.iter().filter_map(|a| if let Action::StartItem { serial_offset, .. } = a { Some(*serial_offset) } else { None }).collect()
    }
    #[test]
    fn plain_run() {
        let mut r = runner(2, Trigger::Immediate, false);
        assert_eq!(r.handle(Event::Start).unwrap(), [Action::StartItem { index: 0, serial_offset: 7 }]);
        assert_eq!(r.counter(), 7);
        assert!(r.handle(Event::ItemCompleted { index: 1 }).is_err());
        assert_eq!(
            r.handle(Event::ItemCompleted { index: 0 }).unwrap(),
            [Action::WriteCounter { value: 8 }, Action::StartItem { index: 1, serial_offset: 8 }]
        );
        // A repeated confirmation of the first item must not count twice.
        assert!(r.handle(Event::ItemCompleted { index: 0 }).is_err());
        assert_eq!(
            r.handle(Event::ItemCompleted { index: 1 }).unwrap(),
            [Action::WriteCounter { value: 9 }, Action::Finished { completed: 2, skipped: 0 }]
        );
        assert_eq!((r.state(), r.journal().len()), (BatchState::Done, 4));
        assert!(r.handle(Event::Start).is_err());
    }
    #[test]
    fn stop_at_and_limits() {
        let s = RepeatSettings { count: 10, counter: 7, stop_at: Some(9), ..Default::default() };
        let make = |s: &RepeatSettings| BatchRunner::new(s, &Default::default(), Default::default());
        let mut r = make(&s).unwrap();
        r.handle(Event::Start).unwrap();
        r.handle(Event::ItemCompleted { index: 0 }).unwrap();
        r.handle(Event::ItemCompleted { index: 1 }).unwrap();
        assert_eq!((r.state(), r.counter()), (BatchState::Done, 9));
        let mut r = make(&RepeatSettings { stop_at: Some(7), ..s.clone() }).unwrap();
        assert_eq!(r.handle(Event::Start).unwrap(), [Action::Finished { completed: 0, skipped: 0 }]);
        assert!(make(&RepeatSettings { count: 0, ..s.clone() }).is_err() && make(&RepeatSettings { counter: u32::MAX, ..s }).is_err());
    }
    #[test]
    fn input_edges() {
        let mut r = runner(3, Trigger::Input(2), false);
        assert_eq!(r.handle(Event::Start).unwrap(), [Action::WatchInput { number: 2 }]);
        let level = |r: &mut BatchRunner, number, high| starts(&r.handle(Event::Input { number, high }).unwrap());
        // Already high at the start: wait for a real edge.
        assert!(level(&mut r, 2, true).is_empty() && level(&mut r, 2, true).is_empty());
        assert!(level(&mut r, 2, false).is_empty() && level(&mut r, 1, true).is_empty());
        assert_eq!(level(&mut r, 2, true), [7]);
        // Bouncing while marking does nothing.
        assert!(level(&mut r, 2, false).is_empty() && level(&mut r, 2, true).is_empty());
        r.handle(Event::ItemCompleted { index: 0 }).unwrap();
        assert!(level(&mut r, 2, true).is_empty() && level(&mut r, 2, false).is_empty());
        assert_eq!(level(&mut r, 2, true), [8]);
        assert!(r.handle(Event::OperatorGo).is_err());
    }
    #[test]
    fn pause_defers_what_comes_next() {
        let mut r = runner(2, Trigger::Immediate, true);
        r.handle(Event::Start).unwrap();
        assert_eq!(r.handle(Event::Pause).unwrap(), [Action::PauseItem]);
        assert!(r.handle(Event::Pause).is_err());
        assert_eq!(r.state(), BatchState::Paused);
        // The item had finished before the pause took effect.
        assert_eq!(r.handle(Event::ItemCompleted { index: 0 }).unwrap(), [Action::WriteCounter { value: 8 }]);
        assert!(r.handle(Event::FeedCompleted).is_err());
        assert!(matches!(r.handle(Event::Resume).unwrap()[..], [Action::Feed { step: 1, of: 2, .. }]));
        assert!(matches!(r.handle(Event::FeedCompleted).unwrap()[..], [Action::Feed { step: 2, .. }]));
        assert_eq!(r.handle(Event::FeedCompleted).unwrap(), [Action::Wait { millis: 200.0 }]);
        assert_eq!(r.state(), BatchState::Settling);
        assert_eq!(starts(&r.handle(Event::WaitElapsed).unwrap()), [8]);
        // No feed after the last part.
        assert!(matches!(r.handle(Event::ItemCompleted { index: 1 }).unwrap()[1], Action::Finished { .. }));
    }
    #[test]
    fn interrupted_items_need_a_decision() {
        for how in [Event::Cancel, Event::Fault("lens dirty".into())] {
            let mut r = runner(3, Trigger::Immediate, false);
            r.handle(Event::Start).unwrap();
            assert_eq!(r.handle(how.clone()).unwrap()[0], Action::Stop);
            assert_eq!(r.counter(), 7);
            for e in [Event::Start, Event::Resume, Event::OperatorGo, Event::ItemCompleted { index: 0 }] {
                assert!(r.handle(e).is_err());
            }
            let Some(Prompt::Decide { options, .. }) = r.pending_decision() else { panic!() };
            assert_eq!(options.len(), 3);
            let mut retry = r.clone();
            assert_eq!(starts(&retry.handle(Event::Decide(Decision::Retry)).unwrap()), [7]);
            assert_eq!(retry.journal().last(), Some(&Record::Intent { index: 0, serial: 7, attempt: 2 }));
            let mut skip = r.clone();
            assert_eq!(starts(&skip.handle(Event::Decide(Decision::Skip)).unwrap()), [8]);
            assert_eq!((skip.skipped(), skip.completed(), skip.counter()), (1, 0, 8));
            r.handle(Event::Decide(Decision::Abort)).unwrap();
            assert_eq!((r.state(), r.counter()), (BatchState::Cancelled, 7));
            assert!(r.handle(Event::Start).is_err() && r.handle(Event::Decide(Decision::Retry)).is_err());
        }
        // Between items a cancelled run simply goes on.
        let mut r = runner(3, Trigger::Operator, false);
        r.handle(Event::Start).unwrap();
        r.handle(Event::Cancel).unwrap();
        assert!(r.pending_decision().is_none());
        r.handle(Event::Start).unwrap();
        assert_eq!(starts(&r.handle(Event::OperatorGo).unwrap()), [7]);
    }
    #[test]
    fn recovery() {
        let again = |r: &BatchRunner| BatchRunner::recover(&r.to_json().unwrap()).unwrap();
        let mut r = runner(3, Trigger::Immediate, true);
        assert_eq!(again(&r).0.state(), BatchState::Idle);
        r.handle(Event::Start).unwrap();
        let (mut q, a) = again(&r);
        assert_eq!((q.state(), &a[0]), (BatchState::Faulted, &Action::WriteCounter { value: 7 }));
        assert!(matches!(a[1], Action::PromptOperator(Prompt::Decide { .. })) && starts(&a).is_empty());
        assert_eq!(starts(&q.handle(Event::Decide(Decision::Retry)).unwrap()), [7]);
        r.handle(Event::ItemCompleted { index: 0 }).unwrap();
        // The feeder was moving: ask, too.
        let (mut q, _) = again(&r);
        assert_eq!((q.state(), q.counter()), (BatchState::Faulted, 8));
        assert!(matches!(q.handle(Event::Decide(Decision::Skip)).unwrap()[..], [Action::Feed { step: 2, .. }]));
        r.handle(Event::FeedCompleted).unwrap();
        r.handle(Event::FeedCompleted).unwrap();
        let (mut q, a) = again(&r);
        assert_eq!((q.state(), a.len()), (BatchState::Paused, 1));
        assert_eq!(q.handle(Event::Resume).unwrap(), [Action::Wait { millis: 200.0 }]);
        // Manipulated or mixed-up files are refused.
        let j = r.to_json().unwrap();
        for (a, b) in [
            ("\"completed\": 1", "\"completed\": 2"),
            ("\"serial\": 7", "\"serial\": 6"),
            ("\"version\": 1", "\"version\": 9"),
            ("\"count\": 3", "\"count\": 0"),
        ] {
            assert!(j.contains(a), "{a}");
            assert!(BatchRunner::recover(&j.replace(a, b)).is_err(), "{a}");
        }
        assert!(BatchRunner::recover("").is_err());
    }
    #[derive(Default)]
    struct Bench {
        feeder: SimulatedFeeder,
        marked: Vec<u32>,
        fail_at: Option<u32>,
        counter: u32,
        stops: u32,
    }
    impl Station for Bench {
        fn mark(&mut self, _: u32, serial: u32) -> std::result::Result<(), String> {
            if self.fail_at.take_if(|f| *f == serial).is_some() {
                return Err("door opened".into());
            }
            self.marked.push(serial);
            Ok(())
        }
        fn feeder(&mut self) -> Option<&mut dyn Feeder> {
            Some(&mut self.feeder)
        }
        fn wait(&mut self, _: f64) {}
        fn stop(&mut self) {
            self.stops += 1;
        }
        fn store_counter(&mut self, v: u32) -> std::result::Result<(), String> {
            self.counter = v;
            Ok(())
        }
    }
    #[test]
    fn whole_run_with_feeder_faults() {
        let mut b = Bench { fail_at: Some(9), ..Default::default() };
        b.feeder.faults.insert(1, FeederError::Jam);
        let mut r = runner(4, Trigger::Immediate, true);
        let mut saved = 0;
        let mut save = |_: &BatchRunner| {
            saved += 1;
            Ok(())
        };
        let a = drive(&mut r, Event::Start, &mut b, &mut save).unwrap();
        assert!(matches!(&a[..], [Action::PromptOperator(Prompt::Decide { message, .. })] if message.contains("jammed")));
        assert_eq!((r.state(), b.counter, b.stops), (BatchState::Faulted, 8, 1));
        let a = drive(&mut r, Event::Decide(Decision::Retry), &mut b, &mut save).unwrap();
        assert!(matches!(&a[..], [Action::PromptOperator(Prompt::Decide { message, .. })] if message.contains("door opened")));
        assert_eq!(
            drive(&mut r, Event::Decide(Decision::Retry), &mut b, &mut save).unwrap(),
            [Action::Finished { completed: 4, skipped: 0 }]
        );
        assert_eq!((b.marked, b.counter, b.feeder.moves), (vec![7, 8, 9, 10], 11, 6));
        assert!(saved > 10);
        // Without durable storage nothing is marked.
        let mut b = Bench::default();
        assert!(drive(&mut runner(2, Trigger::Immediate, false), Event::Start, &mut b, &mut |_| Err("disk full".into())).is_err());
        assert!(b.marked.is_empty());
    }
    proptest! {
        #![proptest_config(ProptestConfig { cases: 400, ..Default::default() })]
        /// Random events, confirmations that get lost and crashes at any point: a serial is
        /// marked again only after `Retry`, and the counter moves one by one.
        #[test]
        fn serials_are_never_skipped_or_duplicated(
            trigger in 0u8..3, feeder: bool, count in 1u32..6, stop in proptest::option::of(5u32..14),
            script in proptest::collection::vec(0u8..24, 1..120)
        ) {
            let trigger = [Trigger::Immediate, Trigger::Operator, Trigger::Input(1)][trigger as usize];
            let set = RepeatSettings { enabled: true, count, counter: 7, stop_at: stop, trigger };
            let mut r = BatchRunner::new(&set, &FeederSettings { enabled: feeder, repeats: 2, ..Default::default() }, Default::default()).unwrap();
            // Serials started, committed and given up as seen from outside.
            let (mut started, mut done, mut given_up): (Vec<u32>, Vec<u32>, Vec<u32>) = Default::default();
            let mut stored = 7;
            for s in script {
                let mut allowed = false;
                let before = r.clone();
                let item = before.state() == BatchState::Running || before.phase == Phase::Active(Stage::Item);
                let e = match s {
                    0 => Event::Start,
                    1 => Event::Pause,
                    2 | 3 => Event::Resume,
                    4 => Event::Cancel,
                    5 => Event::Fault("x".into()),
                    6 | 7 => Event::OperatorGo,
                    8 | 9 => Event::Input { number: 1, high: true },
                    10 | 11 => Event::Input { number: 1, high: false },
                    12..=15 => Event::ItemCompleted { index: before.index() },
                    16 => Event::ItemCompleted { index: before.index().wrapping_sub(1) },
                    17 | 18 => Event::FeedCompleted,
                    19 => Event::WaitElapsed,
                    20 => { allowed = true; Event::Decide(Decision::Retry) }
                    21 => Event::Decide(Decision::Skip),
                    22 => {
                        // The program dies and starts again from the stored state.
                        let (q, a) = BatchRunner::recover(&r.to_json().unwrap()).unwrap();
                        prop_assert!(starts(&a).is_empty() && q.counter() == r.counter());
                        r = q;
                        continue;
                    }
                    _ => Event::Start,
                };
                let skipping = e == Event::Decide(Decision::Skip);
                let Ok(actions) = r.handle(e) else {
                    prop_assert_eq!(&r, &before);
                    continue;
                };
                if r.completed() > before.completed() {
                    prop_assert!(item);
                    done.push(before.counter());
                }
                if r.skipped() > before.skipped() {
                    prop_assert!(skipping);
                    given_up.push(before.counter());
                }
                prop_assert!(r.counter() - before.counter() <= 1);
                for a in actions {
                    match a {
                        Action::StartItem { index, serial_offset: n } => {
                            prop_assert_eq!(n, 7 + index);
                            prop_assert!(!done.contains(&n) && !given_up.contains(&n));
                            prop_assert!(!started.contains(&n) || allowed, "marked {} again without a decision", n);
                            prop_assert!(stop.is_none_or(|s| n < s) && index < count);
                            started.push(n);
                        }
                        Action::WriteCounter { value } => { prop_assert!(value == stored + 1); stored = value; }
                        _ => {}
                    }
                }
                prop_assert_eq!(stored, r.counter());
            }
            // Together the committed and given-up serials form an unbroken series.
            let mut all = [done, given_up].concat();
            all.sort();
            prop_assert_eq!(all, (7..r.counter()).collect::<Vec<_>>());
        }
    }
}
