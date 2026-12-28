//! Devices, preferences, hotkeys, G-code profiles, backups, updates, bridge, support and help.
use crate::app::{App, Level, clock};
use crate::dialogs::{Dialog, show_buttons};
use crate::field::Num;
use crate::i18n::tr;
use crate::{commands, theme};
use eframe::egui::{self, RichText, Ui};
use std::collections::BTreeSet;
use taglio_device::adapters::{self, Discovered, PROFILE_OPTION, SupportLevel, TransportKind};
use taglio_device::gcode::{GcodeProfile, ProfileSet, Slot};
use taglio_document::device::{Capability, Connection, DeviceProfile, Macro, OriginCorner, TransferMode};
use taglio_document::geometry::units::{LengthUnit, SpeedUnit};
use taglio_library::bridge::{BridgeEvent, BridgeOptions, BridgeServer};
use taglio_library::bundles::{Bundle, Target};
use taglio_library::hotkeys::{Chord, Platform};
use taglio_library::i18n::I18n;
use taglio_library::materials::Resolution;
use taglio_library::prefs::{PreferenceBackups, Preferences, Section, Theme};
use taglio_library::support::{Identity, Redactor, SupportPreview, SystemInfo};
use taglio_library::updates::{self, UpdateStatus};

pub const LICENCES: &str = include_str!("../../../docs/licences.md");
const GUIDE_EN: &str = include_str!("../../../docs/user-guide.md");
const GUIDE_IT: &str = include_str!("../../../docs/guida-utente.md");
/// Hexadecimal Ed25519 key of whoever publishes updates; set when an official build is made.
const UPDATE_KEY: Option<&str> = option_env!("TAGLIO_UPDATE_KEY");

