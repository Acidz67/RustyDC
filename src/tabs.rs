//! The tabs on the right: chart, program, presets, recordings, supply, log.

use crate::app::{App, amps_color, bad_color, volts_color, watts_color};
use crate::settings::recordings_folder;
use eframe::egui::{self, Color32, RichText};
use egui_plot::{GridInput, GridMark, HoverPosition, Line, Plot, PlotPoints};
use rustydc::device::{ADDRESS_RANGE, Identity, Limits, Measurement, PRESET_MAX_SECONDS, Preset};
use rustydc::log::Log;
use rustydc::program::{Mode, Step};
use rustydc::record::{self, Sample, Stats, stats, thin};
use rustydc::worker::Command;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Clone, Copy, PartialEq)]
pub enum Tab {
    Chart,
    Program,
    Presets,
    Recordings,
    Supply,
    Obs,
    Log,
}

pub struct ChartView {
    /// Seconds shown, or `None` for everything.
    window: Option<f64>,
    /// When paused, the time the chart is frozen at.
    paused_at: Option<f64>,
    against_voltage: bool,
    show: [bool; 3],
}

impl Default for ChartView {
    fn default() -> Self {
        Self {
            window: Some(60.0),
            paused_at: None,
            against_voltage: false,
            show: [true; 3],
        }
    }
}

const WINDOWS: [(Option<f64>, &str); 6] = [
    (Some(30.0), "Last 30 seconds"),
    (Some(60.0), "Last minute"),
    (Some(300.0), "Last 5 minutes"),
    (Some(1800.0), "Last 30 minutes"),
    (Some(7200.0), "Last 2 hours"),
    (None, "Everything"),
];

#[derive(Default)]
pub struct Recordings {
    files: Option<Vec<PathBuf>>,
    pub stale: bool,
    selected: Option<PathBuf>,
    samples: Vec<Sample>,
    stats: Option<Stats>,
    error: Option<String>,
}

impl Recordings {
    fn select(&mut self, path: PathBuf) {
        self.samples.clear();
        self.error = None;
        match record::load(&path) {
            Ok(samples) if samples.is_empty() => {
                self.error = Some("This recording is empty.".into())
            }
            Ok(samples) => self.samples = samples,
            Err(e) => self.error = Some(e),
        }
        self.stats = stats(&self.samples);
        self.selected = Some(path);
    }
}

type Quantity = (
    &'static str,
    &'static str,
    fn(&Measurement) -> f64,
    fn(&egui::Ui) -> Color32,
);

const QUANTITIES: [Quantity; 3] = [
    ("Voltage", "V", |m| m.voltage, volts_color),
    ("Current", "A", |m| m.current, amps_color),
    ("Power", "W", |m| m.power, watts_color),
];

const PLOT_POINTS: usize = 2000;

fn clock(seconds: f64) -> String {
    let sign = if seconds < -0.05 { "-" } else { "" };
    let tenths = (seconds.abs() * 10.0).round() as u64;
    let (h, m, s) = (tenths / 36_000, tenths / 600 % 60, tenths / 10 % 60);
    let fraction = if tenths % 10 == 0 {
        String::new()
    } else {
        format!(".{}", tenths % 10)
    };
    if h > 0 {
        format!("{sign}{h}:{m:02}:{s:02}{fraction}")
    } else {
        format!("{sign}{m}:{s:02}{fraction}")
    }
}

/// About four evenly spaced marks. The default uses powers of ten only, which
/// leaves a scale of 0 to 8 with a single label.
fn even_marks(grid: GridInput) -> Vec<GridMark> {
    let (low, high) = grid.bounds;
    let rough = (high - low) / 4.0;
    if !rough.is_finite() || rough <= 0.0 {
        return vec![];
    }
    let power = 10f64.powf(rough.log10().floor());
    let step_size = [1.0, 2.0, 5.0, 10.0]
        .map(|n| n * power)
        .into_iter()
        .find(|s| *s >= rough)
        .unwrap_or(rough);
    let first = (low / step_size).ceil() as i64;
    let last = (high / step_size).floor() as i64;
    (first..=last)
        .map(|i| GridMark {
            value: i as f64 * step_size,
            step_size,
        })
        .collect()
}

