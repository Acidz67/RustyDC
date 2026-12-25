//! The thread that talks to the supply, so the window never waits for it.

use crate::device::{
    Fault, Identity, Measurement, PRESET_COUNT, Preset, Protection, Setpoints, Supply, Tripped,
};
use crate::log::Log;
use crate::modbus::{Client, Error, Link};
use crate::overlay::Live;
use crate::program::{Action, Program, Progress, Runner};
use std::io;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[derive(Debug)]
pub enum Command {
    Output(bool),
    Voltage(f64),
    Current(f64),
    Protection(Protection),
    ReadPresets,
    WritePreset(usize, Preset),
    RunProgram(Program),
    StopProgram,
    Buzzer(bool),
    Address(u8),
    Interval(Duration),
}

#[derive(Debug)]
pub enum Event {
    Connected(Identity),
    Sample(Instant, Measurement),
    Output(bool),
    Setpoints(Setpoints),
    Protection(Protection),
    Tripped(Tripped),
    Presets([Preset; PRESET_COUNT]),
    Program(Option<Progress>),
    AddressChanged(u8),
    /// Something finished that the person asked for.
    Done(String),
    /// Something the person asked for did not happen.
    Failed(String),
    /// The supply stopped answering. The worker keeps trying to reach it.
    Lost(String),
    /// The worker has stopped. Holds the reason unless it was asked to.
    Closed(Option<String>),
}

pub type Opener = Box<dyn FnMut() -> io::Result<Box<dyn Link>> + Send>;

pub struct Config {
    pub address: u8,
    pub interval: Duration,
    pub log: Log,
    /// Kept up to date for the overlay.
    pub live: Live,
    /// Turns a failure to open the port into something helpful.
    pub explain: Box<dyn Fn(&io::Error) -> String + Send>,
}

/// Dropping this closes the connection.
pub struct Worker {
    commands: Option<Sender<Command>>,
    events: Receiver<Event>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    /// `wake` is called after each event so the window can redraw.
    pub fn start(open: Opener, config: Config, wake: impl Fn() + Send + 'static) -> Self {
        let (commands, command_rx) = channel();
        let (event_tx, events) = channel();
        let thread = std::thread::spawn(move || {
            let live = config.live.clone();
            let emit = move |event| {
                keep_live(&live, &event);
                let _ = event_tx.send(event);
                wake();
            };
            let mut session = Session::new(open, config, command_rx, Box::new(emit));
            let result = session.run();
            (session.emit)(Event::Closed(result.err()));
        });
        Self {
            commands: Some(commands),
            events,
            thread: Some(thread),
        }
    }

    pub fn send(&self, command: Command) {
        if let Some(commands) = &self.commands {
            let _ = commands.send(command);
        }
    }

    pub fn events(&self) -> impl Iterator<Item = Event> + '_ {
        self.events.try_iter()
    }

    pub fn wait_event(&self, timeout: Duration) -> Option<Event> {
        self.events.recv_timeout(timeout).ok()
    }

    /// Finish the commands already sent, then close the port.
    pub fn close(mut self) {
        self.shut_down();
    }

    fn shut_down(&mut self) {
        self.commands = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.shut_down();
    }
}

struct Session {
    open: Opener,
    config: Config,
    commands: Receiver<Command>,
    emit: Box<dyn Fn(Event) + Send>,
    runner: Option<Runner>,
    measured: Measurement,
    /// The last voltage and current the running program sent.
    sent: [Option<Action>; 2],
    /// Readings in a row that said the output was off during a program.
    off_readings: u32,
    /// Which slow-changing value to ask for next.
    turn: u32,
    /// The window has gone; finish what is queued and stop.
    closing: bool,
}

/// Failed rounds, each already retried, before the connection counts as lost.
const LOST_AFTER: u32 = 2;
const RECONNECT_EVERY: Duration = Duration::from_secs(1);

impl Session {
    fn new(
        open: Opener,
        config: Config,
        commands: Receiver<Command>,
        emit: Box<dyn Fn(Event) + Send>,
    ) -> Self {
        Self {
            open,
            config,
            commands,
            emit,
            runner: None,
            measured: Measurement::default(),
            sent: [None; 2],
            off_readings: 0,
            turn: 0,
            closing: false,
        }
    }