#[derive(Default)]
pub struct Draft {
    device: Option<DeviceProfile>,
    ports: Vec<Discovered>,
    query: String,
    password: String,
    pub capture: Option<String>,
    clash: Option<(String, Chord, Vec<String>)>,
    profile: Option<GcodeProfile>,
    profile_json: String,
    update: Option<Result<UpdateStatus, String>>,
    backups: Option<Vec<taglio_library::prefs::PreferenceBackup>>,
    bundle: Option<Bundle>,
}
// ----- language
fn system_language() -> Option<String> {
    let env =
        ["LC_ALL", "LC_MESSAGES", "LANG"].iter().find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty() && v != "C" && v != "POSIX"));
    env.or_else(sys_locale::get_locale)
}
pub fn install_language(p: &Preferences, dirs: &taglio_library::store::Dirs) {
    let mut i = I18n::new();
    // Problems in a user's own catalog must not stop the program; English is shown instead.
    let _ = i.load_dir(&dirs.translations());
    let want = p.general.language.clone().or_else(system_language).unwrap_or_else(|| "en".into());
    i.select(&want);
    crate::i18n::set_rtl(i.locale().rtl);
    if i.locale().code == "en" {
        crate::i18n::install(None);
    } else {
        crate::i18n::install(Some(Box::new(move |k| {
            let t = i.tr(k);
            (t != k).then(|| if i.locale().rtl { crate::i18n::visual(&t) } else { t.into_owned() })
        })));
    }
}
// ----- help
pub fn open_help(a: &mut App) {
    let it = a.prefs.general.language.clone().or_else(system_language).is_some_and(|l| l.to_lowercase().starts_with("it"));
    a.dialog = Some(Dialog::Doc(if it { GUIDE_IT } else { GUIDE_EN }));
}
/// Headings, lists, tables as text and paragraphs; enough for the bundled documents.
pub fn markdown(ui: &mut Ui, text: &str) {
    let mut par = String::new();
    let plain = |s: &str| s.replace("**", "").replace('`', "");
    let flush = |ui: &mut Ui, p: &mut String| {
        if !p.is_empty() {
            ui.label(plain(p));
            ui.add_space(6.0);
            p.clear();
        }
    };
    for l in text.lines() {
        let t = l.trim();
        if t.starts_with('#') {
            flush(ui, &mut par);
            let n = t.chars().take_while(|c| *c == '#').count();
            ui.label(RichText::new(plain(t.trim_start_matches('#').trim())).size([22.0, 18.0, 15.0][n.min(3) - 1]).strong());
        } else if let Some(b) = t.strip_prefix("- ") {
            flush(ui, &mut par);
            ui.label(format!("  •  {}", plain(b)));
        } else if t.starts_with('|') {
            flush(ui, &mut par);
            if !t.contains("---") {
                ui.label(plain(t.trim_matches('|')).split('|').map(str::trim).collect::<Vec<_>>().join("   ·   "));
            }
        } else if t.is_empty() {
            flush(ui, &mut par);
        } else {
            if !par.is_empty() {
                par.push(' ');
            }
            par.push_str(t);
        }
    }
    flush(ui, &mut par);
}
// ----- devices
pub fn add_simulator(a: &mut App) {
    let r = adapters::new_profile("simulator");
    if let Some(mut d) = a.report(r) {
        d.width = 400.0;
        d.height = 400.0;
        let id = d.id;
        let r = a.prefs.put_device(d);
        if a.report(r).is_some() {
            crate::machine::select_device(a, id);
        }
    }
}
fn connection_name(c: &Connection) -> TransportKind {
    match c {
        Connection::Offline => TransportKind::File,
        Connection::Simulator => TransportKind::Simulator,
        Connection::Serial { .. } => TransportKind::Serial,
        Connection::Tcp { .. } => TransportKind::Tcp,
        Connection::Udp { .. } => TransportKind::Udp,
        Connection::Http { .. } => TransportKind::Http,
    }
}
fn transport_text(t: TransportKind) -> std::borrow::Cow<'static, str> {
    match t {
        TransportKind::File => tr("conn-file", "Files only"),
        TransportKind::Simulator => "SIMULATOR".into(),
        TransportKind::Serial => tr("conn-serial", "USB / serial"),
        TransportKind::Tcp => tr("conn-tcp", "Network (TCP)"),
        TransportKind::Udp => tr("conn-udp", "Network (UDP)"),
        TransportKind::Http => tr("conn-http", "Network (HTTP)"),
    }
}
fn new_connection(t: TransportKind, port: Option<String>) -> Connection {
    match t {
        TransportKind::File => Connection::Offline,
        TransportKind::Simulator => Connection::Simulator,
        TransportKind::Serial => Connection::Serial { port: port.unwrap_or_default(), baud: 115_200, dtr: true, flow_control: false },
        TransportKind::Tcp => Connection::Tcp { host: String::new(), port: 23 },
        TransportKind::Udp => Connection::Udp { host: String::new(), port: 8000, local_port: 8001 },
        TransportKind::Http => Connection::Http { url: "http://".into() },
    }
}
pub fn devices(a: &mut App, ui: &mut Ui) -> bool {
    ui.label(RichText::new(tr("devices-title", "Devices")).size(18.0).strong());
    let mut keep = true;
    let locked = a.machine.connected();
    if locked {
        ui.colored_label(theme::WARN, tr("device-locked", "Disconnect to choose another device"));
    }
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.set_width(230.0);
            for d in a.prefs.devices.clone() {
                let on = a.panel.settings.device.as_ref().is_some_and(|x| x.id == d.id);
                let mark = if a.prefs.selected_device == Some(d.id) { "● " } else { "" };
                if ui.selectable_label(on, format!("{mark}{}", d.name)).clicked() {
                    a.panel.settings.device = Some(d);
                }
            }
            ui.separator();
            ui.menu_button(tr("device-add", "Add device"), |ui| {
                egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                    for r in adapters::registry() {
                        let d = r.descriptor();
                        if d.id == "offline" {
                            continue;
                        }
                        // Machines without an adapter are listed with the reason instead of being hidden.
                        let resp = ui.add_enabled(d.is_supported(), egui::Button::new(&d.name)).on_disabled_hover_text(&d.notes);
                        if resp.on_hover_text(&d.notes).clicked() {
                            let r = r.new_profile();
                            a.panel.settings.device = a.report(r);
                            ui.close();
                        }
                    }
                });
            });
            if ui
                .button(tr("device-find", "Find connected devices"))
                .on_hover_text(tr("device-find-hint", "Lists the serial ports. Nothing is sent."))
                .clicked()
            {
                find(a, false);
            }
            for p in a.panel.settings.ports.clone() {
                ui.group(|ui| {
                    ui.strong(&p.port.name);
                    ui.weak(&p.port.description);
                    if let Some(b) = &p.banner {
                        ui.label(b);
                    }
                    if let Some(e) = &p.error {
                        ui.colored_label(theme::WARN, e);
                    }
                    if ui.small_button(tr("device-use-port", "Set up")).clicked() {
                        let r = adapters::new_profile(p.adapter.as_deref().unwrap_or("grbl"));
                        if let Some(mut d) = a.report(r) {
                            d.connection = new_connection(TransportKind::Serial, Some(p.port.name.clone()));
                            a.panel.settings.device = Some(d);
                        }
                    }
                });
            }
            if !a.panel.settings.ports.is_empty()
                && ui
                    .add_enabled(!locked && !a.busy("ports"), egui::Button::new(tr("device-probe", "Ask what is connected")))
                    .on_hover_text(tr(
                        "device-probe-hint",
                        "Opens every port. Boards such as Arduino restart when a port is opened, so no machine may be working.",
                    ))
                    .clicked()
            {
                find(a, true);
            }
            if ui.button(tr("device-import", "Import profile…")).clicked()
                && let Some(p) = rfd::FileDialog::new().add_filter("JSON", &["json"]).pick_file()
            {
                let r = std::fs::read_to_string(p)
                    .map_err(|e| e.to_string())
                    .and_then(|t| adapters::import_profile(&t).map_err(|e| e.to_string()));
                a.panel.settings.device = a.report(r);
            }
        });
        ui.separator();
        ui.vertical(|ui| {
            let Some(mut d) = a.panel.settings.device.take() else {
                ui.weak(tr("device-none", "Choose a device or add one."));
                return;
            };
            device(a, &mut d, ui);
            let stored = a.prefs.device(d.id).cloned();
            let changed = stored.as_ref() != Some(&d);
            let mut gone = false;
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let used = locked && a.prefs.selected_device == Some(d.id);
                if ui.add_enabled(changed && !used, egui::Button::new(tr("save", "Save"))).clicked() {
                    let r = adapters::check_profile(&d)
                        .map_err(|e| e.to_string())
                        .and_then(|_| a.prefs.put_device(d.clone()).map_err(|e| e.to_string()));
                    if a.report(r).is_some() {
                        if stored.is_none() || a.prefs.selected_device == Some(d.id) {
                            crate::machine::select_device(a, d.id);
                        }
                        a.persist();
                    }
                }
                if ui
                    .add_enabled(
                        stored.is_some() && !changed && !locked && a.prefs.selected_device != Some(d.id),
                        egui::Button::new(tr("device-select", "Use this device")),
                    )
                    .clicked()
                {
                    crate::machine::select_device(a, d.id);
                }
                if ui.add_enabled(stored.is_some(), egui::Button::new(tr("duplicate", "Duplicate"))).clicked() {
                    let r = a.prefs.duplicate_device(d.id);
                    a.report(r);
                }
                if ui.button(tr("device-export", "Export…")).clicked()
                    && let Some(t) = a.report(adapters::export_profile(&d))
                    && let Some(p) = rfd::FileDialog::new().set_file_name("device.json").save_file()
                {
                    let r = std::fs::write(p, t);
                    a.report(r);
                }
                if ui.add_enabled(stored.is_some() && !used, egui::Button::new(tr("delete", "Delete"))).clicked() {
                    let r = a.prefs.remove_device(d.id);
                    gone = a.report(r).is_some();
                }
            });
            if !gone {
                a.panel.settings.device = Some(d);
            }
        });
    });
    if show_buttons(ui, &[(tr("close", "Close"), true)]).is_some() {
        keep = false;
    }
    keep
}
fn find(a: &mut App, probe: bool) {
    a.spawn(&tr("job-ports", "Looking for devices"), "ports", move |_| {
        let r = adapters::discover(probe.then(Default::default));
        Box::new(move |a| {
            if let Some(v) = a.report(r) {
                if v.is_empty() {
                    a.info(tr("ports-none", "No serial port was found. Check the cable and the driver."));
                }
                a.panel.settings.ports = v;
            }
        })
    });
}
fn device(a: &mut App, d: &mut DeviceProfile, ui: &mut Ui) {
    let desc = adapters::adapter(&d.adapter).map(|x| x.descriptor().clone()).ok();
    let grid = |id: &'static str| egui::Grid::new(id).num_columns(2).spacing([10.0, 5.0]);
    fn n(ui: &mut Ui, key: &str, en: &'static str, v: &mut f64, lo: f64, hi: f64, unit: &str) {
        let l = tr(key, en);
        ui.label(l.clone());
        Num::new(v).range(lo, hi).suffix(unit).named(&l).show(ui);
        ui.end_row();
    }
    grid("dev").show(ui, |ui| {
        ui.label(tr("name", "Name"));
        ui.text_edit_singleline(&mut d.name);
        ui.end_row();
        ui.label(tr("device-type", "Type"));
        ui.label(desc.as_ref().map_or(d.adapter.as_str(), |x| &x.name));
        ui.end_row();
        ui.label(tr("connection", "Connection"));
        let now = connection_name(&d.connection);
        egui::ComboBox::from_id_salt("conn").selected_text(transport_text(now)).show_ui(ui, |ui| {
            let kinds = desc.iter().flat_map(|x| x.transports.iter().copied()).chain([TransportKind::File]).collect::<Vec<_>>();
            for (i, k) in kinds.iter().enumerate().filter(|(i, k)| !kinds[..*i].contains(k)) {
                let _ = i;
                if ui.selectable_label(now == *k, transport_text(*k)).clicked() && now != *k {
                    d.connection = new_connection(*k, None);
                }
            }
        });
        ui.end_row();
        match &mut d.connection {
            Connection::Serial { port, baud, dtr, flow_control } => {
                ui.label(tr("port", "Port"));
                ui.text_edit_singleline(port);
                ui.end_row();
                ui.label(tr("baud", "Speed (baud)"));
                egui::ComboBox::from_id_salt("baud").selected_text(baud.to_string()).show_ui(ui, |ui| {
                    for b in [9600, 19_200, 38_400, 57_600, 115_200, 230_400, 250_000, 460_800, 921_600, 1_000_000, 2_000_000] {
                        ui.selectable_value(baud, b, b.to_string());
                    }
                });
                ui.end_row();
                ui.label("");
                ui.horizontal(|ui| {
                    ui.checkbox(dtr, "DTR");
                    ui.checkbox(flow_control, tr("flow-control", "Hardware flow control"));
                });
                ui.end_row();
            }
            Connection::Tcp { host, port } => {
                ui.label(tr("host", "Address"));
                ui.text_edit_singleline(host);
                ui.end_row();
                ui.label(tr("port", "Port"));
                ui.add(egui::DragValue::new(port));
                ui.end_row();
            }
            Connection::Udp { host, port, local_port } => {
                ui.label(tr("host", "Address"));
                ui.text_edit_singleline(host);
                ui.end_row();
                ui.label(tr("port", "Port"));
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(port));
                    ui.add(egui::DragValue::new(local_port));
                });
                ui.end_row();
            }
            Connection::Http { url } => {
                ui.label(tr("host", "Address"));
                ui.text_edit_singleline(url)
                    .on_hover_text(tr("http-hint", "http://address/path, or http://user@address/path if the device asks for a sign-in"));
                ui.end_row();
                if url.contains('@') {
                    ui.label(tr("password", "Password"));
                    let p = &mut a.panel.settings.password;
                    if ui.add(egui::TextEdit::singleline(p).password(true)).changed() {
                        taglio_device::transport::remember_password(url, p);
                    }
                    ui.end_row();
                    ui.label("");
                    ui.weak(tr("password-hint", "Kept until Taglio is closed, never saved. HTTP does not encrypt it."));
                    ui.end_row();
                }
            }
            Connection::Offline | Connection::Simulator => {}
        }
        n(ui, "width", "Width", &mut d.width, 1.0, 20_000.0, "mm");
        n(ui, "height", "Height", &mut d.height, 1.0, 20_000.0, "mm");
        ui.label(tr("origin", "Zero point"));
        let name = |o: OriginCorner| match o {
            OriginCorner::BottomLeft => tr("origin-bl", "Bottom left"),
            OriginCorner::BottomRight => tr("origin-br", "Bottom right"),
            OriginCorner::TopLeft => tr("origin-tl", "Top left"),
            OriginCorner::TopRight => tr("origin-tr", "Top right"),
            OriginCorner::Center => tr("origin-c", "Centre"),
        };
        egui::ComboBox::from_id_salt("origin").selected_text(name(d.origin)).show_ui(ui, |ui| {
            for o in
                [OriginCorner::BottomLeft, OriginCorner::BottomRight, OriginCorner::TopLeft, OriginCorner::TopRight, OriginCorner::Center]
            {
                ui.selectable_value(&mut d.origin, o, name(o));
            }
        });
        ui.end_row();
        n(ui, "power-scale", "Full power value (S)", &mut d.power_scale, 0.001, 1e6, "");
    });
    egui::CollapsingHeader::new(tr("limits", "Speeds and limits")).show(ui, |ui| {
        grid("lim").show(ui, |ui| {
            let l = &mut d.limits;
            n(ui, "max-x", "Highest speed X", &mut l.max_speed_x, 0.1, 50_000.0, "mm/s");
            n(ui, "max-y", "Highest speed Y", &mut l.max_speed_y, 0.1, 50_000.0, "mm/s");
            n(ui, "acceleration", "Acceleration", &mut l.acceleration, 1.0, 1e6, "mm/s²");
            n(ui, "rapid-speed", "Travel speed", &mut l.rapid_speed, 0.1, 50_000.0, "mm/s");
            n(ui, "jog-speed", "Jog speed", &mut l.jog_speed, 0.1, 50_000.0, "mm/s");
            n(ui, "frame-speed", "Framing speed", &mut l.frame_speed, 0.1, 50_000.0, "mm/s");
            n(ui, "pointer-x", "Pointer offset X", &mut d.pointer_offset.0, -500.0, 500.0, "mm");
            n(ui, "pointer-y", "Pointer offset Y", &mut d.pointer_offset.1, -500.0, 500.0, "mm");
        })
    });
    egui::CollapsingHeader::new(tr("transfer", "Transfer and options")).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut d.transfer, TransferMode::Buffered, tr("transfer-buffered", "Fast (fill the buffer)"));
            ui.selectable_value(&mut d.transfer, TransferMode::PingPong, tr("transfer-pingpong", "Safe (line by line)"));
            ui.label(tr("buffer", "Buffer"));
            ui.add(egui::DragValue::new(&mut d.buffer_size).range(16..=65_536));
        });
        ui.checkbox(&mut d.home_on_connect, tr("home-on-connect", "Home after connecting"));
        let set = crate::machine::profiles(a);
        let mut p = d.options.get(PROFILE_OPTION).cloned().unwrap_or_default();
        let old = p.clone();
        egui::ComboBox::from_label(tr("gcode-profile", "G-code profile")).selected_text(&p).show_ui(ui, |ui| {
            for x in set.names() {
                ui.selectable_value(&mut p, x.to_owned(), x);
            }
        });
        if p != old {
            d.options.insert(PROFILE_OPTION.into(), p);
        }
        ui.horizontal_wrapped(|ui| {
            for (c, key, en) in [
                (Capability::Home, "cap-home", "Homing switches"),
                (Capability::AirAssist, "cap-air", "Air assist"),
                (Capability::ZAxis, "cap-z", "Z axis"),
                (Capability::Arcs, "cap-arcs", "Arcs"),
                (Capability::VariablePower, "cap-power", "Power follows speed"),
                (Capability::Pointer, "cap-pointer", "Pointer"),
                (Capability::TestFire, "cap-fire", "Test fire"),
                (Capability::Frequency, "cap-frequency", "Pulse frequency"),
                (Capability::QPulse, "cap-pulse", "Pulse length"),
                (Capability::GalvoTiming, "cap-timing", "Galvo delays"),
            ] {
                let mut on = d.can(c);
                let mut r = ui.checkbox(&mut on, tr(key, en));
                if matches!(c, Capability::Frequency | Capability::QPulse | Capability::GalvoTiming) {
                    r = r.on_hover_text(tr("cap-source-hint", "Needs a G-code profile that sends these values to your laser source"));
                }
                if r.changed() {
                    if on {
                        d.capabilities.insert(c);
                    } else {
                        d.capabilities.remove(&c);
                    }
                }
            }
        });
    });
    egui::CollapsingHeader::new(tr("macros", "Macros")).show(ui, |ui| {
        let mut gone = None;
        for (i, m) in d.macros.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut m.name).desired_width(110.0));
                ui.add(egui::TextEdit::multiline(&mut m.body).desired_rows(1).desired_width(220.0).font(egui::TextStyle::Monospace));
                if ui.button("×").clicked() {
                    gone = Some(i);
                }
            });
        }
        if let Some(i) = gone {
            d.macros.remove(i);
        }
        if ui.button(tr("add", "Add")).clicked() {
            d.macros.push(Macro { name: format!("M{}", d.macros.len() + 1), body: String::new() });
        }
    });
    if let Some(x) = desc {
        egui::CollapsingHeader::new(tr("support-level", "What is supported")).show(ui, |ui| {
            ui.label(&x.notes);
            egui::Grid::new("sup").striped(true).show(ui, |ui| {
                for (k, l) in &x.support {
                    ui.label(format!("{k:?}"));
                    match l {
                        SupportLevel::Unsupported(r) => ui.weak(format!("{}: {r}", tr("level-no", "not supported"))),
                        SupportLevel::Experimental => ui.colored_label(theme::WARN, tr("level-experimental", "experimental, never tested")),
                        SupportLevel::SimulatorTested => {
                            ui.colored_label(theme::SIM, tr("level-simulator", "tested with the simulator only"))
                        }
                        SupportLevel::HardwareVerified => ui.colored_label(theme::SAFE, tr("level-hardware", "verified on hardware")),
                    };
                    ui.end_row();
                }
            });
        });
    }
}
// ----- preferences
pub fn settings(tab: &mut usize, a: &mut App, ui: &mut Ui) -> bool {
    ui.label(RichText::new(tr("settings-title", "Settings")).size(18.0).strong());
    ui.horizontal_wrapped(|ui| {
        for (i, (k, e)) in [
            ("set-general", "General"),
            ("set-look", "Appearance"),
            ("set-editing", "Editing"),
            ("set-keys", "Keyboard"),
            ("set-gcode", "G-code profiles"),
            ("set-backup", "Backup and exchange"),
            ("set-updates", "Updates"),
            ("set-bridge", "Other programs"),
        ]
        .into_iter()
        .enumerate()
        {
            ui.selectable_value(tab, i, tr(k, e));
        }
    });
    ui.separator();
    match *tab {
        0 => general(a, ui),
        1 => look(a, ui),
        2 => editing(a, ui),
        3 => keys(a, ui),
        4 => gcode(a, ui),
        5 => backup(a, ui),
        6 => update(a, ui),
        _ => bridge(a, ui),
    }
    if show_buttons(ui, &[(tr("close", "Close"), true)]).is_some() {
        a.panel.settings.capture = None;
        a.persist();
        return false;
    }
    true
}
fn general(a: &mut App, ui: &mut Ui) {
    let old = a.prefs.general.clone();
    egui::Grid::new("gen").num_columns(2).show(ui, |ui| {
        let i = I18n::new();
        let g = &mut a.prefs.general;
        ui.label("Language / Lingua");
        let now = g.language.as_ref().map_or_else(|| tr("language-system", "Language of the system").into_owned(), |c| i.display_name(c));
        egui::ComboBox::from_id_salt("lang").width(260.0).selected_text(now).show_ui(ui, |ui| {
            ui.selectable_value(&mut g.language, None, tr("language-system", "Language of the system"));
            for l in i.locales() {
                let c = i.coverage(&l.code);
                let text = if l.code == "en" {
                    l.name.clone()
                } else {
                    format!("{} ({} %{})", l.name, c.percent(), if c.reviewed { "" } else { ", machine draft" })
                };
                ui.selectable_value(&mut g.language, Some(l.code.clone()), text);
            }
        });
        ui.end_row();
        ui.label(tr("units", "Units"));
        ui.horizontal(|ui| {
            for u in [LengthUnit::Millimetres, LengthUnit::Inches] {
                ui.selectable_value(&mut g.units, u, u.suffix());
            }
        });
        ui.end_row();
        ui.label(tr("speed-units", "Speed units"));
        ui.horizontal(|ui| {
            for u in [SpeedUnit::MmPerSec, SpeedUnit::MmPerMin, SpeedUnit::InchPerSec, SpeedUnit::InchPerMin] {
                ui.selectable_value(&mut g.speed_units, u, u.suffix());
            }
        });
        ui.end_row();
        ui.label(tr("beginner", "Beginner mode"));
        ui.checkbox(&mut g.beginner_mode, tr("beginner-hint", "Show only the most important settings"));
        ui.end_row();
        ui.label(tr("import-unit", "Files without units are in"));
        ui.horizontal(|ui| {
            for (v, n) in [(1.0, "mm"), (25.4, "in"), (10.0, "cm"), (25.4 / 96.0, "px (96 dpi)")] {
                ui.selectable_value(&mut a.panel.import_unit, v, n);
            }
        });
        ui.end_row();
        let s = &mut a.prefs.autosave;
        ui.label(tr("autosave", "Recovery copies"));
        ui.horizontal(|ui| {
            ui.checkbox(&mut s.enabled, tr("autosave-every", "every"));
            ui.add(egui::DragValue::new(&mut s.interval_s).range(10..=3600).suffix(" s"));
            ui.label(tr("autosave-keep", "keep"));
            ui.add(egui::DragValue::new(&mut s.keep).range(1..=200));
        });
        ui.end_row();
    });
    let g = a.prefs.general.clone();
    if g.language != old.language {
        install_language(&a.prefs, &a.dirs);
    }
    if (g.units, g.speed_units) != (old.units, old.speed_units) {
        a.edit("Units", |p, _| {
            (p.units, p.speed_units) = (g.units, g.speed_units);
            Ok(())
        });
    }
    if g.beginner_mode != old.beginner_mode {
        a.dock = crate::panels::default_layout(g.beginner_mode);
    }
}
fn look(a: &mut App, ui: &mut Ui) {
    let old = a.prefs.appearance.clone();
    let p = &mut a.prefs.appearance;
    egui::Grid::new("look").num_columns(2).show(ui, |ui| {
        ui.label(tr("theme", "Theme"));
        ui.horizontal(|ui| {
            for (t, k, e) in [
                (Theme::System, "theme-system", "System"),
                (Theme::Light, "theme-light", "Light"),
                (Theme::Dark, "theme-dark", "Dark"),
                (Theme::HighContrast, "theme-contrast", "High contrast"),
            ] {
                ui.selectable_value(&mut p.theme, t, tr(k, e));
            }
        });
        ui.end_row();
        ui.label(tr("ui-scale", "Size of the interface"));
        ui.horizontal(|ui| {
            for s in [0.8, 0.9, 1.0, 1.15, 1.3, 1.5, 1.75, 2.0] {
                ui.selectable_value(&mut p.ui_scale, s, format!("{:.0} %", s * 100.0));
            }
        });
        ui.end_row();
    });
    if *p != old {
        a.apply_theme();
    }
}
fn editing(a: &mut App, ui: &mut Ui) {
    let e = &mut a.prefs.editing;
    egui::Grid::new("edit").num_columns(2).show(ui, |ui| {
        for (k, t, v, lo, hi) in [
            ("grid-spacing", "Grid spacing", &mut e.grid_spacing, 0.1, 1000.0),
            ("nudge", "Arrow keys", &mut e.nudge, 0.001, 1000.0),
            ("nudge-large", "Arrow keys with Shift", &mut e.nudge_large, 0.001, 1000.0),
            ("curve-tolerance", "Curve precision", &mut e.curve_tolerance, 0.001, 1.0),
        ] {
            ui.label(tr(k, t));
            Num::new(v).range(lo, hi).decimals(3).suffix("mm").named(t).show(ui);
            ui.end_row();
        }
        ui.label(tr("snap-distance", "Snap distance"));
        Num::new(&mut e.snap_distance).range(1.0, 50.0).suffix("px").show(ui);
        ui.end_row();
        for (k, t, v) in [
            ("snap-grid", "Snap to grid", &mut e.snap_to_grid),
            ("snap-objects", "Snap to shapes", &mut e.snap_to_objects),
            ("snap-guides", "Snap to guides", &mut e.snap_to_guides),
        ] {
            ui.label(tr(k, t));
            ui.checkbox(v, "");
            ui.end_row();
        }
    });
    if ui.button(tr("editing-project", "Use in this project too")).clicked() {
        let e = a.prefs.editing.clone();
        a.edit("Grid settings", |p, _| {
            (p.grid.spacing, p.grid.snap_grid, p.grid.snap_objects, p.grid.snap_guides, p.optimization.curve_tolerance) =
                (e.grid_spacing, e.snap_to_grid, e.snap_to_objects, e.snap_to_guides, e.curve_tolerance);
            Ok(())
        });
    }
    ui.separator();
    ui.strong(tr("font-folders", "Additional font folders (also SHX fonts)"));
    let mut gone = None;
    for (i, p) in a.prefs.paths.fonts.iter().enumerate() {
        ui.horizontal(|ui| {
            ui.label(p.display().to_string());
            if ui.small_button("×").clicked() {
                gone = Some(i);
            }
        });
    }
    let mut changed = gone.is_some();
    if let Some(i) = gone {
        a.prefs.paths.fonts.remove(i);
    }
    if ui.button(tr("folder-add", "Add folder…")).clicked()
        && let Some(p) = rfd::FileDialog::new().pick_folder()
    {
        a.prefs.paths.fonts.push(p);
        changed = true;
    }
    if changed {
        a.reload_fonts();
    }
}
fn keys(a: &mut App, ui: &mut Ui) {
    ui.horizontal(|ui| {
        ui.add(egui::TextEdit::singleline(&mut a.panel.settings.query).hint_text(tr("search", "Search")).desired_width(180.0));
        if ui.button(tr("keys-reset", "Reset all")).clicked() {
            a.hotkeys.reset_all();
            a.save_hotkeys();
        }
    });
    if let Some((id, c, users)) = a.panel.settings.clash.clone() {
        ui.horizontal(|ui| {
            ui.colored_label(
                theme::WARN,
                format!("{} {} {}", c.label(Platform::current()), tr("keys-used", "is used by"), users.join(", ")),
            );
            if ui.button(tr("keys-take", "Use it here instead")).clicked() {
                let r = a.hotkeys.set_forced(&id, vec![c.clone()]);
                a.report(r);
                a.save_hotkeys();
                a.panel.settings.clash = None;
            }
            if ui.button(tr("cancel", "Cancel")).clicked() {
                a.panel.settings.clash = None;
            }
        });
    }
    if let Some(id) = a.panel.settings.capture.clone() {
        ui.colored_label(theme::EMBER, tr("keys-press", "Press the new key combination (Escape: cancel)"));
        if let Some(c) = commands::captured(ui.ctx()) {
            a.panel.settings.capture = None;
            if let Some(c) = c {
                let users: Vec<String> = a.hotkeys.users_of(&c, &id).into_iter().map(str::to_owned).collect();
                if users.is_empty() {
                    let r = a.hotkeys.set(&id, vec![c]);
                    a.report(r);
                    a.save_hotkeys();
                } else {
                    a.panel.settings.clash = Some((id, c, users));
                }
            }
        }
    }
    let list: Vec<(String, String)> = a.hotkeys.search(&a.panel.settings.query).iter().map(|c| (c.id.clone(), c.label.clone())).collect();
    egui::ScrollArea::vertical().max_height(380.0).show(ui, |ui| {
        egui::Grid::new("keys").striped(true).num_columns(4).show(ui, |ui| {
            for (id, label) in list {
                ui.label(label);
                let k = a.hotkeys.chords(&id).iter().map(|c| c.label(Platform::current())).collect::<Vec<_>>().join(", ");
                if ui.button(if k.is_empty() { "—".into() } else { k }).on_hover_text(tr("keys-change", "Change")).clicked() {
                    a.panel.settings.capture = Some(id.clone());
                }
                if ui.small_button("×").on_hover_text(tr("keys-clear", "No key")).clicked() {
                    let r = a.hotkeys.clear(&id);
                    a.report(r);
                    a.save_hotkeys();
                }
                if a.hotkeys.is_changed(&id) && ui.small_button("↺").on_hover_text(tr("reset", "Reset")).clicked() {
                    a.hotkeys.reset(&id);
                    a.save_hotkeys();
                }
                ui.end_row();
            }
        })
    });
}
fn gcode(a: &mut App, ui: &mut Ui) {
    ui.label(tr(
        "gcode-text",
        "Profiles decide which commands are written. Built-in profiles cannot be changed; make a copy that inherits from one.",
    ));
    let set = crate::machine::profiles(a);
    let names: Vec<String> = set.names().map(str::to_owned).collect();
    ui.horizontal_wrapped(|ui| {
        for n in &names {
            let own = !ProfileSet::is_builtin(n);
            if ui
                .selectable_label(
                    a.panel.settings.profile.as_ref().is_some_and(|p| p.name == *n),
                    if own { format!("• {n}") } else { n.clone() },
                )
                .clicked()
                && let Some(p) = set.get(n)
            {
                open_profile(a, p.clone());
            }
        }
        if ui.button(tr("import", "Import…")).clicked()
            && let Some(p) = rfd::FileDialog::new().add_filter("JSON", &["json"]).pick_file()
        {
            let r = std::fs::read_to_string(p).map_err(|e| e.to_string()).and_then(|t| GcodeProfile::import(&t).map_err(|e| e.to_string()));
            if let Some(p) = a.report(r) {
                open_profile(a, p);
            }
        }
    });
    let Some(mut p) = a.panel.settings.profile.take() else { return };
    let fixed = ProfileSet::is_builtin(&p.name);
    ui.separator();
    ui.horizontal(|ui| {
        ui.add_enabled(!fixed, egui::TextEdit::singleline(&mut p.name).desired_width(180.0));
        if ui.button(tr("gcode-derive", "New profile based on this")).clicked() {
            let base = p.name.clone();
            let name = (2..).map(|i| format!("{base} {i}")).find(|n| !names.contains(n)).unwrap_or_default();
            p = GcodeProfile::new(name, Some(&base));
            a.panel.settings.profile_json = "{}".into();
        }
        if ui.button(tr("export-short", "Export…")).clicked()
            && let Some(f) = rfd::FileDialog::new().set_file_name("gcode-profile.json").save_file()
        {
            let r = std::fs::write(f, p.export());
            a.report(r);
        }
    });
    let fixed = ProfileSet::is_builtin(&p.name);
    if let Some(i) = &p.inherits {
        ui.weak(format!("{} {i}", tr("gcode-inherits", "Inherits from")));
    }
    let base = p.inherits.as_ref().and_then(|i| set.resolve(i).ok());
    egui::ScrollArea::vertical().max_height(330.0).show(ui, |ui| {
        ui.add_enabled_ui(!fixed, |ui| {
            ui.label(tr("gcode-settings", "Settings (JSON)"));
            ui.add(
                egui::TextEdit::multiline(&mut a.panel.settings.profile_json)
                    .desired_rows(3)
                    .desired_width(f32::INFINITY)
                    .font(egui::TextStyle::Monospace),
            );
            egui::Grid::new("slots").num_columns(3).striped(true).show(ui, |ui| {
                for s in Slot::ALL {
                    ui.monospace(s.name());
                    let mut own = p.blocks.contains_key(&s);
                    if ui.checkbox(&mut own, "").on_hover_text(tr("gcode-own", "Own text instead of the inherited one")).changed() {
                        if own {
                            p.blocks.insert(s, base.as_ref().map(|b| b.block(s).to_owned()).unwrap_or_default());
                        } else {
                            p.blocks.remove(&s);
                        }
                    }
                    match p.blocks.get_mut(&s) {
                        Some(t) => {
                            ui.add(egui::TextEdit::multiline(t).desired_rows(1).desired_width(420.0).font(egui::TextStyle::Monospace));
                        }
                        None => {
                            ui.weak(RichText::new(base.as_ref().map(|b| b.block(s).to_owned()).unwrap_or_default()).monospace());
                        }
                    }
                    ui.end_row();
                }
            });
        });
    });
    if !fixed {
        let parsed =
            serde_json::from_str(&a.panel.settings.profile_json).map_err(|e| format!("{}: {e}", tr("gcode-settings", "Settings (JSON)")));
        let check = parsed.and_then(|s| {
            p.settings = s;
            let mut set = set.clone();
            set.insert(p.clone()).map_err(|e| e.to_string())
        });
        if let Err(e) = &check {
            ui.colored_label(theme::DANGER, e);
        }
        ui.horizontal(|ui| {
            if ui.add_enabled(check.is_ok() && !p.name.trim().is_empty(), egui::Button::new(tr("save", "Save"))).clicked()
                && let Ok(v) = serde_json::from_str(&p.export())
            {
                a.prefs.gcode_profiles.insert(p.name.clone(), v);
                a.persist();
                a.info(tr("gcode-saved", "Profile saved. Try it with the simulator before using it on a machine."));
            }
            if a.prefs.gcode_profiles.contains_key(&p.name) && ui.button(tr("delete", "Delete")).clicked() {
                let user = a.prefs.devices.iter().find(|d| d.options.get(PROFILE_OPTION) == Some(&p.name)).map(|d| d.name.clone());
                match user {
                    Some(d) => a.error(format!("{} {d}", tr("gcode-used", "The profile is used by the device"))),
                    None => {
                        a.prefs.gcode_profiles.remove(&p.name);
                    }
                }
            }
        });
    }
    a.panel.settings.profile = Some(p);
}
fn open_profile(a: &mut App, p: GcodeProfile) {
    a.panel.settings.profile_json = serde_json::to_string_pretty(&p.settings).unwrap_or_default();
    a.panel.settings.profile = Some(p);
}
fn backup(a: &mut App, ui: &mut Ui) {
    let store = PreferenceBackups::new(a.dirs.preference_backups(), 20);
    ui.strong(tr("backup-prefs", "Backups of the settings"));
    if a.panel.settings.backups.is_none() {
        let r = store.list();
        a.panel.settings.backups = Some(a.report(r).unwrap_or_default());
    }
    if ui.button(tr("backup-now", "Back up now")).clicked() {
        let r = store.create(&a.prefs, clock());
        a.report(r);
        a.panel.settings.backups = None;
    }
    for b in a.panel.settings.backups.clone().unwrap_or_default().iter().take(8) {
        ui.horizontal(|ui| {
            ui.label(b.taken.format("%Y-%m-%d %H:%M UTC").to_string());
            if ui.small_button(tr("restore-backup", "Restore")).clicked() {
                let r = store.restore(b, &a.prefs, clock());
                if let Some(l) = a.report(r) {
                    adopt(a, l.value);
                    a.panel.settings.backups = None;
                }
            }
        });
    }
    ui.separator();
    ui.strong(tr("bundle", "Exchange with another computer"));
    ui.horizontal(|ui| {
        if ui.button(tr("bundle-export", "Export everything…")).on_hover_text(tr("bundle-hint", "Devices, materials, art libraries, settings, keys, presets and G-code profiles. Check addresses in device profiles before you share the file.")).clicked() && let Some(f) = rfd::FileDialog::new().set_file_name("taglio.taglio-bundle").save_file() {
            let mut b = Bundle { devices: a.prefs.devices.clone(), materials: Some(a.materials.clone()), preferences: Some(a.prefs.clone()), hotkeys: Some(a.overrides()), image_presets: a.prefs.image_presets.clone(), gcode_profiles: a.prefs.gcode_profiles.clone(), ..Default::default() };
            for l in &a.art.libraries {
                if let Ok(x) = l.to_bytes() {
                    b.art.insert(l.name.clone(), x);
                }
            }
            b.warnings().into_iter().for_each(|w| a.toast(Level::Warn, w));
            let r = b.write(&f, env!("CARGO_PKG_VERSION"), "", clock());
            a.report(r);
        }
        if ui.button(tr("bundle-import", "Import…")).clicked() && let Some(f) = rfd::FileDialog::new().add_filter("Taglio", &["taglio-bundle"]).pick_file() {
            let r = Bundle::read(&f);
            a.panel.settings.bundle = a.report(r).map(|l| l.value.1);
        }
    });
    if let Some(b) = a.panel.settings.bundle.take() {
        let mut keys = a.overrides();
        let dir = a.dirs.art();
        let list = b.preview(&Target { preferences: &mut a.prefs, materials: &mut a.materials, hotkeys: &mut keys, art_dir: &dir });
        for e in &list {
            ui.label(format!("{:?} · {} · {:?}", e.section, e.name, e.state));
        }
        let mut done = false;
        ui.horizontal(|ui| {
            for (k, t, r) in [
                ("bundle-mine", "Import, keep mine on conflict", Resolution::KeepMine),
                ("bundle-theirs", "Import, take theirs on conflict", Resolution::TakeTheirs),
                ("bundle-both", "Import, keep both", Resolution::KeepBoth),
            ] {
                if ui.button(tr(k, t)).clicked() {
                    let s = b.sections().into_iter().map(|x| (x, r)).collect();
                    let bak = store.create(&a.prefs, clock());
                    a.report(bak);
                    let r = b.apply(
                        &mut Target { preferences: &mut a.prefs, materials: &mut a.materials, hotkeys: &mut keys, art_dir: &dir },
                        &s,
                    );
                    if a.report(r).is_some() {
                        a.hotkeys.set_overrides(keys.clone());
                        a.save_hotkeys();
                        a.save_materials();
                        let p = a.prefs.clone();
                        adopt(a, p);
                    }
                    done = true;
                }
            }
        });
        if !done {
            a.panel.settings.bundle = Some(b);
        }
    }
    ui.separator();
    ui.strong(tr("reset-title", "Reset to the original values"));
    ui.horizontal_wrapped(|ui| {
        for s in Section::ALL {
            if ui.small_button(format!("{s:?}")).clicked() {
                // Undo is possible through the backup made first.
                let r = store.create(&a.prefs, clock());
                if a.report(r).is_some() {
                    let mut p = a.prefs.clone();
                    p.reset(s);
                    adopt(a, p);
                    a.panel.settings.backups = None;
                    a.info(tr("reset-done", "Reset. A backup was made first."));
                }
            }
        }
    });
}
fn adopt(a: &mut App, p: Preferences) {
    a.prefs = p;
    install_language(&a.prefs, &a.dirs);
    a.apply_theme();
    a.reload_fonts();
    a.persist();
}
fn key() -> Option<[u8; 32]> {
    let t = UPDATE_KEY?;
    let mut out = [0; 32];
    if t.len() != 64 || !t.is_ascii() {
        return None;
    }
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(&t[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}
/// Uses the system's curl, so that no network code runs unless the user asks for it.
fn fetch(url: &str) -> Result<Vec<u8>, String> {
    if !url.starts_with("https://") {
        return Err(tr("update-https", "The address must begin with https://").into_owned());
    }
    let o = std::process::Command::new("curl")
        .args([
            "-fsS",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "-L",
            "--max-time",
            "20",
            "--max-filesize",
            "1000000",
            "-A",
            "taglio",
            "--url",
            url,
        ])
        .output()
        .map_err(|e| format!("curl: {e}"))?;
    if o.status.success() { Ok(o.stdout) } else { Err(String::from_utf8_lossy(&o.stderr).trim().to_owned()) }
}
fn update(a: &mut App, ui: &mut Ui) {
    ui.label(format!("{} {}", tr("version", "Version"), env!("CARGO_PKG_VERSION")));
    let Some(k) = key() else {
        ui.label(tr(
            "update-none",
            "This build has no update source: it contains no key to check the origin of an update. Install new versions by hand.",
        ));
        return;
    };
    ui.checkbox(&mut a.prefs.general.check_for_updates, tr("update-allow", "Allow Taglio to ask for updates when I press the button"));
    let mut url = a.prefs.general.update_url.clone().unwrap_or_default();
    if ui.add(egui::TextEdit::singleline(&mut url).hint_text("https://…").desired_width(400.0)).changed() {
        a.prefs.general.update_url = (!url.is_empty()).then(|| url.clone());
    }
    if ui
        .add_enabled(
            a.prefs.general.check_for_updates && !url.is_empty() && !a.busy("update"),
            egui::Button::new(tr("update-check", "Check now")),
        )
        .clicked()
    {
        a.spawn(&tr("job-update", "Checking for updates"), "update", move |_| {
            let r = fetch(&url).and_then(|m| Ok((m, fetch(&format!("{url}.sig"))?))).and_then(|(m, s)| {
                updates::check(env!("CARGO_PKG_VERSION"), &m, &s, &k, clock(), (std::env::consts::OS, std::env::consts::ARCH), false)
                    .map_err(|e| e.to_string())
            });
            Box::new(move |a| a.panel.settings.update = Some(r))
        });
    }
    match &a.panel.settings.update {
        Some(Ok(UpdateStatus::UpToDate)) => {
            ui.colored_label(theme::SAFE, tr("update-current", "You have the newest version."));
        }
        Some(Ok(UpdateStatus::Available { version, notes, download, .. })) => {
            ui.strong(format!("{} {}.{}.{}", tr("update-new", "New version"), version.major, version.minor, version.patch));
            ui.label(notes);
            match download {
                Some(d) => {
                    ui.hyperlink_to(tr("update-download", "Open the download in the browser"), &d.url);
                    ui.weak(format!("SHA-256 {}", d.sha256));
                }
                None => {
                    ui.label(tr("update-no-file", "There is no file for this system."));
                }
            }
        }
        Some(Err(e)) => {
            ui.colored_label(theme::DANGER, e);
        }
        None => {}
    }
}
// ----- bridge
fn bridge(a: &mut App, ui: &mut Ui) {
    ui.label(tr("bridge-text", "Other programs on this computer, such as a drawing program, can send files to Taglio. They cannot start a job or move the machine."));
    ui.checkbox(&mut a.prefs.general.integration_bridge, tr("bridge-on", "Accept files from other programs"));
    if let Some((s, _)) = &a.bridge {
        ui.label(format!("127.0.0.1:{}", s.port()));
        ui.weak(format!("{} {}", tr("bridge-file", "Access data for programs:"), a.dirs.bridge_file().display()));
    }
}
pub fn poll_bridge(a: &mut App) {
    match (a.prefs.general.integration_bridge, a.bridge.is_some()) {
        (true, false) => match BridgeServer::start(&a.dirs.bridge_file(), BridgeOptions::default()) {
            Ok(b) => a.bridge = Some(b),
            Err(e) => {
                a.prefs.general.integration_bridge = false;
                a.error(e.to_string());
            }
        },
        (false, true) => a.bridge = None,
        _ => {}
    }
    let ev: Vec<BridgeEvent> = a.bridge.iter().flat_map(|b| b.1.try_iter()).collect();
    if a.bridge.is_some() {
        a.ctx.request_repaint_after(std::time::Duration::from_millis(500));
    }
    for e in ev {
        match e {
            BridgeEvent::ImportFile(p) => {
                a.info(format!("{} {}", tr("bridge-import", "Another program sends"), p.display()));
                if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("stl")) {
                    crate::dialogs::import_model(a, p)
                } else {
                    a.import(p, a.import_options())
                }
            }
            #[allow(unreachable_patterns)]
            _ => a.ctx.send_viewport_cmd(egui::ViewportCommand::Focus),
        }
    }
}
// ----- support
pub struct SupportDialog {
    preview: SupportPreview,
    approved: BTreeSet<String>,
    open: usize,
}
pub fn prepare_support(a: &mut App) {
    let info = SystemInfo {
        app_version: env!("CARGO_PKG_VERSION").into(),
        os: std::env::consts::OS.into(),
        arch: std::env::consts::ARCH.into(),
        locale: system_language().unwrap_or_default(),
        display_scale: f64::from(a.ctx.pixels_per_point()),
        ..Default::default()
    };
    let console: String = a.machine.console.iter().map(|(d, l)| format!("{d} {l}\n")).collect();
    let logs = [("messages.txt".to_owned(), a.log.join("\n")), ("console.txt".to_owned(), console)];
    let logs: Vec<_> = logs.into_iter().filter(|l| !l.1.is_empty()).collect();
    let r = Redactor::new(&Identity::from_env())
        .and_then(|r| SupportPreview::build(&r, &info, serde_json::to_value(&a.prefs).ok().as_ref(), &logs));
    if let Some(preview) = a.report(r) {
        // Everything has to be approved by the user, one by one.
        a.dialog = Some(Dialog::Support(SupportDialog { preview, approved: BTreeSet::new(), open: 0 }));
    }
}
pub fn support(s: &mut SupportDialog, a: &mut App, ui: &mut Ui) -> bool {
    ui.label(RichText::new(tr("support-title", "Support archive")).size(18.0).strong());
    ui.label(tr("support-text", "Nothing is sent. Names, folders, addresses and serial numbers are removed as far as they are recognised. Read each part, tick what may be included, then save the file."));
    for (i, e) in s.preview.entries.iter().enumerate() {
        ui.horizontal(|ui| {
            let mut on = s.approved.contains(&e.name);
            if ui.checkbox(&mut on, "").changed() {
                if on {
                    s.approved.insert(e.name.clone());
                } else {
                    s.approved.remove(&e.name);
                }
            }
            ui.selectable_value(&mut s.open, i, &e.name);
            ui.weak(format!("{} B", e.content.len()));
        });
    }
    if let Some(e) = s.preview.entries.get(s.open) {
        egui::ScrollArea::both().id_salt("sup").max_height(280.0).show(ui, |ui| {
            let mut t = e.content.as_str();
            ui.add(egui::TextEdit::multiline(&mut t).font(egui::TextStyle::Monospace).desired_width(f32::INFINITY));
        });
    }
    match show_buttons(ui, &[(tr("cancel", "Cancel"), true), (tr("support-save", "Save archive…"), !s.approved.is_empty())]) {
        Some(1) => {
            let Some(p) = rfd::FileDialog::new().set_file_name("taglio-support.zip").save_file() else { return true };
            let r = s.preview.write(&p, &s.approved, clock());
            a.report(r);
            false
        }
        Some(_) => false,
        None => true,
    }
}
