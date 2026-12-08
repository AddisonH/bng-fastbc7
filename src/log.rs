//! Appends lines to `~/.cache/bng-fastbc7/events.log` (or `$XDG_CACHE_HOME/...`).

use std::fmt::Arguments;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

static LOG: OnceLock<Mutex<File>> = OnceLock::new();
static START: OnceLock<Instant> = OnceLock::new();

pub fn open() {
    START.get_or_init(Instant::now);
    let dir = match std::env::var_os("XDG_CACHE_HOME").filter(|v| !v.is_empty()) {
        Some(x) => PathBuf::from(x),
        None => match std::env::var_os("HOME") {
            Some(h) => PathBuf::from(h).join(".cache"),
            None => return,
        },
    }
    .join("bng-fastbc7");
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    if let Ok(f) = OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("events.log"))
    {
        let _ = LOG.set(Mutex::new(f));
    }
}

pub fn line(args: Arguments) {
    let Some(log) = LOG.get() else { return };
    let t = START
        .get()
        .map(|s| s.elapsed().as_secs_f64())
        .unwrap_or(0.0);
    if let Ok(mut f) = log.lock() {
        let _ = writeln!(f, "{t:9.3} {args}");
    }
}