/// Voltage, current and power above each other, sharing a time axis.
/// `range` is given while live, when the chart scrolls by itself.
fn time_plots<'a>(
    ui: &mut egui::Ui,
    id: &str,
    samples: impl ExactSizeIterator<Item = &'a Sample> + Clone,
    origin: f64,
    range: Option<(f64, f64)>,
    show: [bool; 3],
) {
    let count = show.iter().filter(|s| **s).count().max(1);
    let gap = ui.spacing().item_spacing.y;
    let height = ((ui.available_height() - gap * count as f32) / count as f32).max(90.0);
    let group = egui::Id::unique((id, "axis"));
    for (i, (name, unit, get, color)) in QUANTITIES.into_iter().enumerate() {
        if !show[i] {
            continue;
        }
        let points = thin(
            samples.clone().map(|s| [s.t - origin, get(&s.m)]),
            PLOT_POINTS,
        );
        let color = color(ui);
        let live = range.is_some();
        Plot::new((id, name))
            .height(height)
            .link_axis(group, [true, false])
            .link_cursor(group, [true, false])
            .include_y(0.0)
            // Without this a flat zero is drawn on a scale of -30 to 30.
            .include_y(0.1)
            .grid_color(ui.visuals().weak_text_color())
            .allow_drag([!live, false])
            .allow_zoom([!live, false])
            .allow_scroll([!live, false])
            .allow_boxed_zoom(false)
            .y_axis_min_width(48.0)
            .y_axis_label(format!("{name} ({unit})"))
            .y_grid_spacer(even_marks)
            .y_axis_formatter(|mark, _| {
                let decimals = (-mark.step_size.log10()).ceil().max(0.0) as usize;
                format!("{:.decimals$}", mark.value)
            })
            .x_axis_formatter(|mark, _| clock(mark.value))
            .label_formatter(move |hover| {
                let (HoverPosition::NearDataPoint { position: p, .. }
                | HoverPosition::Elsewhere { position: p }) = hover;
                Some(format!("{}\n{:.3} {unit}", clock(p.x), p.y))
            })
            .show(ui, |plot| {
                if let Some((from, to)) = range {
                    plot.set_plot_bounds_x(from..=to);
                }
                plot.line(
                    Line::new(name, PlotPoints::from(points))
                        .color(color)
                        .width(1.6),
                );
            });
    }
}

fn stats_table(ui: &mut egui::Ui, id: &str, s: &Stats) {
    egui::Grid::new(id)
        .num_columns(4)
        .spacing([22.0, 3.0])
        .show(ui, |ui| {
            ui.label("");
            for title in ["Lowest", "Average", "Highest"] {
                ui.weak(title);
            }
            ui.end_row();
            for ((name, unit, _, color), r) in
                QUANTITIES.into_iter().zip([s.voltage, s.current, s.power])
            {
                ui.colored_label(color(ui), name);
                for value in [r.min, r.mean, r.max] {
                    ui.monospace(format!("{value:.3} {unit}"));
                }
                ui.end_row();
            }
        });
}

/// Keeps the range valid while the limits are unknown.
fn number<'a>(value: &'a mut f64, max: f64, decimals: usize, unit: &'a str) -> egui::DragValue<'a> {
    egui::DragValue::new(value)
        .range(0.0..=max)
        .clamp_existing_to_range(false)
        .speed(0.05)
        .max_decimals(decimals)
        .suffix(unit)
}

/// The largest supply in the family, used for editing while disconnected.
/// A program is checked against the real limits before it runs.
const ANY_LIMITS: Limits = Limits {
    voltage: 220.0,
    current: 60.0,
    power: 1800.0,
};

enum Edit {
    Up(usize),
    Down(usize),
    Copy(usize),
    Remove(usize),
}

