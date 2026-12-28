//! The checks between "the user pressed Start" and the first byte of a job.
use super::{Activity, SessionSnapshot, State};
use crate::device_hash;
use crate::gcode::{JobOrigin, JobSnapshot};
use serde::Serialize;
use std::time::Duration;
use taglio_document::device::DeviceProfile;
use taglio_document::plan::{ControllerJob, ToolpathPlan};

/// Permission to start one job once. It cannot be cloned or built elsewhere, and it is void as soon as
/// anything about the session changes or after [`TOKEN_LIFETIME`].
#[derive(Debug)]
pub struct StartToken {
    pub(super) session: u64,
    pub(super) epoch: u64,
    pub(super) job: String,
    pub(super) issued: Duration,
}
pub const TOKEN_LIFETIME: Duration = Duration::from_secs(60);
/// A position older than this is not used for checks.
pub const POSITION_LIFETIME: Duration = Duration::from_secs(3);

pub struct StartRequest<'a> {
    pub job: &'a ControllerJob,
    pub plan: &'a ToolpathPlan,
    /// `Project::plan_hash` of the project as it is now.
    pub current_project_hash: &'a str,
    /// The device settings as they are now.
    pub device: &'a DeviceProfile,
    /// Taken just before with `Session::snapshot`.
    pub session: &'a SessionSnapshot,
    /// All required checklist items are ticked.
    pub checklist_done: bool,
}
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PreflightFailure {
    /// Stable machine-readable code.
    pub code: &'static str,
    pub message: String,
}
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[error("the job cannot start: {}", .0.iter().map(|f| f.message.as_str()).collect::<Vec<_>>().join("; "))]
pub struct PreflightError(pub Vec<PreflightFailure>);

/// Checks everything and hands out the token for `Session::start_job`. Call it only as the direct
/// result of the operator's confirmation.
pub fn confirm_start(r: &StartRequest) -> Result<StartToken, PreflightError> {
    let mut v = vec![];
    let mut fail = |bad: bool, code: &'static str, message: String| {
        if bad {
            v.push(PreflightFailure { code, message });
        }
    };
    let s = r.session;
    fail(s.state != State::Ready, "not_ready", format!("the machine is not ready ({:?})", s.state));
    fail(s.activity.is_some(), "busy", format!("the machine is busy ({:?})", s.activity.unwrap_or(Activity::Console)));
    fail(!r.checklist_done, "checklist", "the checklist is not complete".into());
    fail(r.plan.has_errors(), "plan_errors", "the plan has errors".into());
    fail(r.job.plan_hash != r.plan.plan_hash || r.job.plan_hash.is_empty(), "other_plan", "the output was made from another plan".into());
    fail(r.plan.project_hash != r.current_project_hash, "stale_plan", "the design changed after planning; plan again".into());
    let dh = device_hash(r.device);
    fail(r.job.device_hash != dh, "other_device", "the output was made for other device settings; plan again".into());
    fail(s.device_hash != dh, "session_device", "the connection uses other device settings; connect again".into());
    fail(crate::hex_sha256(&r.job.payload) != r.job.sha256 || r.job.payload.is_empty(), "damaged", "the output is damaged".into());
    match JobSnapshot::of(r.job) {
        Err(e) => fail(true, "damaged", e.to_string()),
        Ok(j) => {
            let origin = match j.origin {
                JobOrigin::Machine => {
                    fail(s.origin_shifted, "origin_shifted", "a user origin shifts the machine coordinates; clear it first".into());
                    None
                }
                JobOrigin::UserOrigin => {
                    fail(s.user_origin.is_none(), "no_origin", "no user origin is set".into());
                    s.user_origin
                }
                JobOrigin::CurrentPosition => {
                    let p = s.position.as_ref().filter(|p| p.is_fresh(s.taken, POSITION_LIFETIME));
                    fail(p.is_none(), "no_position", "the current laser position is not known".into());
                    p.map(|p| [p.machine[0], p.machine[1]])
                }
            };
            if let (Some(o), Some(b)) = (origin, j.bounds) {
                let m = r.device.machine_bounds();
                let e = 0.01;
                let out = b[0] + o[0] < m.x0 - e || b[1] + o[1] < m.y0 - e || b[2] + o[0] > m.x1 + e || b[3] + o[1] > m.y1 + e;
                fail(out, "out_of_bounds", "the job leaves the machine area from this origin".into());
            }
            if let Some(m) = &s.settings {
                let max = m.number(30);
                fail(
                    max.is_some_and(|x| (x - j.power_scale).abs() > 1e-6),
                    "power_scale",
                    format!("the controller uses {} for full power ($30), the device settings {}", max.unwrap_or(0.0), j.power_scale),
                );
                fail(m.number(32) == Some(0.0), "laser_mode_off", "laser mode ($32) is switched off in the controller".into());
            }
        }
    }
    if v.is_empty() {
        Ok(StartToken { session: s.session, epoch: s.epoch, job: r.job.sha256.clone(), issued: s.taken })
    } else {
        Err(PreflightError(v))
    }
}
