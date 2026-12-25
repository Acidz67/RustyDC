//! Recordings: one CSV file each, readable by any spreadsheet.

use crate::device::Measurement;
use chrono::{DateTime, Local};
use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

const HEADER: &str = "time,elapsed_s,voltage_v,current_a,power_w";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    /// Seconds since the first sample.
    pub t: f64,
    pub m: Measurement,
}

pub struct Recorder {
    pub path: PathBuf,
    file: BufWriter<File>,
    /// Only write a line when a reading changes.
    only_changes: bool,
    started: Option<Instant>,
    /// The last measurement seen, and whether it was written.
    last: Option<(DateTime<Local>, Sample, bool)>,
    flushed: Instant,
    pub rows: u64,
}

impl Recorder {
    pub fn create(folder: &Path, only_changes: bool) -> io::Result<Self> {
        std::fs::create_dir_all(folder)?;
        let stem = Local::now().format("%Y-%m-%d %H-%M-%S").to_string();
        let (path, file) = create_unique(folder, &stem)?;
        let mut file = BufWriter::new(file);
        writeln!(file, "{HEADER}")?;
        Ok(Self {
            path,
            file,
            only_changes,
            started: None,
            last: None,
            flushed: Instant::now(),
            rows: 0,
        })
    }

    pub fn add(&mut self, at: Instant, m: Measurement) -> io::Result<()> {
        let started = *self.started.get_or_insert(at);
        let sample = Sample {
            t: (at - started).as_secs_f64(),
            m,
        };
        let now = Local::now();
        let changed = self.last.is_none_or(|(_, last, _)| last.m != m);
        let write = changed || !self.only_changes;
        if write {
            // Mark where the previous reading ended, so that a long steady
            // stretch is not drawn as a slope.
            if let Some((time, last, false)) = self.last {
                self.row(time, last)?;
            }
            self.row(now, sample)?;
        }
        self.last = Some((now, sample, write));
        // At most a second is lost if the computer goes down.
        if self.flushed.elapsed() >= Duration::from_secs(1) {
            self.file.flush()?;
            self.flushed = Instant::now();
        }
        Ok(())
    }

    fn row(&mut self, time: DateTime<Local>, s: Sample) -> io::Result<()> {
        self.rows += 1;
        write_row(&mut self.file, time, s)
    }

    pub fn finish(mut self) -> io::Result<PathBuf> {
        if let Some((time, last, false)) = self.last {
            self.row(time, last)?;
        }
        self.file.flush()?;
        Ok(self.path)
    }
}

fn write_row(file: &mut impl Write, time: DateTime<Local>, s: Sample) -> io::Result<()> {
    let time = time.format("%Y-%m-%d %H:%M:%S%.3f");
    writeln!(
        file,
        "{time},{:.3},{},{},{}",
        s.t, s.m.voltage, s.m.current, s.m.power
    )
}

/// Never overwrites: a second file in the same second gets a number.
fn create_unique(folder: &Path, stem: &str) -> io::Result<(PathBuf, File)> {
    for n in 1..1000 {
        let name = if n == 1 {
            format!("{stem}.csv")
        } else {
            format!("{stem} ({n}).csv")
        };
        let path = folder.join(name);
        match File::create_new(&path) {
            Ok(file) => return Ok((path, file)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "too many files with the same name",
    ))
}

/// Save samples already held in memory, the last of which was just taken.
pub fn save(folder: &Path, samples: &[Sample]) -> io::Result<PathBuf> {
    std::fs::create_dir_all(folder)?;
    let now = Local::now();
    let stem = format!("{} chart", now.format("%Y-%m-%d %H-%M-%S"));
    let (path, file) = create_unique(folder, &stem)?;
    let mut file = BufWriter::new(file);
    writeln!(file, "{HEADER}")?;
    if let (Some(first), Some(last)) = (samples.first(), samples.last()) {
        for s in samples {
            let ago = chrono::Duration::milliseconds(((last.t - s.t) * 1000.0) as i64);
            write_row(
                &mut file,
                now - ago,
                Sample {
                    t: s.t - first.t,
                    m: s.m,
                },
            )?;
        }
    }
    file.flush()?;
    Ok(path)
}

pub fn load(path: &Path) -> Result<Vec<Sample>, String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    let mut lines = BufReader::new(file).lines();
    match lines.next() {
        Some(Ok(header)) if header.trim_start_matches('\u{feff}').trim() == HEADER => {}
        _ => return Err("This is not a PowerDC recording.".into()),
    }
    let mut samples = vec![];
    for line in lines {
        let line = line.map_err(|e| e.to_string())?;
        let mut numbers = line.split(',').skip(1).map(|f| f.trim().parse::<f64>());
        let mut next = || numbers.next()?.ok().filter(|n| n.is_finite());
        // The last line can be incomplete if the computer went down.
        if let (Some(t), Some(voltage), Some(current), Some(power)) =
            (next(), next(), next(), next())
        {
            samples.push(Sample {
                t,
                m: Measurement {
                    voltage,
                    current,
                    power,
                },
            });
        }
    }
    Ok(samples)
}