impl App {
    pub fn tabs(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            for (tab, name) in [
                (Tab::Chart, "Chart"),
                (Tab::Program, "Program"),
                (Tab::Presets, "Presets"),
                (Tab::Recordings, "Recordings"),
                (Tab::Supply, "Supply"),
                (Tab::Obs, "OBS"),
                (Tab::Log, "Log"),
            ] {
                ui.selectable_value(&mut self.tab, tab, RichText::new(name).size(15.0));
            }
        });
        ui.separator();
        match self.tab {
            Tab::Chart => self.chart_tab(ui),
            Tab::Program => self.program_tab(ui),
            Tab::Presets => self.presets_tab(ui),
            Tab::Recordings => self.recordings_tab(ui),
            Tab::Supply => self.supply_tab(ui),
            Tab::Obs => self.obs_tab(ui),
            Tab::Log => self.log_tab(ui),
        }
    }

    fn chart_tab(&mut self, ui: &mut egui::Ui) {
        let latest = self.samples.back().map_or(0.0, |s| s.t);
        ui.horizontal_wrapped(|ui| {
            let text = WINDOWS
                .iter()
                .find(|w| w.0 == self.chart.window)
                .map_or("", |w| w.1);
            egui::ComboBox::from_id_salt("window")
                .width(140.0)
                .selected_text(text)
                .show_ui(ui, |ui| {
                    for (window, name) in WINDOWS {
                        ui.selectable_value(&mut self.chart.window, window, name);
                    }
                });
            let mut paused = self.chart.paused_at.is_some();
            if ui
                .toggle_value(&mut paused, "Pause")
                .on_hover_text("Freeze the chart to scroll and zoom. Readings carry on.")
                .changed()
            {
                self.chart.paused_at = paused.then_some(latest);
            }
            if ui.button("Clear").clicked() {
                self.clear_chart();
                self.chart.paused_at = None;
            }
            if ui
                .add_enabled(!self.samples.is_empty(), egui::Button::new("Save chart"))
                .on_hover_text("Save everything since the last Clear as a CSV file")
                .clicked()
            {
                let samples: Vec<Sample> = self.samples.iter().copied().collect();
                match record::save(&recordings_folder(), &samples) {
                    Ok(path) => self.tell(format!("Chart saved to {}", path.display()), false),
                    Err(e) => self.tell(format!("The chart could not be saved: {e}"), true),
                }
                self.recordings.stale = true;
            }
            ui.separator();
            if let Some(rows) = self.recorder.as_ref().map(|r| r.rows) {
                if ui
                    .button(RichText::new("Stop recording").color(bad_color(ui)))
                    .clicked()
                {
                    self.stop_recording();
                }
                ui.weak(format!("{rows} rows"));
            } else {
                if ui
                    .add_enabled(self.online(), egui::Button::new("Record"))
                    .clicked()
                {
                    self.start_recording();
                }
                ui.checkbox(&mut self.settings.record_only_changes, "Only changes")
                    .on_hover_text("Leave out readings that are the same as the one before");
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.chart.against_voltage, false, "Over time");
            ui.selectable_value(
                &mut self.chart.against_voltage,
                true,
                "Current against voltage",
            );
            if !self.chart.against_voltage {
                ui.separator();
                for ((name, ..), show) in QUANTITIES.iter().zip(&mut self.chart.show) {
                    ui.checkbox(show, *name);
                }
            }
            ui.separator();
            ui.label(format!(
                "{:.1} mAh, {:.3} Wh",
                self.amp_hours * 1000.0,
                self.watt_hours
            ))
            .on_hover_text("Delivered since the last Clear");
        });

        let end = self.chart.paused_at.unwrap_or(latest);
        let first = self.samples.front().map_or(0.0, |s| s.t);
        let from = self.chart.window.map_or(first, |w| end - w);
        let a = self.samples.partition_point(|s| s.t < from);
        let b = self.samples.partition_point(|s| s.t <= end);
        let visible = self.samples.range(a..b);

        if self.samples.is_empty() {
            ui.centered_and_justified(|ui| {
                ui.weak("Readings appear here once a supply is connected.")
            });
        } else if self.chart.against_voltage {
            // Plotted in the order measured, so it cannot be thinned by
            // position; every nth reading is enough for its shape.
            let every = visible.len().div_ceil(5000).max(1);
            let points: Vec<[f64; 2]> = visible
                .step_by(every)
                .map(|s| [s.m.voltage, s.m.current])
                .collect();
            let color = amps_color(ui);
            Plot::new("against")
                .include_x(0.0)
                .include_y(0.0)
                .x_axis_label("Voltage (V)")
                .y_axis_label("Current (A)")
                .show(ui, |plot| {
                    plot.line(
                        Line::new("", PlotPoints::from(points))
                            .color(color)
                            .width(1.6),
                    );
                });
        } else {
            let start = self.chart.window.map_or(first - end, |w| -w);
            let live = self.chart.paused_at.is_none();
            let range = live.then_some((start.min(-1.0), 0.0));
            time_plots(ui, "live", visible, end, range, self.chart.show);
        }
    }

    fn program_tab(&mut self, ui: &mut egui::Ui) {
        let limits = self
            .state
            .identity
            .as_ref()
            .and_then(|id| id.limits)
            .unwrap_or(ANY_LIMITS);
        let progress = self.state.progress;
        let running = progress.is_some();
        self.program_files(ui, running);
        ui.add_space(4.0);

        let bottom = 118.0;
        egui::ScrollArea::both()
            .max_height((ui.available_height() - bottom).max(120.0))
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.add_enabled_ui(!running, |ui| {
                    let steps = &mut self.settings.program.steps;
                    let mut edit = None;
                    let powered = steps.iter().any(|s| s.mode.holds_power());
                    egui::Grid::new("steps")
                        .striped(true)
                        .spacing([10.0, 6.0])
                        .show(ui, |ui| {
                            ui.weak("Step");
                            ui.label("");
                            for title in ["What to set", "Voltage", "Current", "For"] {
                                ui.weak(title);
                            }
                            if powered {
                                ui.weak("Power");
                                ui.weak("Within")
                                    .on_hover_text("No correction is made inside this");
                                ui.weak("Adjust by");
                                ui.weak("Every");
                            }
                            ui.end_row();
                            let count = steps.len();
                            for (i, step) in steps.iter_mut().enumerate() {
                                let current = progress.is_some_and(|p| p.step == i);
                                ui.horizontal(|ui| {
                                    ui.checkbox(&mut step.enabled, "");
                                    let text = RichText::new(format!("{}", i + 1));
                                    ui.label(if current {
                                        text.strong().underline()
                                    } else {
                                        text
                                    });
                                });
                                // Beside the number, so that it stays in view when
                                // the power columns make the table wide.
                                ui.menu_button("Edit", |ui| {
                                    for (name, possible, action) in [
                                        ("Move up", i > 0, Edit::Up(i)),
                                        ("Move down", i + 1 < count, Edit::Down(i)),
                                        ("Duplicate", true, Edit::Copy(i)),
                                        ("Remove", count > 1, Edit::Remove(i)),
                                    ] {
                                        if ui
                                            .add_enabled(possible, egui::Button::new(name))
                                            .clicked()
                                        {
                                            edit = Some(action);
                                        }
                                    }
                                });
                                step_cells(ui, i, step, limits, powered);
                                ui.end_row();
                            }
                        });
                    match edit {
                        Some(Edit::Up(i)) => steps.swap(i, i - 1),
                        Some(Edit::Down(i)) => steps.swap(i, i + 1),
                        Some(Edit::Copy(i)) => steps.insert(i + 1, steps[i].clone()),
                        Some(Edit::Remove(i)) => {
                            steps.remove(i);
                        }
                        None => {}
                    }
                    if ui.button("Add step").clicked() {
                        steps.push(steps.last().cloned().unwrap_or_default());
                    }
                });
            });

        ui.separator();
        let program = &mut self.settings.program;
        ui.add_enabled_ui(!running, |ui| {
            ui.horizontal(|ui| {
                ui.label("Run the steps");
                let suffix = if program.repeats == 1 {
                    " time"
                } else {
                    " times"
                };
                ui.add(
                    egui::DragValue::new(&mut program.repeats)
                        .range(1..=100_000)
                        .suffix(suffix),
                );
                ui.checkbox(&mut program.off_at_end, "Turn the output off at the end");
                ui.weak(format!("Takes {}", clock(program.total_seconds())));
            });
        });
        let can_set = self.state.identity.as_ref().is_some_and(|id| id.can_set());
        ui.horizontal(|ui| {
            if let Some(p) = progress {
                if ui.button("Stop program").clicked() {
                    self.send(Command::StopProgram);
                }
                ui.label(format!(
                    "Step {} of {}, pass {} of {}, {} left in this step",
                    p.step + 1,
                    self.settings.program.steps.len(),
                    p.repeat,
                    self.settings.program.repeats,
                    clock(p.step_remaining.as_secs_f64().ceil()),
                ));
            } else {
                let ready = self.online() && can_set;
                if ui
                    .add_enabled(ready, egui::Button::new("Run and turn output on"))
                    .on_disabled_hover_text("Connect a programmable supply first")
                    .clicked()
                {
                    match self.settings.program.validate(limits) {
                        Ok(()) => self.send(Command::RunProgram(self.settings.program.clone())),
                        Err(why) => self.tell(why, true),
                    }
                }
            }
        });
    }

    fn program_files(&mut self, ui: &mut egui::Ui, running: bool) {
        ui.add_enabled_ui(!running, |ui| {
            ui.horizontal(|ui| {
                ui.label("Name");
                ui.add(egui::TextEdit::singleline(&mut self.program_name).desired_width(180.0));
                let name = self.program_name.trim().to_owned();
                let exists = self.settings.saved_programs.contains_key(&name);
                let save = if exists { "Replace" } else { "Save" };
                if ui
                    .add_enabled(!name.is_empty(), egui::Button::new(save))
                    .clicked()
                {
                    self.settings
                        .saved_programs
                        .insert(name.clone(), self.settings.program.clone());
                    self.tell(format!("Program \"{name}\" saved."), false);
                }
                if exists && ui.button("Delete").clicked() {
                    self.settings.saved_programs.remove(&name);
                }
                if !self.settings.saved_programs.is_empty() {
                    egui::ComboBox::from_id_salt("saved")
                        .width(180.0)
                        .selected_text("Open a saved program")
                        .show_ui(ui, |ui| {
                            for (name, program) in &self.settings.saved_programs {
                                if ui.selectable_label(false, name).clicked() {
                                    self.program_name.clone_from(name);
                                    self.settings.program = program.clone();
                                }
                            }
                        });
                }
            });
        });
    }

    fn presets_tab(&mut self, ui: &mut egui::Ui) {
        let id = self.state.identity.as_ref().filter(|_| self.online());
        let Some(id) = id else {
            ui.weak("Connect a supply to see the presets stored in it.");
            return;
        };
        let (Some(limits), true) = (id.limits, id.has_presets()) else {
            ui.weak("This supply does not store presets.");
            return;
        };
        let can_set = id.can_set() && self.state.progress.is_none();
        let (vd, ad) = (
            usize::from(id.decimals.voltage),
            usize::from(id.decimals.current),
        );
        if !self.state.presets_requested {
            self.state.presets_requested = true;
            self.send(Command::ReadPresets);
        }
        let key = names_key(id, self.settings.address);
        let mut names = self
            .settings
            .preset_names
            .get(&key)
            .cloned()
            .unwrap_or_default();
        let names_before = names.clone();
        // Raising a live output could damage whatever is connected.
        let raises = |p: &Preset| {
            self.state.output != Some(false)
                && self
                    .state
                    .setpoints
                    .is_none_or(|now| p.voltage > now.voltage)
        };
        let mut commands = vec![];
        if let (Some(edits), Some(stored)) = (&mut self.preset_edits, &self.state.presets) {
            egui::Grid::new("presets")
                .striped(true)
                .spacing([14.0, 8.0])
                .show(ui, |ui| {
                    for title in ["", "Name", "Voltage", "Current", "Time", "In list", "", ""] {
                        ui.weak(title);
                    }
                    ui.end_row();
                    for (i, (edit, stored)) in edits.iter_mut().zip(stored).enumerate() {
                        ui.strong(format!("M{}", i + 1));
                        ui.add_sized(
                            [170.0, 26.0],
                            egui::TextEdit::singleline(&mut names[i])
                                .hint_text("Add a name")
                                .char_limit(40),
                        );
                        ui.add(number(&mut edit.voltage, limits.voltage, vd, " V"));
                        ui.add(number(&mut edit.current, limits.current, ad, " A"));
                        ui.add(
                            egui::DragValue::new(&mut edit.seconds)
                                .range(0..=PRESET_MAX_SECONDS)
                                .suffix(" s"),
                        );
                        ui.checkbox(&mut edit.enabled, "");
                        if ui
                            .add_enabled(edit != stored, egui::Button::new("Save to supply"))
                            .clicked()
                        {
                            commands.push(Command::WritePreset(i, *edit));
                        }
                        if ui
                            .add_enabled(can_set, egui::Button::new("Use now"))
                            .on_hover_text(
                                "Set this voltage and current. The output stays as it is.",
                            )
                            .clicked()
                        {
                            if raises(edit) {
                                let name = names[i].trim();
                                let title = if name.is_empty() {
                                    format!("M{}", i + 1)
                                } else {
                                    format!("M{}, {name}", i + 1)
                                };
                                self.preset_to_confirm = Some((title, *edit));
                            } else {
                                commands.extend(use_preset(edit));
                            }
                        }
                        ui.end_row();
                    }
                });
        } else {
            ui.weak("Reading presets...");
        }
        ui.add_space(6.0);
        if ui.button("Read again").clicked() {
            self.preset_edits = None;
            self.state.presets = None;
            commands.push(Command::ReadPresets);
        }
        ui.weak("Names are kept on this computer. The supply itself only shows M1 to M6.");
        ui.weak("Time and In list are for the supply's own list mode, started on its front panel.");
        if names != names_before {
            self.settings.preset_names.insert(key, names);
        }
        if let Some((title, preset)) = &self.preset_to_confirm {
            let mut answer = None;
            egui::Modal::new(egui::Id::unique("use preset")).show(ui.ctx(), |ui| {
                ui.set_width(380.0);
                ui.heading("The output is on");
                ui.label(format!(
                    "Using {title} raises it to {:.vd$} V, {:.ad$} A straight away. Check that \
                     what is connected can take that.",
                    preset.voltage, preset.current,
                ));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Use it").clicked() {
                        answer = Some(true);
                    }
                    if ui.button("Cancel").clicked() {
                        answer = Some(false);
                    }
                });
            });
            if answer == Some(true) {
                commands.extend(use_preset(preset));
            }
            if answer.is_some() {
                self.preset_to_confirm = None;
            }
        }
        for command in commands {
            self.send(command);
        }
    }

    fn recordings_tab(&mut self, ui: &mut egui::Ui) {
        let folder = recordings_folder();
        if self.recordings.files.is_none() || self.recordings.stale {
            self.recordings.files = Some(record::list(&folder));
            self.recordings.stale = false;
        }
        ui.horizontal(|ui| {
            if ui.button("Refresh").clicked() {
                self.recordings.stale = true;
            }
            if ui.button("Open folder").clicked() {
                let opened =
                    std::fs::create_dir_all(&folder).and_then(|()| open::that_detached(&folder));
                if let Err(e) = opened {
                    self.tell(format!("The folder could not be opened: {e}"), true);
                }
            }
            ui.weak(folder.display().to_string());
        });
        let mut chosen = None;
        egui::Panel::left("recording list")
            .default_size(220.0)
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        let files = self.recordings.files.as_deref().unwrap_or_default();
                        if files.is_empty() {
                            ui.weak("No recordings yet. Press Record on the Chart tab.");
                        }
                        for path in files {
                            let name = path.file_stem().unwrap_or_default().to_string_lossy();
                            let selected = self.recordings.selected.as_ref() == Some(path);
                            if ui.selectable_label(selected, name).clicked() {
                                chosen = Some(path.clone());
                            }
                        }
                    });
            });
        if let Some(path) = chosen {
            self.recordings.select(path);
        }
        egui::CentralPanel::default().show(ui, |ui| {
            let r = &self.recordings;
            if let Some(error) = &r.error {
                ui.colored_label(bad_color(ui), error);
            } else if let (Some(stats), Some(path)) = (&r.stats, &r.selected) {
                ui.horizontal(|ui| {
                    stats_table(ui, "recording stats", stats);
                    ui.separator();
                    ui.vertical(|ui| {
                        ui.label(format!("Length {}", clock(stats.seconds)));
                        ui.label(format!("{:.1} mAh", stats.amp_hours * 1000.0));
                        ui.label(format!("{:.3} Wh", stats.watt_hours));
                        ui.label(format!("{} rows", r.samples.len()));
                    });
                });
                // A fresh id per file, so each opens zoomed to fit.
                let id = path.display().to_string();
                time_plots(ui, &id, r.samples.iter(), 0.0, None, [true; 3]);
            } else {
                ui.weak("Choose a recording to see it.");
            }
        });
    }

    fn supply_tab(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("Take a reading every");
            let interval = &mut self.settings.interval_ms;
            let response = ui.add(
                egui::DragValue::new(interval)
                    .range(50..=60_000)
                    .suffix(" ms"),
            );
            if response.changed() {
                self.send(Command::Interval(Duration::from_millis(
                    self.settings.interval_ms,
                )));
            }
        });
        ui.separator();
        let Some(id) = self.state.identity.as_ref().filter(|_| self.online()) else {
            ui.weak("Connect a supply to see its details and settings.");
            return;
        };
        egui::Grid::new("identity")
            .num_columns(2)
            .spacing([20.0, 5.0])
            .show(ui, |ui| {
                for (name, value) in [
                    ("Model", format!("{} ({})", id.title(), id.model)),
                    ("Rating", id.rating()),
                    ("Class", format!("{}, {}", id.class_id, id.class.name)),
                    (
                        "Resolution",
                        format!(
                            "{} V, {} A, {} W",
                            10f64.powi(-i32::from(id.decimals.voltage)),
                            10f64.powi(-i32::from(id.decimals.current)),
                            10f64.powi(-i32::from(id.decimals.power)),
                        ),
                    ),
                ] {
                    ui.weak(name);
                    ui.label(value);
                    ui.end_row();
                }
            });
        ui.separator();
        ui.horizontal(|ui| {
            ui.label("Buzzer");
            for (name, on) in [("Turn on", true), ("Turn off", false)] {
                if ui.button(name).clicked() {
                    self.send(Command::Buzzer(on));
                }
            }
        });
        ui.separator();
        ui.label("Address");
        ui.weak(
            "Only needed when several supplies share one line. A supply with a changed address \
             will not answer other software until that software is told the new one.",
        );
        ui.horizontal(|ui| {
            ui.add(egui::DragValue::new(&mut self.new_address).range(ADDRESS_RANGE));
            let changed = self.new_address != self.settings.address;
            let off = self.state.output == Some(false);
            if ui
                .add_enabled(
                    changed && off,
                    egui::Button::new("Change the supply's address"),
                )
                .on_disabled_hover_text("Choose a different address, and turn the output off")
                .clicked()
            {
                self.send(Command::Address(self.new_address));
            }
        });
    }

    fn obs_tab(&mut self, ui: &mut egui::Ui) {
        ui.label("Show the live volts and amps in OBS Studio, on this computer.");
        ui.add_space(4.0);
        if ui
            .checkbox(&mut self.settings.overlay_on, "Turn on the OBS source")
            .changed()
        {
            if self.settings.overlay_on {
                self.start_overlay();
            } else {
                self.overlay = None;
            }
        }
        let style = &mut self.settings.overlay_style;
        let before = *style;
        ui.checkbox(&mut style.show_watts, "Show power too");
        ui.checkbox(&mut style.background, "Dark background behind the figures");
        if *style != before {
            self.live.set_style(*style);
        }
        ui.add_enabled_ui(self.overlay.is_none(), |ui| {
            ui.horizontal(|ui| {
                ui.label("Port");
                ui.add(egui::DragValue::new(&mut self.settings.overlay_port).range(1024..=65535))
                    .on_hover_text("Only change this if another program already uses it");
            });
        });
        ui.separator();
        let Some(url) = self.overlay.as_ref().map(|o| o.url()) else {
            ui.weak("Turn it on to get the address for OBS.");
            return;
        };
        ui.horizontal(|ui| {
            ui.label("Address");
            ui.add(egui::Label::new(RichText::new(&url).monospace().size(16.0)).selectable(true));
            if ui.button("Copy").clicked() {
                ui.ctx().copy_text(url.clone());
            }
            if ui.button("Preview").clicked()
                && let Err(e) = open::that_detached(&url)
            {
                self.tell(format!("The browser could not be opened: {e}"), true);
            }
        });
        ui.add_space(4.0);
        ui.label("1.  In OBS, under Sources, press + and choose Browser.");
        ui.label("2.  Paste the address into URL.");
        ui.label("3.  Set Width to 700 and Height to 120, then press OK.");
        ui.add_space(4.0);
        ui.weak("Keep RustyDC open while you stream. It can be minimised.");
        ui.weak("The page can only show readings. Nothing can control the supply through it.");
    }

    fn log_tab(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let mut polls = self.log.include_polls();
            if ui
                .checkbox(&mut polls, "Include routine readings")
                .on_hover_text("These fill the log within a few minutes")
                .changed()
            {
                self.log.set_include_polls(polls);
            }
            if ui.button("Clear").clicked() {
                self.log.clear();
            }
            if ui.button("Save log").clicked() {
                match save_log(&self.log) {
                    Ok(path) => self.tell(format!("Log saved to {}", path.display()), false),
                    Err(e) => self.tell(format!("The log could not be saved: {e}"), true),
                }
            }
        });
        let height = ui.text_style_height(&egui::TextStyle::Monospace);
        egui::ScrollArea::both()
            .auto_shrink(false)
            .stick_to_bottom(true)
            .show_rows(ui, height, self.log.len(), |ui, rows| {
                for line in self.log.slice(rows) {
                    ui.add(egui::Label::new(RichText::new(line).monospace()).extend());
                }
            });
    }
}

