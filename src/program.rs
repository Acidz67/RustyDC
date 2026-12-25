//! Timed output programs: a list of steps the supply is taken through.

use crate::device::{Limits, Measurement};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Mode {
    VoltageAndCurrent,
    VoltageOnly,
    CurrentOnly,
    /// Hold a power by moving the voltage. The current stays at its limit.
    PowerByVoltage,
    /// Hold a power by moving the current. The voltage stays at its limit.
    PowerByCurrent,
}

impl Mode {
    pub const ALL: [Mode; 5] = [
        Mode::VoltageAndCurrent,
        Mode::VoltageOnly,
        Mode::CurrentOnly,
        Mode::PowerByVoltage,
        Mode::PowerByCurrent,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Mode::VoltageAndCurrent => "Voltage and current",
            Mode::VoltageOnly => "Voltage only",
            Mode::CurrentOnly => "Current only",
            Mode::PowerByVoltage => "Constant power, vary voltage",
            Mode::PowerByCurrent => "Constant power, vary current",
        }
    }

    pub fn holds_power(self) -> bool {
        matches!(self, Mode::PowerByVoltage | Mode::PowerByCurrent)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Step {
    pub enabled: bool,
    pub mode: Mode,
    /// The voltage to set. When holding power, the most it may use.
    pub voltage: f64,
    /// The current to set. When holding power, the most it may use.
    pub current: f64,
    pub seconds: f64,
    /// Target when holding power, in watts.
    pub power: f64,
    /// How far off the target may drift before it is corrected, in watts.
    pub tolerance: f64,
    /// Size of each correction, in volts or amps.
    pub increment: f64,
    /// Time between corrections.
    pub adjust_seconds: f64,
}

impl Default for Step {
    fn default() -> Self {
        Self {
            enabled: true,
            mode: Mode::VoltageAndCurrent,
            voltage: 5.0,
            current: 1.0,
            seconds: 10.0,
            power: 5.0,
            tolerance: 0.2,
            increment: 0.05,
            adjust_seconds: 0.5,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Program {
    pub steps: Vec<Step>,
    pub repeats: u32,
    /// Turn the output off after the last step.
    pub off_at_end: bool,
}

impl Default for Program {
    fn default() -> Self {
        Self {
            steps: vec![Step::default()],
            repeats: 1,
            off_at_end: true,
        }
    }
}

const MAX_SECONDS: f64 = 30.0 * 24.0 * 3600.0;

impl Program {
    pub fn total_seconds(&self) -> f64 {
        let once: f64 = self
            .steps
            .iter()
            .filter(|s| s.enabled)
            .map(|s| s.seconds)
            .sum();
        once * f64::from(self.repeats)
    }

    /// Check every step before anything is sent, so that a program cannot
    /// fail halfway through because of a value that was wrong all along.
    pub fn validate(&self, limits: Limits) -> Result<(), String> {
        if !self.steps.iter().any(|s| s.enabled) {
            return Err("The program has no enabled steps.".into());
        }
        if self.repeats == 0 {
            return Err("The program must run at least once.".into());
        }
        for (i, s) in self.steps.iter().enumerate().filter(|(_, s)| s.enabled) {
            let check = |what: &str, value: f64, min: f64, max: f64| {
                if value.is_finite() && (min..=max).contains(&value) {
                    Ok(())
                } else {
                    Err(format!(
                        "Step {}: {what} must be between {min} and {max}.",
                        i + 1
                    ))
                }
            };
            check("duration", s.seconds, 0.1, MAX_SECONDS)?;
            if s.mode != Mode::CurrentOnly {
                check("voltage", s.voltage, 0.0, limits.voltage)?;
            }
            if s.mode != Mode::VoltageOnly {
                check("current", s.current, 0.0, limits.current)?;
            }
            if s.mode.holds_power() {
                check("power", s.power, 0.0, limits.power)?;
                check("tolerance", s.tolerance, 0.0, limits.power)?;
                check("time between corrections", s.adjust_seconds, 0.1, 3600.0)?;
                let max = if s.mode == Mode::PowerByVoltage {
                    limits.voltage
                } else {
                    limits.current
                };
                check("correction size", s.increment, 0.001, max)?;
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    SetVoltage(f64),
    SetCurrent(f64),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Progress {
    /// Position in `Program::steps`.
    pub step: usize,
    pub repeat: u32,
    pub step_remaining: Duration,
}

/// Walks through a program. It holds no connection and never sleeps: the
/// caller says what time it is and what the supply measures, and is told what
/// to change.
pub struct Runner {
    program: Program,
    step: usize,
    repeat: u32,
    step_started: Instant,
    /// `None` until the step's opening settings have been given out.
    adjusted: Option<Instant>,
}

impl Runner {
    /// `None` if there is no enabled step to start on.
    pub fn new(program: Program, now: Instant) -> Option<Self> {
        let step = program.steps.iter().position(|s| s.enabled)?;
        Some(Self {
            program,
            step,
            repeat: 1,
            step_started: now,
            adjusted: None,
        })
    }

    pub fn off_at_end(&self) -> bool {
        self.program.off_at_end
    }

    pub fn progress(&self, now: Instant) -> Progress {
        let length = Duration::from_secs_f64(self.program.steps[self.step].seconds);
        Progress {
            step: self.step,
            repeat: self.repeat,
            step_remaining: length.saturating_sub(now - self.step_started),
        }
    }

    /// `None` once the program is over.
    pub fn tick(&mut self, now: Instant, measured: Measurement) -> Option<Vec<Action>> {
        let length = Duration::from_secs_f64(self.program.steps[self.step].seconds);
        if now - self.step_started >= length {
            self.advance(length, now)?;
        }
        let step = &self.program.steps[self.step];
        let Some(adjusted) = self.adjusted else {
            self.adjusted = Some(now);
            return Some(opening(step, measured));
        };
        if step.mode.holds_power() && now - adjusted >= Duration::from_secs_f64(step.adjust_seconds)
        {
            self.adjusted = Some(now);
            return Some(correction(step, measured).into_iter().collect());
        }
        Some(vec![])
    }

    fn advance(&mut self, length: Duration, now: Instant) -> Option<()> {
        let steps = &self.program.steps;
        self.step = match (self.step + 1..steps.len()).find(|&i| steps[i].enabled) {
            Some(next) => next,
            None if self.repeat < self.program.repeats => {
                self.repeat += 1;
                steps.iter().position(|s| s.enabled)?
            }
            None => return None,
        };
        // Count from when the step should have ended so that small delays do
        // not add up over a long program. After a long stall, start afresh
        // rather than racing through steps to catch up.
        let due = self.step_started + length;
        self.step_started = if now - due < Duration::from_secs(1) {
            due
        } else {
            now
        };
        self.adjusted = None;
        Some(())
    }
}

fn opening(step: &Step, measured: Measurement) -> Vec<Action> {
    match step.mode {
        // Current first, so a new voltage never meets the old current limit.
        Mode::VoltageAndCurrent => {
            vec![
                Action::SetCurrent(step.current),
                Action::SetVoltage(step.voltage),
            ]
        }
        Mode::VoltageOnly => vec![Action::SetVoltage(step.voltage)],
        Mode::CurrentOnly => vec![Action::SetCurrent(step.current)],
        // Start from where the output already is, which is zero when it is
        // off, and climb towards the target from there.
        Mode::PowerByVoltage => vec![
            Action::SetVoltage(measured.voltage.min(step.voltage)),
            Action::SetCurrent(step.current),
        ],
        Mode::PowerByCurrent => vec![
            Action::SetCurrent(measured.current.min(step.current)),
            Action::SetVoltage(step.voltage),
        ],
    }
}

fn correction(step: &Step, measured: Measurement) -> Option<Action> {
    let error = step.power - measured.power;
    if error.abs() <= step.tolerance {
        return None;
    }
    let change = step.increment.copysign(error);
    Some(match step.mode {
        Mode::PowerByVoltage => {
            Action::SetVoltage((measured.voltage + change).clamp(0.0, step.voltage))
        }
        _ => Action::SetCurrent((measured.current + change).clamp(0.0, step.current)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMITS: Limits = Limits {
        voltage: 30.0,
        current: 5.0,
        power: 150.0,
    };

    fn volts(voltage: f64, seconds: f64) -> Step {
        Step {
            mode: Mode::VoltageOnly,
            voltage,
            seconds,
            ..Step::default()
        }
    }

    #[test]
    fn steps_repeat_and_skip_disabled() {
        let program = Program {
            steps: vec![
                volts(1.0, 1.0),
                Step {
                    enabled: false,
                    ..volts(9.0, 1.0)
                },
                volts(2.0, 2.0),
            ],
            repeats: 2,
            off_at_end: true,
        };
        assert_eq!(program.total_seconds(), 6.0);
        let start = Instant::now();
        let mut runner = Runner::new(program, start).unwrap();
        let mut seen = vec![];
        for ms in (0..).step_by(50) {
            let now = start + Duration::from_millis(ms);
            match runner.tick(now, Measurement::default()) {
                Some(actions) => seen.extend(actions.into_iter().map(|a| (ms, a))),
                None => {
                    assert_eq!(ms, 6000);
                    break;
                }
            }
        }
        let expected = [(0, 1.0), (1000, 2.0), (3000, 1.0), (4000, 2.0)];
        assert_eq!(seen, expected.map(|(ms, v)| (ms, Action::SetVoltage(v))));
    }

    fn settle(step: Step, load: f64) -> (f64, f64) {
        let seconds = step.seconds;
        let start = Instant::now();
        let program = Program {
            steps: vec![step],
            ..Program::default()
        };
        let mut runner = Runner::new(program, start).unwrap();
        let (mut v_set, mut i_set) = (20.0, 5.0);
        let mut m = Measurement::default();
        let mut worst: f64 = 0.0;
        for i in 0..(seconds * 10.0) as u64 {
            for action in runner
                .tick(start + Duration::from_millis(i * 100), m)
                .unwrap()
            {
                match action {
                    Action::SetVoltage(v) => v_set = v,
                    Action::SetCurrent(c) => i_set = c,
                }
            }
            let v = f64::min(v_set, i_set * load);
            m = Measurement {
                voltage: v,
                current: v / load,
                power: v * v / load,
            };
            worst = worst.max(m.power);
        }
        (m.power, worst)
    }

    #[test]
    fn constant_power_climbs_to_target_without_overshoot() {
        for mode in [Mode::PowerByVoltage, Mode::PowerByCurrent] {
            let step = Step {
                mode,
                voltage: 20.0,
                current: 5.0,
                power: 10.0,
                tolerance: 0.3,
                increment: 0.05,
                adjust_seconds: 0.1,
                seconds: 60.0,
                ..Step::default()
            };
            let (settled, worst) = settle(step, 5.0);
            assert!(
                (settled - 10.0).abs() <= 0.3,
                "{mode:?} settled at {settled}"
            );
            assert!(worst <= 10.6, "{mode:?} peaked at {worst}");
        }
    }

    #[test]
    fn constant_power_stops_at_the_ceiling() {
        let step = Step {
            mode: Mode::PowerByVoltage,
            voltage: 6.0,
            power: 100.0,
            increment: 1.0,
            adjust_seconds: 0.1,
            ..Step::default()
        };
        let (settled, _) = settle(step, 100.0);
        assert!((settled - 0.36).abs() < 1e-9);
    }

    #[test]
    fn bad_programs_are_refused() {
        let with = |step| Program {
            steps: vec![step],
            ..Program::default()
        };
        assert!(with(volts(30.0, 1.0)).validate(LIMITS).is_ok());
        assert!(with(volts(30.1, 1.0)).validate(LIMITS).is_err());
        assert!(with(volts(f64::NAN, 1.0)).validate(LIMITS).is_err());
        assert!(with(volts(5.0, f64::INFINITY)).validate(LIMITS).is_err());
        assert!(
            with(Step {
                enabled: false,
                ..Step::default()
            })
            .validate(LIMITS)
            .is_err()
        );
    }
}