    fn run(&mut self) -> Result<(), String> {
        let link = (self.open)().map_err(|e| (self.config.explain)(&e))?;
        let mut supply = self.identify(link).map_err(|e| {
            format!(
                "The port opened, but {e}. Check that the supply is switched on, \
                 that this is the right port, and that the address and speed match."
            )
        })?;
        let identity = supply.identity.clone();
        self.greet(&mut supply);
        loop {
            let Err(error) = self.serve(&mut supply) else {
                return Ok(());
            };
            self.config.log.push(format!("connection lost: {error}"));
            if self.runner.take().is_some() {
                (self.emit)(Event::Program(None));
                (self.emit)(Event::Failed(
                    "The program stopped because the connection was lost. The supply keeps \
                     its last settings."
                        .into(),
                ));
            }
            (self.emit)(Event::Lost(error.to_string()));
            drop(supply);
            match self.reconnect(&identity) {
                Some(again) => supply = again,
                None => return Ok(()),
            }
            self.greet(&mut supply);
        }
    }

    fn identify(&self, link: Box<dyn Link>) -> Result<Supply, Error> {
        let mut client = Client::new(link, self.config.address, self.config.log.clone());
        client.attempts = 3;
        Supply::identify(client)
    }

    fn greet(&mut self, supply: &mut Supply) {
        let id = &supply.identity;
        self.config.log.push(format!(
            "connected: class {} ({}), model {}, decimals {:?}",
            id.class_id, id.class.name, id.model, id.decimals
        ));
        (self.emit)(Event::Connected(id.clone()));
        if id.can_protect() {
            match supply.protection() {
                Ok(p) => (self.emit)(Event::Protection(p)),
                Err(e) => self
                    .config
                    .log
                    .push(format!("protection limits unreadable: {e}")),
            }
        }
    }

    /// `None` when asked to close.
    fn reconnect(&mut self, wanted: &Identity) -> Option<Supply> {
        // Anything asked for while disconnected is refused, not saved up, so
        // that nothing changes unexpectedly later. Turning the output off is
        // the exception, because that is always what the person still wants.
        let mut turn_off = false;
        let mut next_try = Instant::now() + RECONNECT_EVERY;
        loop {
            loop {
                match self.commands.try_recv() {
                    Ok(Command::Output(false)) => {
                        turn_off = true;
                        (self.emit)(Event::Failed(
                            "The supply is not answering. The output will be turned off as soon \
                             as it does. Use the button on the supply if it matters now."
                                .into(),
                        ));
                    }
                    Ok(Command::Interval(interval)) => self.config.interval = interval,
                    Ok(Command::StopProgram) => {}
                    Ok(_) => (self.emit)(Event::Failed(
                        "Nothing was sent, because the supply is not answering.".into(),
                    )),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return None,
                }
            }
            if Instant::now() < next_try {
                std::thread::sleep(Duration::from_millis(50));
                continue;
            }
            next_try = Instant::now() + RECONNECT_EVERY;
            let Ok(link) = (self.open)() else { continue };
            let Ok(mut supply) = self.identify(link) else {
                continue;
            };
            if supply.identity.class_id != wanted.class_id || supply.identity.model != wanted.model
            {
                continue;
            }
            if turn_off && supply.set_output(false).is_err() {
                continue;
            }
            return Some(supply);
        }
    }

    /// Runs until told to close, or fails when the supply stops answering.
    fn serve(&mut self, supply: &mut Supply) -> Result<(), Error> {
        let mut failures = 0;
        self.turn = 0;
        self.off_readings = 0;
        loop {
            let round_started = Instant::now();
            let round = self.round(supply);
            if self.closing {
                return Ok(());
            }
            match round {
                Ok(()) => failures = 0,
                Err(Error::Io(e)) => return Err(Error::Io(e)),
                Err(e) => {
                    failures += 1;
                    if failures >= LOST_AFTER {
                        return Err(e);
                    }
                }
            }
            // Wait for the next reading, but act on commands at once.
            let next = round_started + self.config.interval;
            while let Some(left) = next.checked_duration_since(Instant::now()) {
                match self.commands.recv_timeout(left) {
                    Ok(command) => self.handle(supply, vec![command])?,
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => break,
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
                }
            }
        }
    }

