//! End-to-end tests: the real worker, talking real bytes to a simulated supply.

use rustydc::device::{Preset, Protection};
use rustydc::log::Log;
use rustydc::overlay::Live;
use rustydc::program::{Mode, Program, Step};
use rustydc::sim::{Faults, SimLink, SimSupply};
use rustydc::worker::{Command, Config, Event, Worker};
use std::io;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

struct Bench {
    worker: Worker,
    supply: Arc<Mutex<SimSupply>>,
    faults: Arc<Mutex<Faults>>,
}

impl Bench {
    fn new(supply: SimSupply) -> Self {
        let supply = Arc::new(Mutex::new(supply));
        let faults: Arc<Mutex<Faults>> = Arc::default();
        let (s, f) = (supply.clone(), faults.clone());
        let config = Config {
            address: 1,
            interval: Duration::from_millis(10),
            log: Log::default(),
            live: Live::default(),
            explain: Box::new(|e| e.to_string()),
            if_silent: String::new(),
        };
        let open = Box::new(move || {
            if f.lock().unwrap().unplugged {
                return Err(io::ErrorKind::NotFound.into());
            }
            Ok(Box::new(SimLink::shared(s.clone(), f.clone())) as _)
        });
        Self {
            worker: Worker::start(open, config, || ()),
            supply,
            faults,
        }
    }

    fn connected(supply: SimSupply) -> Self {
        let bench = Self::new(supply);
        bench.until(|e| matches!(e, Event::Connected(_)));
        bench
    }

    /// Wait for an event, failing if it does not come.
    fn until(&self, mut wanted: impl FnMut(&Event) -> bool) -> Event {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if let Some(event) = self.worker.wait_event(Duration::from_millis(100))
                && wanted(&event)
            {
                return event;
            }
        }
        panic!("the expected event did not arrive");
    }

    fn failure(&self) -> String {
        match self.until(|e| matches!(e, Event::Failed(_))) {
            Event::Failed(text) => text,
            _ => unreachable!(),
        }
    }

    fn register(&self, register: u16) -> u16 {
        self.supply.lock().unwrap().registers[&register]
    }

    fn writes(&self) -> Vec<(u16, u16)> {
        self.supply.lock().unwrap().writes.clone()
    }
}

#[test]
fn connecting_identifies_and_changes_nothing() {
    let bench = Bench::new(SimSupply::rs305p());
    let Event::Connected(id) = bench.until(|e| matches!(e, Event::Connected(_))) else {
        panic!()
    };
    assert_eq!(id.title(), "RS305P");
    assert_eq!(id.rating(), "30 V, 5 A, 150 W");
    assert!(id.can_set() && id.can_protect() && id.has_presets());
    let Event::Protection(p) = bench.until(|e| matches!(e, Event::Protection(_))) else {
        panic!()
    };
    assert_eq!(
        p,
        Protection {
            voltage: 33.0,
            current: 5.5,
            power: 165.0
        }
    );
    std::thread::sleep(Duration::from_millis(200));
    assert!(bench.writes().is_empty());
}

#[test]
fn set_and_measure() {
    let bench = Bench::connected(SimSupply::rs305p());
    bench.worker.send(Command::Voltage(12.29));
    bench.worker.send(Command::Current(2.5));
    bench.worker.send(Command::Output(true));
    bench.until(|e| matches!(e, Event::Sample(_, m) if m.voltage == 12.29 && m.current == 1.536));
    assert_eq!(bench.writes(), [(0x30, 1229), (0x31, 2500), (0x01, 1)]);
}

#[test]
fn out_of_range_values_are_never_sent() {
    let bench = Bench::connected(SimSupply::rs305p());
    for command in [
        Command::Voltage(30.01),
        Command::Voltage(-1.0),
        Command::Voltage(f64::NAN),
        Command::Current(5.001),
        Command::WritePreset(
            0,
            Preset {
                voltage: 31.0,
                ..Preset::default()
            },
        ),
        Command::Protection(Protection {
            voltage: 40.0,
            current: 1.0,
            power: 1.0,
        }),
        Command::Address(0),
    ] {
        bench.worker.send(command);
        bench.failure();
    }
    assert!(bench.writes().is_empty());
}