/// Recordings in a folder, newest first.
pub fn list(folder: &Path) -> Vec<PathBuf> {
    let mut files: Vec<(SystemTime, PathBuf)> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            e.path()
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("csv"))
        })
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    files.sort_by(|a, b| b.cmp(a));
    files.into_iter().map(|(_, path)| path).collect()
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Range {
    pub min: f64,
    pub mean: f64,
    pub max: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stats {
    pub voltage: Range,
    pub current: Range,
    pub power: Range,
    pub seconds: f64,
    pub amp_hours: f64,
    pub watt_hours: f64,
}

/// Means are weighted by time, since samples are not evenly spaced.
pub fn stats(samples: &[Sample]) -> Option<Stats> {
    let (first, last) = (samples.first()?, samples.last()?);
    let seconds = last.t - first.t;
    let area = |get: fn(&Measurement) -> f64| -> f64 {
        samples
            .windows(2)
            .map(|w| (w[1].t - w[0].t) * (get(&w[0].m) + get(&w[1].m)) / 2.0)
            .sum()
    };
    let range = |get: fn(&Measurement) -> f64| {
        let values = samples.iter().map(|s| get(&s.m));
        Range {
            min: values.clone().fold(f64::INFINITY, f64::min),
            max: values.fold(f64::NEG_INFINITY, f64::max),
            mean: if seconds > 0.0 {
                area(get) / seconds
            } else {
                get(&first.m)
            },
        }
    };
    Some(Stats {
        voltage: range(|m| m.voltage),
        current: range(|m| m.current),
        power: range(|m| m.power),
        seconds,
        amp_hours: area(|m| m.current) / 3600.0,
        watt_hours: area(|m| m.power) / 3600.0,
    })
}

/// Reduce points to about `target` while keeping every peak and dip, by
/// keeping the lowest and highest point of each bucket.
pub fn thin(points: impl ExactSizeIterator<Item = [f64; 2]>, target: usize) -> Vec<[f64; 2]> {
    if points.len() <= target {
        return points.collect();
    }
    let size = points.len().div_ceil((target / 2).max(1));
    let mut out = Vec::with_capacity(target + 2);
    let mut bucket: Option<([f64; 2], [f64; 2])> = None;
    let emit = |(low, high): ([f64; 2], [f64; 2]), out: &mut Vec<[f64; 2]>| {
        let (a, b) = if low[0] <= high[0] {
            (low, high)
        } else {
            (high, low)
        };
        out.push(a);
        if a != b {
            out.push(b);
        }
    };
    for (i, p) in points.enumerate() {
        if i % size == 0
            && let Some(done) = bucket.take()
        {
            emit(done, &mut out);
        }
        let (low, high) = bucket.get_or_insert((p, p));
        if p[1] < low[1] {
            *low = p;
        }
        if p[1] > high[1] {
            *high = p;
        }
    }
    if let Some(done) = bucket {
        emit(done, &mut out);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(voltage: f64) -> Measurement {
        Measurement {
            voltage,
            current: 1.0,
            power: voltage,
        }
    }

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("powerdc-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn only_changes_keeps_the_shape() {
        let dir = folder("changes");
        let mut r = Recorder::create(&dir, true).unwrap();
        let start = Instant::now();
        for (i, v) in [5.0, 5.0, 5.0, 5.0, 6.0, 6.0].into_iter().enumerate() {
            r.add(start + Duration::from_secs(i as u64), m(v)).unwrap();
        }
        let path = r.finish().unwrap();
        let got: Vec<_> = load(&path)
            .unwrap()
            .iter()
            .map(|s| (s.t, s.m.voltage))
            .collect();
        assert_eq!(got, [(0.0, 5.0), (3.0, 5.0), (4.0, 6.0), (5.0, 6.0)]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn files_are_never_overwritten() {
        let dir = folder("unique");
        let samples = [Sample { t: 3.0, m: m(1.0) }, Sample { t: 4.0, m: m(2.0) }];
        let a = save(&dir, &samples).unwrap();
        let b = save(&dir, &samples).unwrap();
        assert_ne!(a, b);
        assert_eq!(load(&a).unwrap()[1], Sample { t: 1.0, m: m(2.0) });
        assert_eq!(list(&dir).len(), 2);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn stats_weight_by_time() {
        let at = |t, v| Sample { t, m: m(v) };
        let s = stats(&[
            at(0.0, 10.0),
            at(3600.0, 10.0),
            at(3600.0, 0.0),
            at(7200.0, 0.0),
        ])
        .unwrap();
        assert_eq!(
            (s.voltage.min, s.voltage.mean, s.voltage.max),
            (0.0, 5.0, 10.0)
        );
        assert!((s.watt_hours - 10.0).abs() < 1e-9);
        assert!((s.amp_hours - 2.0).abs() < 1e-9);
    }

    #[test]
    fn thinning_keeps_a_single_spike() {
        let spike = |i: usize| if i == 54_321 { 99.0 } else { 1.0 };
        let points: Vec<_> = (0..100_000).map(|i| [i as f64, spike(i)]).collect();
        let thin = thin(points.into_iter(), 2000);
        assert!(thin.len() <= 2002);
        assert!(thin.contains(&[54_321.0, 99.0]));
        assert!(thin.windows(2).all(|w| w[0][0] < w[1][0]));
    }
}