    fn round(&mut self, supply: &mut Supply) -> Result<(), Error> {
        let mut waiting = vec![];
        loop {
            match self.commands.try_recv() {
                Ok(command) => waiting.push(command),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.closing = true;
                    break;
                }
            }
        }
        self.handle(supply, waiting)?;
        if self.closing {
            return Ok(());
        }
        self.measured = supply.measure()?;
        (self.emit)(Event::Sample(Instant::now(), self.measured));
        self.step_program(supply)?;
        self.poll_status(supply)
    }

    /// Settings can also be changed on the front panel, so they are read back
    /// in turn, one per round, to leave most of the line to measurements.
    fn poll_status(&mut self, supply: &mut Supply) -> Result<(), Error> {
        self.turn = (self.turn + 1) % 4;
        match self.turn {
            0 | 2 => {
                let on = supply.output()?;
                (self.emit)(Event::Output(on));
                self.watch_output(supply, on)?;
            }
            1 => (self.emit)(Event::Tripped(supply.tripped()?)),
            _ if supply.identity.class.programmable => {
                (self.emit)(Event::Setpoints(supply.setpoints()?));
            }
            _ => {}
        }
        Ok(())
    }

    /// End the program if the output went off by itself or by hand. Two
    /// readings are needed, in case one was taken as the output came on.
    fn watch_output(&mut self, supply: &mut Supply, on: bool) -> Result<(), Error> {
        if on || self.runner.is_none() {
            self.off_readings = 0;
            return Ok(());
        }
        self.off_readings += 1;
        if self.off_readings >= 2 {
            let why = match supply.tripped()?.describe() {
                Some(trip) => format!("{trip} protection tripped"),
                None => "the output was turned off at the supply".into(),
            };
            self.end_program();
            (self.emit)(Event::Failed(format!("The program stopped because {why}.")));
        }
        Ok(())
    }

    fn end_program(&mut self) {
        self.runner = None;
        self.off_readings = 0;
        (self.emit)(Event::Program(None));
    }

    fn step_program(&mut self, supply: &mut Supply) -> Result<(), Error> {
        let Some(runner) = &mut self.runner else {
            return Ok(());
        };
        let now = Instant::now();
        let off_at_end = runner.off_at_end();
        match runner.tick(now, self.measured) {
            Some(actions) => {
                let progress = runner.progress(now);
                (self.emit)(Event::Program(Some(progress)));
                self.act(supply, &actions)
            }
            None => {
                if off_at_end {
                    supply.set_output(false)?;
                    (self.emit)(Event::Output(false));
                }
                self.end_program();
                (self.emit)(Event::Done(if off_at_end {
                    "Program finished. The output is off.".into()
                } else {
                    "Program finished. The output keeps its last settings.".into()
                }));
                Ok(())
            }
        }
    }

    fn act(&mut self, supply: &mut Supply, actions: &[Action]) -> Result<(), Error> {
        for action in actions {
            // Holding power against a limit asks for the same value over and
            // over. Sending it once is enough.
            let slot = usize::from(matches!(action, Action::SetCurrent(_)));
            if self.sent[slot] == Some(*action) {
                continue;
            }
            self.sent[slot] = Some(*action);
            let result = match *action {
                Action::SetVoltage(v) => supply.set_voltage(v),
                Action::SetCurrent(a) => supply.set_current(a),
            };
            match result {
                Ok(()) => {}
                Err(Fault::Wire(e)) => return Err(e),
                Err(Fault::Rejected(why)) => {
                    self.end_program();
                    (self.emit)(Event::Failed(format!("The program stopped: {why}.")));
                    return Ok(());
                }
            }
        }
        Ok(())
    }

    fn handle(&mut self, supply: &mut Supply, commands: Vec<Command>) -> Result<(), Error> {
        // Turning the output off jumps the queue, and cancels anything queued
        // ahead of it that would have turned the output on.
        let mut commands = commands;
        if let Some(last_off) = commands
            .iter()
            .rposition(|c| matches!(c, Command::Output(false)))
        {
            let rest = commands.split_off(last_off + 1);
            let mut kept = vec![Command::Output(false)];
            kept.extend(commands.into_iter().filter(|c| {
                !matches!(
                    c,
                    Command::Output(_) | Command::RunProgram(_) | Command::StopProgram
                )
            }));
            kept.extend(rest);
            commands = kept;
        }
        for command in commands {
            let what = describe(&command);
            self.config.log.push(format!("request: {what}"));
            match self.carry_out(supply, command) {
                Ok(()) => {}
                Err(Fault::Rejected(why)) => {
                    (self.emit)(Event::Failed(format!("Could not {what}: {why}.")));
                }
                Err(Fault::Wire(e)) => {
                    (self.emit)(Event::Failed(format!("Could not {what}: {e}.")));
                    // A refusal is an answer, so the connection is fine.
                    if !matches!(e, Error::Refused(_)) {
                        return Err(e);
                    }
                }
            }
        }
        Ok(())
    }

    fn carry_out(&mut self, supply: &mut Supply, command: Command) -> Result<(), Fault> {
        match command {
            Command::Output(on) => {
                if !on && self.runner.is_some() {
                    self.end_program();
                }
                supply.set_output(on)?;
                (self.emit)(Event::Output(on));
            }
            Command::Voltage(_) | Command::Current(_) if self.runner.is_some() => {
                return Err(Fault::Rejected(
                    "a program is running, stop it first".into(),
                ));
            }
            Command::Voltage(volts) => {
                supply.set_voltage(volts)?;
                (self.emit)(Event::Setpoints(supply.setpoints()?));
            }
            Command::Current(amps) => {
                supply.set_current(amps)?;
                (self.emit)(Event::Setpoints(supply.setpoints()?));
            }
            Command::Protection(limits) => {
                supply.set_protection(limits)?;
                (self.emit)(Event::Protection(supply.protection()?));
                (self.emit)(Event::Done("Protection limits saved to the supply.".into()));
            }
            Command::ReadPresets => (self.emit)(Event::Presets(supply.presets()?)),
            Command::WritePreset(index, preset) => {
                supply.write_preset(index, preset)?;
                (self.emit)(Event::Presets(supply.presets()?));
                (self.emit)(Event::Done(format!("Saved M{} to the supply.", index + 1)));
            }
            Command::RunProgram(program) => self.start_program(supply, program)?,
            Command::StopProgram => {
                if self.runner.is_some() {
                    self.end_program();
                    (self.emit)(Event::Done(
                        "Program stopped. The output keeps its last settings.".into(),
                    ));
                }
            }
            Command::Buzzer(on) => {
                supply.set_buzzer(on)?;
                let state = if on { "on" } else { "off" };
                (self.emit)(Event::Done(format!("Buzzer turned {state}.")));
            }
            Command::Address(address) => {
                if supply.output()? {
                    return Err(Fault::Rejected("turn the output off first".into()));
                }
                supply.set_address(address)?;
                self.config.address = address;
                (self.emit)(Event::AddressChanged(address));
                (self.emit)(Event::Done(format!(
                    "The supply now answers to address {address}."
                )));
            }
            Command::Interval(interval) => self.config.interval = interval,
        }
        Ok(())
    }

    /// Send the first step's settings, then turn the output on, so that it
    /// never comes on with whatever was set before.
    fn start_program(&mut self, supply: &mut Supply, program: Program) -> Result<(), Fault> {
        let limits = supply
            .identity
            .limits
            .filter(|_| supply.identity.class.programmable)
            .ok_or_else(|| Fault::Rejected("this supply cannot be programmed".into()))?;
        program
            .validate(limits)
            .map_err(|e| Fault::Rejected(e.trim_end_matches('.').into()))?;
        self.measured = supply.measure()?;
        let now = Instant::now();
        let mut runner = Runner::new(program, now)
            .ok_or_else(|| Fault::Rejected("it has no enabled steps".into()))?;
        self.sent = [None; 2];
        for action in runner.tick(now, self.measured).unwrap_or_default() {
            match action {
                Action::SetVoltage(v) => supply.set_voltage(v)?,
                Action::SetCurrent(a) => supply.set_current(a)?,
            }
        }
        if !supply.output()? {
            supply.set_output(true)?;
        }
        (self.emit)(Event::Output(true));
        (self.emit)(Event::Program(Some(runner.progress(now))));
        self.off_readings = 0;
        self.runner = Some(runner);
        Ok(())
    }
}

fn keep_live(live: &Live, event: &Event) {
    match event {
        Event::Connected(identity) => live.set_decimals(identity.decimals),
        Event::Sample(_, m) => live.set_reading(Some(*m)),
        Event::Lost(_) | Event::Closed(_) => live.set_reading(None),
        _ => {}
    }
}

fn describe(command: &Command) -> String {
    match command {
        Command::Output(true) => "turn the output on".into(),
        Command::Output(false) => "turn the output off".into(),
        Command::Voltage(v) => format!("set {v} V"),
        Command::Current(a) => format!("set {a} A"),
        Command::Protection(_) => "set the protection limits".into(),
        Command::ReadPresets => "read the presets".into(),
        Command::WritePreset(i, _) => format!("save M{}", i + 1),
        Command::RunProgram(_) => "run the program".into(),
        Command::StopProgram => "stop the program".into(),
        Command::Buzzer(_) => "change the buzzer".into(),
        Command::Address(_) => "change the address".into(),
        Command::Interval(_) => "change the reading interval".into(),
    }
}