#[test]
fn noise_on_the_line_is_retried() {
    let bench = Bench::connected(SimSupply::rs305p());
    *bench.faults.lock().unwrap() = Faults {
        ignore: 1,
        corrupt: 2,
        unplugged: false,
    };
    bench.worker.send(Command::Voltage(7.0));
    bench.until(|e| {
        assert!(!matches!(e, Event::Lost(_) | Event::Failed(_)), "{e:?}");
        matches!(e, Event::Setpoints(s) if s.voltage == 7.0)
    });
}

#[test]
fn reconnects_and_only_remembers_output_off() {
    let bench = Bench::connected(SimSupply::rs305p());
    bench.worker.send(Command::Output(true));
    bench.until(|e| matches!(e, Event::Output(true)));
    bench.faults.lock().unwrap().unplugged = true;
    bench.until(|e| matches!(e, Event::Lost(_)));
    bench.worker.send(Command::Voltage(20.0));
    bench.worker.send(Command::Output(false));
    bench.failure();
    bench.failure();
    bench.faults.lock().unwrap().unplugged = false;
    bench.until(|e| matches!(e, Event::Connected(_)));
    assert_eq!(bench.writes(), [(0x01, 1), (0x01, 0)]);
}

#[test]
fn output_off_overtakes_and_cancels() {
    let bench = Bench::connected(SimSupply::rs305p());
    // Hold the supply so that all three commands are waiting together.
    let guard = bench.supply.lock().unwrap();
    bench.worker.send(Command::Voltage(9.0));
    bench.worker.send(Command::Output(true));
    bench.worker.send(Command::Output(false));
    std::thread::sleep(Duration::from_millis(50));
    drop(guard);
    bench.until(|e| matches!(e, Event::Setpoints(s) if s.voltage == 9.0));
    bench.until(|e| matches!(e, Event::Output(false)));
    assert_eq!(bench.register(0x01), 0);
}

#[test]
fn closing_finishes_what_was_sent() {
    let bench = Bench::connected(SimSupply::rs305p());
    bench.worker.send(Command::Output(true));
    bench.worker.send(Command::Voltage(3.0));
    bench.worker.send(Command::Output(false));
    let Bench { worker, supply, .. } = bench;
    worker.close();
    let supply = supply.lock().unwrap();
    assert_eq!((supply.registers[&0x01], supply.registers[&0x30]), (0, 300));
}

#[test]
fn programs_run_and_turn_the_output_off() {
    let bench = Bench::connected(SimSupply::rs305p());
    let step = |voltage| Step {
        voltage,
        seconds: 0.3,
        ..Step::default()
    };
    bench.worker.send(Command::RunProgram(Program {
        steps: vec![step(3.0), step(6.0)],
        repeats: 2,
        off_at_end: true,
    }));
    bench.until(|e| matches!(e, Event::Done(_)));
    let writes = bench.writes();
    let volts: Vec<u16> = writes.iter().filter(|w| w.0 == 0x30).map(|w| w.1).collect();
    assert_eq!(volts, [300, 600, 300, 600]);
    // The settings go out before the output comes on.
    assert_eq!(writes[..3], [(0x31, 1000), (0x30, 300), (0x01, 1)]);
    assert_eq!(writes.last(), Some(&(0x01, 0)));
}

#[test]
fn constant_power_holds_against_the_simulated_load() {
    let bench = Bench::connected(SimSupply::rs305p());
    bench.worker.send(Command::RunProgram(Program {
        steps: vec![Step {
            mode: Mode::PowerByVoltage,
            voltage: 20.0,
            current: 5.0,
            power: 8.0,
            tolerance: 0.5,
            increment: 0.2,
            adjust_seconds: 0.1,
            seconds: 7.0,
            ..Step::default()
        }],
        ..Program::default()
    }));
    let mut last = 0.0;
    bench.until(|e| {
        if let Event::Sample(_, m) = e {
            assert!(m.power < 9.0);
            last = m.power;
        }
        matches!(e, Event::Done(_))
    });
    assert!((last - 8.0).abs() <= 0.5, "ended at {last} W");
}

#[test]
fn a_trip_stops_the_program() {
    let bench = Bench::connected(SimSupply::rs305p());
    bench.worker.send(Command::Protection(Protection {
        voltage: 4.0,
        current: 5.5,
        power: 165.0,
    }));
    bench.until(|e| matches!(e, Event::Done(_)));
    assert_eq!(bench.writes(), [(0x20, 400)]);
    bench.worker.send(Command::RunProgram(Program::default()));
    let why = bench.failure();
    assert!(why.contains("over-voltage"), "{why}");
}

