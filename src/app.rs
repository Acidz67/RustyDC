//! The window: connection, readings and output control. The tabs are in
//! `tabs.rs`.

use crate::settings::{Settings, recordings_folder};
use crate::tabs::{ChartView, Recordings, Tab, names_key};
use eframe::egui::{self, Color32, RichText};
use rustydc::bridge;
use rustydc::device::{
    ADDRESS_RANGE, Identity, Measurement, PRESET_COUNT, Preset, Protection, Setpoints, Tripped,
};
use rustydc::log::Log;
use rustydc::overlay::{Live, Overlay};
use rustydc::ports::{self, Port};
use rustydc::program::Progress;
use rustydc::record::{Recorder, Sample};
use rustydc::worker::{Command, Config, Event, Opener, Worker};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Over 13 hours at the default interval.
const MAX_SAMPLES: usize = 500_000;
const BAUD_RATES: [u32; 7] = [2400, 4800, 9600, 19200, 38400, 57600, 115_200];

type Explain = Box<dyn Fn(&std::io::Error) -> String + Send>;

pub enum Link {
    Closed,
    Opening,
    Online,
    Lost(String),
}

pub struct Notice {
    pub text: String,
    pub bad: bool,
    since: Instant,
}

/// A number box that follows the supply until someone types in it.
#[derive(Default)]
pub struct Entry {
    pub value: f64,
    pub edited: bool,
}

impl Entry {
    fn follow(&mut self, value: f64) {
        if !self.edited {
            self.value = value;
        }
    }
}

#[derive(Default)]
struct ProtectionEntry {
    voltage: Entry,
    current: Entry,
    power: Entry,
}

/// Everything known about the supply on the other end.
#[derive(Default)]
pub struct State {
    pub identity: Option<Identity>,
    pub measured: Option<Measurement>,
    pub output: Option<bool>,
    pub setpoints: Option<Setpoints>,
    pub tripped: Tripped,
    pub protection: Option<Protection>,
    pub presets: Option<[Preset; PRESET_COUNT]>,
    pub presets_requested: bool,
    pub progress: Option<Progress>,
}

#[derive(Clone, Copy, PartialEq)]
enum Closing {
    No,
    Asking,
    /// Waiting for the supply to confirm that the output is off.
    TurningOff(Instant),
    Yes,
}

pub struct App {
    pub settings: Settings,
    saved_settings: Settings,
    settings_checked: Instant,
    ports: Arc<Mutex<Vec<Port>>>,
    pub link: Link,
    worker: Option<Worker>,
    /// The previous connection, still letting go of its port.
    shutting: Option<JoinHandle<()>>,
    pub state: State,
    set_voltage: Entry,
    set_current: Entry,
    protection: ProtectionEntry,
    pub samples: VecDeque<Sample>,
    pub amp_hours: f64,
    pub watt_hours: f64,
    epoch: Instant,
    pub recorder: Option<Recorder>,
    notice: Option<Notice>,
    pub log: Log,
    pub live: Live,
    pub overlay: Option<Overlay>,
    pub tab: Tab,
    pub chart: ChartView,
    pub recordings: Recordings,
    pub preset_edits: Option<[Preset; PRESET_COUNT]>,
    /// A preset waiting for a yes, because it raises a live output.
    pub preset_to_confirm: Option<(String, Preset)>,
    pub program_name: String,
    pub new_address: u8,
    closing: Closing,
}

pub fn volts_color(ui: &egui::Ui) -> Color32 {
    pick(ui, (0xF2, 0xB1, 0x3C), (0xA8, 0x62, 0x00))
}

pub fn amps_color(ui: &egui::Ui) -> Color32 {
    pick(ui, (0x4C, 0xC9, 0xBD), (0x00, 0x77, 0x6C))
}

pub fn watts_color(ui: &egui::Ui) -> Color32 {
    pick(ui, (0xB3, 0x9B, 0xF5), (0x64, 0x47, 0xC2))
}

pub fn bad_color(ui: &egui::Ui) -> Color32 {
    pick(ui, (0xFF, 0x7A, 0x70), (0xB3, 0x26, 0x1E))
}

fn good_color(ui: &egui::Ui) -> Color32 {
    pick(ui, (0x6F, 0xD0, 0x8C), (0x1B, 0x7A, 0x3A))
}