fn use_preset(preset: &Preset) -> [Command; 2] {
    [
        Command::Current(preset.current),
        Command::Voltage(preset.voltage),
    ]
}

/// Supplies have no serial number, so model and address must do.
pub fn names_key(id: &Identity, address: u8) -> String {
    format!("{}{} at {address}", id.class_id, id.model)
}

fn save_log(log: &Log) -> std::io::Result<PathBuf> {
    let folder = recordings_folder();
    std::fs::create_dir_all(&folder)?;
    let name = chrono::Local::now()
        .format("RustyDC log %Y-%m-%d %H-%M-%S.txt")
        .to_string();
    let path = folder.join(name);
    std::fs::write(&path, log.slice(0..usize::MAX).join("\n"))?;
    Ok(path)
}

/// Cells that do not apply to the chosen mode are left as a dash.
fn step_cells(ui: &mut egui::Ui, i: usize, step: &mut Step, limits: Limits, powered: bool) {
    egui::ComboBox::from_id_salt(("mode", i))
        .width(210.0)
        .selected_text(step.mode.label())
        .show_ui(ui, |ui| {
            for mode in Mode::ALL {
                ui.selectable_value(&mut step.mode, mode, mode.label());
            }
        });
    let mode = step.mode;
    let holds = mode.holds_power();
    let mut cell = |used: bool, widget: egui::DragValue<'_>| {
        if used {
            ui.add(widget);
        } else {
            ui.weak("-");
        }
    };
    let prefix = if holds { "up to " } else { "" };
    cell(
        mode != Mode::CurrentOnly,
        number(&mut step.voltage, limits.voltage, 3, " V").prefix(prefix),
    );
    cell(
        mode != Mode::VoltageOnly,
        number(&mut step.current, limits.current, 3, " A").prefix(prefix),
    );
    cell(true, number(&mut step.seconds, 2_592_000.0, 1, " s"));
    if powered {
        let unit = if mode == Mode::PowerByCurrent {
            " A"
        } else {
            " V"
        };
        cell(holds, number(&mut step.power, limits.power, 3, " W"));
        cell(holds, number(&mut step.tolerance, limits.power, 3, " W"));
        cell(holds, number(&mut step.increment, limits.voltage, 3, unit));
        cell(holds, number(&mut step.adjust_seconds, 3600.0, 1, " s"));
    }
}
