//! A record of what goes to and from the mouse, to find out about odd behaviour.

use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;
use std::time::Instant;

static LOG: Mutex<Option<(File, Instant)>> = Mutex::new(None);

/// Starts a new log, replacing the one from last time.
pub fn start(path: &Path) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    *LOG.lock().unwrap() = Some((File::create(path)?, Instant::now()));
    Ok(())
}

/// Adds a line if there is a log.
pub fn line(text: impl FnOnce() -> String) {
    if let Some((file, started)) = &mut *LOG.lock().unwrap() {
        // A full disk shouldn't stop the mouse from working.
        let _ = writeln!(file, "{:9.3} {}", started.elapsed().as_secs_f32(), text());
    }
}

/// The report's bytes, without the zeros that fill it up.
pub fn bytes(report: &[u8]) -> String {
    let used = report.iter().rposition(|&b| b != 0).map_or(0, |last| last + 1);
    report[..used].iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ")
}