fn pick(ui: &egui::Ui, dark: (u8, u8, u8), light: (u8, u8, u8)) -> Color32 {
    let (r, g, b) = if ui.visuals().dark_mode { dark } else { light };
    Color32::from_rgb(r, g, b)
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let settings = Settings::load();
        cc.egui_ctx.set_theme(settings.theme);
        cc.egui_ctx.all_styles_mut(|style| {
            style.spacing.item_spacing = egui::vec2(8.0, 7.0);
            style.spacing.button_padding = egui::vec2(10.0, 5.0);
            style.spacing.interact_size.y = 26.0;
            style.visuals.weak_text_alpha = 0.8;
            for (kind, size) in [
                (egui::TextStyle::Body, 14.0),
                (egui::TextStyle::Button, 14.0),
                (egui::TextStyle::Small, 12.0),
                (egui::TextStyle::Heading, 18.0),
            ] {
                if let Some(font) = style.text_styles.get_mut(&kind) {
                    font.size = size;
                }
            }
        });
        let found = Arc::new(Mutex::new(ports::list()));
        watch_ports(Arc::downgrade(&found), cc.egui_ctx.clone());
        let mut app = Self {
            saved_settings: settings.clone(),
            settings,
            settings_checked: Instant::now(),
            ports: found,
            link: Link::Closed,
            worker: None,
            shutting: None,
            state: State::default(),
            set_voltage: Entry::default(),
            set_current: Entry::default(),
            protection: ProtectionEntry::default(),
            samples: VecDeque::new(),
            amp_hours: 0.0,
            watt_hours: 0.0,
            epoch: Instant::now(),
            recorder: None,
            notice: None,
            log: Log::default(),
            live: Live::default(),
            overlay: None,
            tab: Tab::Chart,
            chart: ChartView::default(),
            recordings: Recordings::default(),
            preset_edits: None,
            preset_to_confirm: None,
            program_name: String::new(),
            new_address: 1,
            closing: Closing::No,
        };
        app.live.set_style(app.settings.overlay_style);
        if app.settings.overlay_on {
            app.start_overlay();
        }
        app
    }

    pub fn online(&self) -> bool {
        matches!(self.link, Link::Online)
    }

    pub fn send(&self, command: Command) {
        if let Some(worker) = &self.worker {
            worker.send(command);
        }
    }

    pub fn tell(&mut self, text: impl Into<String>, bad: bool) {
        let text = text.into();
        self.log.push(&text);
        self.notice = Some(Notice {
            text,
            bad,
            since: Instant::now(),
        });
    }

    fn connect(&mut self, ctx: &egui::Context, port: String) {
        self.state = State::default();
        self.set_voltage.edited = false;
        self.set_current.edited = false;
        self.protection = ProtectionEntry::default();
        self.preset_edits = None;
        self.preset_to_confirm = None;
        self.notice = None;
        self.new_address = self.settings.address;
        let address = self.settings.address;
        let (open, explain, if_silent) = if port == ports::WIFI {
            self.open_bridge()
        } else {
            self.open_port(port)
        };
        let config = Config {
            address,
            interval: Duration::from_millis(self.settings.interval_ms),
            log: self.log.clone(),
            live: self.live.clone(),
            explain,
            if_silent,
        };
        let ctx = ctx.clone();
        self.worker = Some(Worker::start(open, config, move || ctx.request_repaint()));
        self.link = Link::Opening;
    }

    fn open_port(&self, port: String) -> (Opener, Explain, String) {
        let baud = self.settings.baud;
        self.log.push(format!(
            "opening {port} at {baud} baud, address {}",
            self.settings.address
        ));
        let name = port.clone();
        (
            Box::new(move || ports::open(&port, baud)),
            Box::new(move |e| ports::explain_open_error(&name, e)),
            "Check that the supply is switched on, that this is the right port, and that the \
             address and speed match."
                .into(),
        )
    }

    fn open_bridge(&self) -> (Opener, Explain, String) {
        let host = self.settings.bridge_host.trim().to_owned();
        let password = self.settings.bridge_password.clone();
        self.log.push(format!(
            "opening the Wi-Fi bridge at {host}, address {}",
            self.settings.address
        ));
        let name = host.clone();
        (
            Box::new(move || bridge::open(&host, &password)),
            Box::new(move |e| bridge::explain_open_error(&name, e)),
            "The Wi-Fi side works, so check that the supply is switched on, that the two data \
             wires are the right way round, and that the address matches."
                .into(),
        )
    }

    /// Lets go of the port in the background, because that can take a moment
    /// if the supply has stopped answering.
    fn disconnect(&mut self) {
        if let Some(worker) = self.worker.take() {
            self.shutting = Some(std::thread::spawn(move || worker.close()));
        }
        self.link = Link::Closed;
        self.state.measured = None;
        self.state.output = None;
        self.state.progress = None;
        self.stop_recording();
    }

    pub fn start_recording(&mut self) {
        match Recorder::create(&recordings_folder(), self.settings.record_only_changes) {
            Ok(recorder) => self.recorder = Some(recorder),
            Err(e) => self.tell(format!("Could not start recording: {e}"), true),
        }
    }

    pub fn stop_recording(&mut self) {
        let Some(recorder) = self.recorder.take() else {
            return;
        };
        match recorder.finish() {
            Ok(path) => self.tell(format!("Recording saved to {}", path.display()), false),
            Err(e) => self.tell(format!("The recording could not be finished: {e}"), true),
        }
        self.recordings.stale = true;
    }

    pub fn start_overlay(&mut self) {
        // Stop the old one first, in case it holds the same port.
        self.overlay = None;
        let port = self.settings.overlay_port;
        match Overlay::start(port, self.live.clone()) {
            Ok(overlay) => self.overlay = Some(overlay),
            Err(e) => {
                self.settings.overlay_on = false;
                self.tell(
                    format!(
                        "The OBS source could not start on port {port}: {e}. Another program, or \
                         a second RustyDC window, may be using it. Try another number."
                    ),
                    true,
                );
            }
        }
    }

    pub fn clear_chart(&mut self) {
        self.samples.clear();
        (self.amp_hours, self.watt_hours) = (0.0, 0.0);
    }

    fn take_events(&mut self) {
        let events: Vec<Event> = self.worker.iter().flat_map(|w| w.events()).collect();
        for event in events {
            self.take_event(event);
        }
    }

    fn take_event(&mut self, event: Event) {
        match event {
            Event::Connected(identity) => {
                let returning = matches!(self.link, Link::Lost(_));
                self.link = Link::Online;
                if returning {
                    self.tell("The supply is answering again.", false);
                } else if identity.limits.is_none() {
                    self.tell(
                        "This model is not recognised, so it can be monitored but not controlled.",
                        true,
                    );
                }
                self.state.identity = Some(identity);
            }
            Event::Sample(at, m) => self.take_sample(at, m),
            Event::Output(on) => self.state.output = Some(on),
            Event::Setpoints(s) => {
                self.state.setpoints = Some(s);
                self.set_voltage.follow(s.voltage);
                self.set_current.follow(s.current);
            }
            Event::Protection(p) => {
                self.state.protection = Some(p);
                self.protection.voltage.follow(p.voltage);
                self.protection.current.follow(p.current);
                self.protection.power.follow(p.power);
            }
            Event::Tripped(tripped) => {
                if tripped != self.state.tripped
                    && let Some(trip) = tripped.describe()
                {
                    self.tell(format!("The supply's {trip} protection tripped."), true);
                }
                self.state.tripped = tripped;
            }
            Event::Presets(p) => {
                self.state.presets = Some(p);
                // Keep edits to other presets when only one was saved.
                self.preset_edits.get_or_insert(p);
            }
            Event::Program(progress) => self.state.progress = progress,
            Event::AddressChanged(address) => {
                // The preset names belong to the supply, so they move with it.
                if let Some(id) = &self.state.identity {
                    let names = &mut self.settings.preset_names;
                    if let Some(moved) = names.remove(&names_key(id, self.settings.address)) {
                        names.insert(names_key(id, address), moved);
                    }
                }
                self.settings.address = address;
            }
            Event::Done(text) => self.tell(text, false),
            Event::Failed(text) => self.tell(text, true),
            Event::Lost(why) => {
                self.link = Link::Lost(why);
                self.state.measured = None;
                self.state.output = None;
            }
            Event::Closed(why) => {
                self.disconnect();
                if let Some(why) = why {
                    self.tell(why, true);
                }
            }
        }
    }

    fn take_sample(&mut self, at: Instant, m: Measurement) {
        self.state.measured = Some(m);
        let sample = Sample {
            t: at.saturating_duration_since(self.epoch).as_secs_f64(),
            m,
        };
        if let Some(last) = self.samples.back() {
            let hours = (sample.t - last.t) / 3600.0;
            // Nothing is known about the time spent disconnected.
            if hours * 3600.0 < 5.0 {
                self.amp_hours += hours * (m.current + last.m.current) / 2.0;
                self.watt_hours += hours * (m.power + last.m.power) / 2.0;
            }
        }
        if self.samples.len() == MAX_SAMPLES {
            self.samples.pop_front();
        }
        self.samples.push_back(sample);
        if let Some(recorder) = &mut self.recorder
            && let Err(e) = recorder.add(at, m)
        {
            self.recorder = None;
            self.tell(
                format!("Recording stopped, the file could not be written: {e}"),
                true,
            );
        }
    }

    fn connection_bar(&mut self, ui: &mut egui::Ui) {
        let ports = self.ports.lock().unwrap().clone();
        let known = ports.iter().any(|p| p.name == self.settings.port);
        let closed = matches!(self.link, Link::Closed);
        // Choose the likely port without being asked, but never the simulator.
        if closed && !known {
            self.settings.port = ports
                .iter()
                .find(|p| p.likely)
                .map(|p| p.name.clone())
                .unwrap_or_default();
        }
        ui.horizontal(|ui| {
            ui.add_enabled_ui(closed, |ui| {
                let shown = ports
                    .iter()
                    .find(|p| p.name == self.settings.port)
                    .map_or("Choose a port", |p| p.label.as_str());
                egui::ComboBox::from_id_salt("port")
                    .width(260.0)
                    .selected_text(shown)
                    .show_ui(ui, |ui| {
                        for p in &ports {
                            ui.selectable_value(
                                &mut self.settings.port,
                                p.name.clone(),
                                p.label.as_str(),
                            );
                        }
                    });
                if self.settings.port == ports::WIFI {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.settings.bridge_host)
                            .desired_width(105.0)
                            .hint_text("Name or IP"),
                    )
                    .on_hover_text("The bridge's name or IP address on your network");
                    // Only needed to connect, and the bar is short of room after.
                    if closed {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.settings.bridge_password)
                                .desired_width(90.0)
                                .password(true)
                                .hint_text("Password"),
                        )
                        .on_hover_text("BRIDGE_PASSWORD from the firmware's config.h");
                    }
                } else {
                    egui::ComboBox::from_id_salt("baud")
                        .width(95.0)
                        .selected_text(format!("{} baud", self.settings.baud))
                        .show_ui(ui, |ui| {
                            for rate in BAUD_RATES {
                                ui.selectable_value(
                                    &mut self.settings.baud,
                                    rate,
                                    format!("{rate}"),
                                );
                            }
                        })
                        .response
                        .on_hover_text("The RS305P uses 9600");
                }
                ui.add(
                    egui::DragValue::new(&mut self.settings.address)
                        .range(ADDRESS_RANGE)
                        .prefix("Address "),
                )
                .on_hover_text("Supplies leave the factory set to address 1");
            });
            let ready = match self.settings.port.as_str() {
                "" => false,
                ports::WIFI => !self.settings.bridge_host.trim().is_empty(),
                _ => true,
            };
            let busy = self.shutting.as_ref().is_some_and(|t| !t.is_finished());
            if !closed {
                if ui.button("Disconnect").clicked() {
                    self.disconnect();
                }
            } else if ui
                .add_enabled(!busy && ready, egui::Button::new("Connect"))
                .clicked()
            {
                self.connect(ui.ctx(), self.settings.port.clone());
            }
            if busy {
                ui.ctx().request_repaint_after(Duration::from_millis(100));
            }
            match &self.link {
                Link::Closed => ui.weak("Not connected"),
                Link::Opening => ui.weak("Connecting..."),
                Link::Online => ui.colored_label(good_color(ui), "Connected"),
                Link::Lost(why) => ui
                    .colored_label(bad_color(ui), "Not answering, trying again...")
                    .on_hover_text(why),
            };
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let before = self.settings.theme;
                egui::ComboBox::from_id_salt("theme")
                    .width(80.0)
                    .selected_text(match before {
                        egui::ThemePreference::System => "Auto theme",
                        egui::ThemePreference::Light => "Light",
                        egui::ThemePreference::Dark => "Dark",
                    })
                    .show_ui(ui, |ui| {
                        let theme = &mut self.settings.theme;
                        ui.selectable_value(theme, egui::ThemePreference::System, "Auto theme");
                        ui.selectable_value(theme, egui::ThemePreference::Light, "Light");
                        ui.selectable_value(theme, egui::ThemePreference::Dark, "Dark");
                    });
                if self.settings.theme != before {
                    ui.ctx().set_theme(self.settings.theme);
                }
            });
        });
    }

    fn supply_panel(&mut self, ui: &mut egui::Ui) {
        match &self.state.identity {
            Some(id) if !matches!(self.link, Link::Closed) => {
                ui.heading(id.title());
                ui.weak(id.rating());
            }
            _ => {
                ui.heading("No supply");
                ui.weak("Choose a port above, then Connect");
            }
        }
        ui.add_space(4.0);
        let m = self.state.measured;
        let d = self.state.identity.as_ref().map(|id| id.decimals);
        let places = |n: Option<u8>| usize::from(n.unwrap_or(2));
        let (vd, ad, wd) = (
            places(d.map(|d| d.voltage)),
            places(d.map(|d| d.current)),
            places(d.map(|d| d.power)),
        );
        readout(
            ui,
            "Voltage",
            m.map(|m| m.voltage),
            vd,
            "V",
            volts_color(ui),
        );
        readout(ui, "Current", m.map(|m| m.current), ad, "A", amps_color(ui));
        readout(ui, "Power", m.map(|m| m.power), wd, "W", watts_color(ui));
        self.output_state(ui);
        self.output_button(ui);
        ui.add_space(6.0);
        ui.separator();
        self.setpoint_boxes(ui, vd, ad);
        self.protection_boxes(ui, vd, ad, wd);
    }

    fn output_state(&self, ui: &mut egui::Ui) {
        let (text, color) = if let Some(trip) = self.state.tripped.describe()
            && self.online()
        {
            (format!("Tripped: {trip}"), bad_color(ui))
        } else {
            match (self.state.output, self.state.measured, self.state.setpoints) {
                (Some(false), ..) => ("Output off".into(), ui.visuals().weak_text_color()),
                (Some(true), Some(m), Some(s)) if limiting_current(m, s) => {
                    ("Output on, limiting current (CC)".into(), amps_color(ui))
                }
                (Some(true), Some(_), Some(_)) => {
                    ("Output on, holding voltage (CV)".into(), good_color(ui))
                }
                (Some(true), ..) => ("Output on".into(), good_color(ui)),
                _ => ("Output unknown".into(), ui.visuals().weak_text_color()),
            }
        };
        ui.colored_label(color, text);
    }

    fn output_button(&mut self, ui: &mut egui::Ui) {
        let on = self.state.output == Some(true);
        // Off stays available while the supply is not answering, so that it
        // is turned off as soon as it is back.
        let lost = matches!(self.link, Link::Lost(_));
        let (text, fill) = if on || lost {
            ("Turn output off", Color32::from_rgb(0xB3, 0x26, 0x1E))
        } else {
            ("Turn output on", Color32::from_rgb(0x1B, 0x7A, 0x3A))
        };
        let enabled = lost || (self.online() && self.state.output.is_some());
        let mut label = RichText::new(text).size(16.0).strong();
        if enabled {
            label = label.color(Color32::WHITE);
        }
        let mut button = egui::Button::new(label);
        if enabled {
            button = button.fill(fill);
        }
        let size = [ui.available_width(), 42.0];
        let clicked = ui
            .add_enabled_ui(enabled, |ui| ui.add_sized(size, button).clicked())
            .inner;
        if clicked {
            self.send(Command::Output(!(on || lost)));
        }
    }

    fn setpoint_boxes(&mut self, ui: &mut egui::Ui, vd: usize, ad: usize) {
        let limits = self
            .state
            .identity
            .as_ref()
            .filter(|id| id.can_set())
            .and_then(|id| id.limits);
        let running = self.state.progress.is_some();
        let enabled = self.online() && limits.is_some() && !running;
        let (max_v, max_a) = limits.map_or((0.0, 0.0), |l| (l.voltage, l.current));
        ui.add_enabled_ui(enabled, |ui| {
            egui::Grid::new("setpoints").num_columns(3).show(ui, |ui| {
                if entry_row(ui, "Voltage", &mut self.set_voltage, max_v, vd, " V", true) {
                    self.send(Command::Voltage(self.set_voltage.value));
                }
                if entry_row(
                    ui,
                    "Current limit",
                    &mut self.set_current,
                    max_a,
                    ad,
                    " A",
                    true,
                ) {
                    self.send(Command::Current(self.set_current.value));
                }
            });
        });
        if running {
            ui.weak("Set by the running program");
        }
    }

    fn protection_boxes(&mut self, ui: &mut egui::Ui, vd: usize, ad: usize, wd: usize) {
        let limits = self
            .state
            .identity
            .as_ref()
            .filter(|id| id.can_protect())
            .and_then(|id| id.limits);
        let Some(limits) = limits.filter(|_| self.state.protection.is_some()) else {
            return;
        };
        egui::CollapsingHeader::new("Protection limits")
            .default_open(true)
            .show(ui, |ui| {
                ui.add_enabled_ui(self.online(), |ui| {
                    let p = &mut self.protection;
                    let mut save = false;
                    egui::Grid::new("protection").num_columns(3).show(ui, |ui| {
                        let over = 1.1;
                        let (v, a, w) = (
                            limits.voltage * over,
                            limits.current * over,
                            limits.power * over,
                        );
                        save |= entry_row(ui, "Over-voltage", &mut p.voltage, v, vd, " V", false);
                        save |= entry_row(ui, "Over-current", &mut p.current, a, ad, " A", false);
                        save |= entry_row(ui, "Over-power", &mut p.power, w, wd, " W", false);
                    });
                    let edited = p.voltage.edited || p.current.edited || p.power.edited;
                    save |= ui
                        .add_enabled(edited, egui::Button::new("Save limits"))
                        .clicked();
                    if save && edited {
                        let new = Protection {
                            voltage: p.voltage.value,
                            current: p.current.value,
                            power: p.power.value,
                        };
                        for entry in [&mut p.voltage, &mut p.current, &mut p.power] {
                            entry.edited = false;
                        }
                        self.send(Command::Protection(new));
                    }
                });
            });
    }

    fn notice_bar(&mut self, ui: &mut egui::Ui) {
        // Problems stay until dismissed. Good news fades by itself.
        const GOOD_NEWS: Duration = Duration::from_secs(8);
        if let Some(n) = &self.notice
            && !n.bad
        {
            match GOOD_NEWS.checked_sub(n.since.elapsed()) {
                Some(left) => ui.ctx().request_repaint_after(left),
                None => self.notice = None,
            }
        }
        let Some(notice) = &self.notice else { return };
        let color = if notice.bad {
            bad_color(ui)
        } else {
            good_color(ui)
        };
        let mut dismiss = false;
        egui::Panel::bottom("notice").show(ui, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                dismiss = ui.button("Dismiss").clicked();
                ui.add(egui::Label::new(RichText::new(&notice.text).color(color)).wrap());
            });
            ui.add_space(4.0);
        });
        if dismiss {
            self.notice = None;
        }
    }

    /// Closing the window leaves the supply as it is, so ask first if the
    /// output is on.
    fn closing(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().close_requested()) && self.closing != Closing::Yes {
            if self.state.output == Some(true) || matches!(self.link, Link::Lost(_)) {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                if self.closing == Closing::No {
                    self.closing = Closing::Asking;
                }
            } else {
                self.closing = Closing::Yes;
            }
        }
        let mut next = self.closing;
        match self.closing {
            Closing::No | Closing::Yes => {}
            Closing::Asking => {
                egui::Modal::new(egui::Id::unique("closing")).show(ctx, |ui| {
                    ui.set_width(380.0);
                    let lost = matches!(self.link, Link::Lost(_));
                    if lost {
                        ui.heading("The supply is not answering");
                        ui.label(
                            "Its output may still be on. Check the supply itself before you leave.",
                        );
                    } else {
                        ui.heading("The output is on");
                        ui.label("It stays on after RustyDC closes unless you turn it off.");
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if !lost && ui.button("Turn off and close").clicked() {
                            self.send(Command::Output(false));
                            next = Closing::TurningOff(Instant::now());
                        }
                        let leave = if lost {
                            "Close anyway"
                        } else {
                            "Leave on and close"
                        };
                        if ui.button(leave).clicked() {
                            next = Closing::Yes;
                        }
                        if ui.button("Cancel").clicked() {
                            next = Closing::No;
                        }
                    });
                });
            }
            Closing::TurningOff(since) => {
                if self.state.output == Some(false) {
                    next = Closing::Yes;
                } else if since.elapsed() > Duration::from_secs(5)
                    || matches!(self.link, Link::Lost(_))
                {
                    next = Closing::Asking;
                }
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
        if next == Closing::Yes && self.closing != Closing::Yes {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        self.closing = next;
    }

    fn save_settings(&mut self) {
        if self.settings == self.saved_settings {
            return;
        }
        if let Err(e) = self.settings.save() {
            self.log.push(format!("settings could not be saved: {e}"));
        }
        self.saved_settings = self.settings.clone();
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.take_events();
        self.closing(ctx);
        if self.settings_checked.elapsed() > Duration::from_secs(2) {
            self.settings_checked = Instant::now();
            self.save_settings();
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::Panel::top("connection").show(ui, |ui| {
            ui.add_space(5.0);
            self.connection_bar(ui);
            ui.add_space(5.0);
        });
        self.notice_bar(ui);
        egui::Panel::left("supply")
            .resizable(false)
            .exact_size(300.0)
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        ui.add_space(6.0);
                        self.supply_panel(ui);
                    });
            });
        egui::CentralPanel::default().show(ui, |ui| self.tabs(ui));
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_settings();
        self.disconnect();
        if let Some(thread) = self.shutting.take() {
            let _ = thread.join();
        }
    }
}

