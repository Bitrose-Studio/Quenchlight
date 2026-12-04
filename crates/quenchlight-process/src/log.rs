//! A process's stderr, kept as a bounded list of lines.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read};
use std::sync::Mutex;
use std::time::SystemTime;

/// One line a process wrote to stderr.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogLine {
    pub time: SystemTime,
    pub text: String,
}

/// The most recent stderr lines of one process. Older lines are dropped once
/// `capacity` is reached, so a chatty server cannot grow memory without bound.
#[derive(Debug)]
pub struct LogBuffer {
    name: String,
    capacity: usize,
    lines: Mutex<VecDeque<LogLine>>,
}

impl LogBuffer {
    pub fn new(name: impl Into<String>, capacity: usize) -> Self {
        Self {
            name: name.into(),
            capacity: capacity.max(1),
            lines: Mutex::new(VecDeque::new()),
        }
    }

    /// Append a line.
    pub fn push(&self, text: impl Into<String>) {
        let text = text.into();
        tracing::debug!(target: "quenchlight::process", "{}: {text}", self.name);
        let mut lines = self.lines.lock().unwrap_or_else(|e| e.into_inner());
        if lines.len() == self.capacity {
            lines.pop_front();
        }
        lines.push_back(LogLine {
            time: SystemTime::now(),
            text,
        });
    }

    /// A copy of the lines currently held, oldest first.
    pub fn lines(&self) -> Vec<LogLine> {
        let lines = self.lines.lock().unwrap_or_else(|e| e.into_inner());
        lines.iter().cloned().collect()
    }

    /// The last `count` lines joined, for error messages.
    pub fn tail(&self, count: usize) -> String {
        let lines = self.lines.lock().unwrap_or_else(|e| e.into_inner());
        let skip = lines.len().saturating_sub(count);
        lines
            .iter()
            .skip(skip)
            .map(|line| line.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Read `stream` line by line on a background thread until it closes.
    pub(crate) fn capture(self: &std::sync::Arc<Self>, stream: impl Read + Send + 'static) {
        let log = self.clone();
        let spawned = std::thread::Builder::new()
            .name(format!("{}-stderr", self.name))
            .spawn(move || {
                let mut reader = BufReader::new(stream);
                let mut bytes = Vec::new();
                loop {
                    bytes.clear();
                    match reader.read_until(b'\n', &mut bytes) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {
                            let text = String::from_utf8_lossy(&bytes);
                            log.push(text.trim_end_matches(['\r', '\n']));
                        }
                    }
                }
            });
        if let Err(error) = spawned {
            tracing::warn!(target: "quenchlight::process", "{}: no stderr reader: {error}", self.name);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drops_oldest_lines_past_capacity() {
        let log = LogBuffer::new("test", 2);
        log.push("a");
        log.push("b");
        log.push("c");
        let lines: Vec<_> = log.lines().into_iter().map(|l| l.text).collect();
        assert_eq!(lines, ["b", "c"]);
        assert_eq!(log.tail(1), "c");
    }
}