#[test]
fn presets_round_trip() {
    let bench = Bench::connected(SimSupply::rs305p());
    let preset = Preset {
        voltage: 3.3,
        current: 0.25,
        seconds: 42,
        enabled: true,
    };
    bench.worker.send(Command::WritePreset(5, preset));
    let Event::Presets(all) = bench.until(|e| matches!(e, Event::Presets(_))) else {
        panic!()
    };
    assert_eq!(all[5], preset);
    assert_eq!(all[0].voltage, 1.0);
    assert_eq!(bench.register(0x1050), 330);
}

#[test]
fn the_address_can_be_changed() {
    let bench = Bench::connected(SimSupply::rs305p());
    bench.worker.send(Command::Address(7));
    bench.until(|e| matches!(e, Event::AddressChanged(7)));
    bench.until(|e| matches!(e, Event::Sample(..)));
    assert_eq!(bench.supply.lock().unwrap().address, 7);
}

#[test]
fn five_digit_supplies_use_double_registers() {
    let bench = Bench::connected(SimSupply::new(b"SP", 6010, 0x0344));
    bench.worker.send(Command::Voltage(59.999));
    bench.worker.send(Command::Current(9.0));
    bench.worker.send(Command::Output(true));
    bench.until(|e| matches!(e, Event::Sample(_, m) if m.voltage == 59.999));
    assert_eq!(bench.writes()[..2], [(0x20, 0), (0x21, 59_999)]);
    bench.worker.send(Command::ReadPresets);
    bench.failure();
}

#[test]
fn unknown_supplies_are_only_monitored() {
    for (class, model) in [(b"KP", 1), (b"ZZ", 305)] {
        let bench = Bench::new(SimSupply::new(class, model, 0x0233));
        let Event::Connected(id) = bench.until(|e| matches!(e, Event::Connected(_))) else {
            panic!()
        };
        assert!(!id.can_set() && !id.can_protect() && !id.has_presets());
        bench.worker.send(Command::Voltage(1.0));
        bench.failure();
        bench.until(|e| matches!(e, Event::Sample(..)));
        assert!(bench.writes().is_empty());
    }
}

#[test]
fn a_silent_port_is_reported() {
    let mut supply = SimSupply::rs305p();
    supply.address = 9;
    let bench = Bench::new(supply);
    let Event::Closed(Some(why)) = bench.until(|e| matches!(e, Event::Closed(_))) else {
        panic!()
    };
    assert!(why.contains("did not answer"), "{why}");
}

/// Goes through the operating system's serial port code, using a pair of
/// linked virtual ports with the simulated supply on the far one.
#[cfg(target_os = "linux")]
#[test]
fn works_through_a_serial_port() {
    use serialport::{SerialPort, TTYPort};
    use std::io::{Read, Write};

    let (mut far, near) = TTYPort::pair().unwrap();
    let name = near.name().unwrap();
    far.set_timeout(Duration::from_secs(5)).unwrap();
    std::thread::spawn(move || {
        let mut supply = SimLink::new(SimSupply::rs305p());
        let mut request = [0; 8];
        while far.read_exact(&mut request).is_ok() {
            supply.write_all(&request).unwrap();
            let mut buffer = [0; 64];
            while let Ok(n) = supply.read(&mut buffer) {
                far.write_all(&buffer[..n]).unwrap();
            }
        }
    });

    let config = Config {
        address: 1,
        interval: Duration::from_millis(10),
        log: Log::default(),
        live: Live::default(),
        explain: Box::new(|e| e.to_string()),
        if_silent: String::new(),
    };
    let worker = Worker::start(
        Box::new(move || rustydc::ports::open(&name, 9600)),
        config,
        || (),
    );
    worker.send(Command::Voltage(4.0));
    worker.send(Command::Output(true));
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        match worker.wait_event(Duration::from_millis(100)) {
            Some(Event::Sample(_, m)) if m.voltage == 4.0 && m.current == 0.5 => return,
            Some(e @ (Event::Closed(_) | Event::Lost(_) | Event::Failed(_))) => panic!("{e:?}"),
            _ => {}
        }
    }
    panic!("no reading arrived");
}
