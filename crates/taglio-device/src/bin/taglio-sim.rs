//! Headless simulator: `run` executes a G-code file, `serve` acts as a controller on a TCP port.
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;
use taglio_device::SIMULATOR_LABEL;
use taglio_device::clock::VirtualClock;
use taglio_device::sim::{FaultPlan, SimConfig, SimDialect, Simulator, run_program, serve};

const USAGE: &str = "usage:
  taglio-sim run FILE [options] [--trace OUT.json] [--log OUT.txt]
  taglio-sim serve --tcp ADDRESS:PORT [options]
options:
  --dialect grbl|marlin|smoothie|generic   (grbl)
  --fault disconnect:N|alarm:N|drop-ok:N|malformed:N|error:N   at received line N, repeatable
  --size WIDTHxHEIGHT                      machine area in mm (400x400)
  --scale S                                S value for full power (1000)
  --buffer BYTES                           receive buffer (127)";

struct Args {
    config: SimConfig,
    faults: FaultPlan,
    file: Option<String>,
    tcp: Option<String>,
    trace: Option<String>,
    log: Option<String>,
}
fn parse(mut it: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut a = Args { config: SimConfig::default(), faults: FaultPlan::default(), file: None, tcp: None, trace: None, log: None };
    while let Some(k) = it.next() {
        if !k.starts_with("--") {
            if a.file.replace(k).is_some() {
                return Err("only one file can be given".into());
            }
            continue;
        }
        let v = it.next().ok_or_else(|| format!("{k} needs a value"))?;
        let bad = || format!("'{v}' is not valid for {k}");
        match k.as_str() {
            "--trace" => a.trace = Some(v),
            "--log" => a.log = Some(v),
            "--tcp" => a.tcp = Some(v),
            "--dialect" => {
                a.config.dialect = match v.as_str() {
                    "grbl" => SimDialect::Grbl,
                    "marlin" => SimDialect::Marlin,
                    "smoothie" => SimDialect::Smoothie,
                    "generic" => SimDialect::Generic,
                    _ => return Err(bad()),
                };
                a.config.dwell_ms = matches!(a.config.dialect, SimDialect::Marlin | SimDialect::Smoothie);
                a.config.max_line = if a.config.dialect == SimDialect::Grbl { 79 } else { 255 };
            }
            "--size" => {
                let (w, h) = v
                    .split_once('x')
                    .and_then(|(w, h)| Some((w.parse::<f64>().ok()?, h.parse::<f64>().ok()?)))
                    .filter(|(w, h)| *w > 0.0 && *h > 0.0)
                    .ok_or_else(bad)?;
                (a.config.area.x1, a.config.area.y1) = (w, h);
            }
            "--scale" => a.config.power_scale = v.parse().ok().filter(|s: &f64| s.is_finite() && *s > 0.0).ok_or_else(bad)?,
            "--buffer" => a.config.buffer_size = v.parse().ok().filter(|b| *b >= 16).ok_or_else(bad)?,
            "--fault" => {
                let (kind, n) =
                    v.split_once(':').and_then(|(k, n)| Some((k, n.parse::<u64>().ok().filter(|n| *n > 0)?))).ok_or_else(bad)?;
                let slot = match kind {
                    "disconnect" => &mut a.faults.disconnect_after,
                    "alarm" => &mut a.faults.alarm_at,
                    "drop-ok" => &mut a.faults.drop_ok_at,
                    "malformed" => &mut a.faults.malformed_at,
                    "error" => &mut a.faults.error_at,
                    _ => return Err(bad()),
                };
                *slot = Some(n);
            }
            _ => return Err(format!("unknown option {k}")),
        }
    }
    Ok(a)
}
fn run(a: Args) -> Result<bool, String> {
    let file = a.file.ok_or("no file was given")?;
    let program = std::fs::read_to_string(&file).map_err(|e| format!("cannot read {file}: {e}"))?;
    let clock = VirtualClock::new();
    let mut sim = Simulator::new_virtual(a.config, a.faults, clock.clone());
    let mut problems = match run_program(&mut sim, &program) {
        Ok(p) => p,
        Err(e) => vec![e.to_string()],
    };
    problems.extend(sim.problems());
    if let Some(p) = a.trace {
        std::fs::write(&p, sim.trace_json()).map_err(|e| format!("cannot write {p}: {e}"))?;
    }
    if let Some(p) = a.log {
        std::fs::write(&p, sim.log()).map_err(|e| format!("cannot write {p}: {e}"))?;
    }
    let t = sim.trace();
    let burned: f64 = t.iter().filter(|m| m.power > 0.0).map(|m| m.from.distance(m.to)).fold(0.0, |a, b| a + b);
    println!(
        "{SIMULATOR_LABEL}: {} lines, {} moves, {burned:.1} mm with the beam on, {:.1} s without acceleration",
        sim.lines_received(),
        t.len(),
        taglio_device::clock::Clock::elapsed(&clock).as_secs_f64()
    );
    for p in &problems {
        println!("{SIMULATOR_LABEL}: {p}");
    }
    Ok(problems.is_empty())
}
fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let command = args.next();
    let r = match command.as_deref() {
        Some("run") => parse(args).and_then(run),
        Some("serve") => parse(args).and_then(|a| {
            let address = a.tcp.ok_or("serve needs --tcp ADDRESS:PORT")?;
            let l = std::net::TcpListener::bind(&address).map_err(|e| format!("cannot listen on {address}: {e}"))?;
            println!("{SIMULATOR_LABEL}: listening on {}", l.local_addr().map_or(address, |a| a.to_string()));
            serve(l, Simulator::new_real_time(a.config, a.faults), &AtomicBool::new(false)).map(|_| true).map_err(|e| e.to_string())
        }),
        _ => Err(USAGE.into()),
    };
    match r {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(2)
        }
    }
}
