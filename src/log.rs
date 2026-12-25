//! A bounded, thread-safe log of what was said on the wire.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

const MAX_LINES: usize = 5000;

#[derive(Clone, Default)]
pub struct Log {
    lines: Arc<Mutex<VecDeque<String>>>,
    include_polls: Arc<AtomicBool>,
}

impl Log {
    pub fn push(&self, text: impl AsRef<str>) {
        let stamp = chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f");
        let mut lines = self.lines.lock().unwrap();
        if lines.len() == MAX_LINES {
            lines.pop_front();
        }
        lines.push_back(format!("{stamp}  {}", text.as_ref()));
    }

    /// The routine measurement traffic is left out by default because it
    /// would push everything else out of the log within a few minutes.
    pub fn include_polls(&self) -> bool {
        self.include_polls.load(Ordering::Relaxed)
    }

    pub fn set_include_polls(&self, on: bool) {
        self.include_polls.store(on, Ordering::Relaxed);
    }

    pub fn len(&self) -> usize {
        self.lines.lock().unwrap().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Lines in `range`, clamped to what exists.
    pub fn slice(&self, range: std::ops::Range<usize>) -> Vec<String> {
        let lines = self.lines.lock().unwrap();
        let end = range.end.min(lines.len());
        lines.range(range.start.min(end)..end).cloned().collect()
    }

    pub fn clear(&self) {
        self.lines.lock().unwrap().clear();
    }
}

pub fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(" ")
}