/// Look for ports in the background, since it can be slow on some systems,
/// so that a supply shows up shortly after it is plugged in.
fn watch_ports(ports: std::sync::Weak<Mutex<Vec<Port>>>, ctx: egui::Context) {
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(Duration::from_secs(2));
            let found = ports::list();
            let Some(ports) = ports.upgrade() else { return };
            let mut ports = ports.lock().unwrap();
            if *ports != found {
                *ports = found;
                ctx.request_repaint();
            }
        }
    });
}

/// The supply does not say which it is doing, so work it out: the current is
/// at its limit and the voltage has fallen short.
fn limiting_current(m: Measurement, s: Setpoints) -> bool {
    s.current > 0.0
        && m.current >= s.current * 0.97 - 0.003
        && m.voltage < s.voltage - (s.voltage * 0.005).max(0.03)
}

fn readout(
    ui: &mut egui::Ui,
    name: &str,
    value: Option<f64>,
    decimals: usize,
    unit: &str,
    color: Color32,
) {
    ui.weak(name);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let text = value.map_or("--".into(), |v| format!("{v:.decimals$}"));
        let size = egui::vec2(215.0, 42.0);
        ui.allocate_ui_with_layout(
            size,
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                ui.set_min_size(size);
                ui.label(RichText::new(text).monospace().size(40.0).color(color));
            },
        );
        ui.label(RichText::new(unit).size(20.0).color(color));
    });
}

/// A labelled number box. Returns true when the value should be sent.
fn entry_row(
    ui: &mut egui::Ui,
    name: &str,
    entry: &mut Entry,
    max: f64,
    decimals: usize,
    unit: &str,
    button: bool,
) -> bool {
    ui.label(name);
    let response = ui.add_sized(
        [96.0, 26.0],
        egui::DragValue::new(&mut entry.value)
            .range(0.0..=max)
            .clamp_existing_to_range(false)
            .speed(10f64.powi(-(decimals.min(2) as i32)))
            .fixed_decimals(decimals)
            .suffix(unit),
    );
    entry.edited |= response.changed();
    let mut send =
        entry.edited && response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    if button {
        send |= ui
            .add_enabled(entry.edited, egui::Button::new("Set"))
            .clicked();
        if send {
            entry.edited = false;
        }
    }
    ui.end_row();
    send
}
