use std::fs::{File, OpenOptions};
use std::io::Write;
use std::panic;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

static LOG: OnceLock<Option<Mutex<File>>> = OnceLock::new();

fn log_file() -> Option<&'static Mutex<File>> {
    LOG.get_or_init(|| {
        let path = std::env::var_os("SUNTDU_VIEWER_LOG")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from("suntdu-viewer.log"));
        match OpenOptions::new().create(true).append(true).open(&path) {
            Ok(file) => Some(Mutex::new(file)),
            Err(error) => {
                eprintln!(
                    "SunTDU: cannot open diagnostic log {}: {error}",
                    path.display()
                );
                None
            }
        }
    })
    .as_ref()
}

pub fn log(message: &str) {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|time| format!("{}.{:03}", time.as_secs(), time.subsec_millis()))
        .unwrap_or_else(|_| "unknown".to_owned());
    let line = format!("[{timestamp}] {message}\n");
    if let Some(file) = log_file()
        && let Ok(mut file) = file.lock()
    {
        let _ = file.write_all(line.as_bytes());
        let _ = file.flush();
    }
}

pub fn install() {
    log("viewer started");
    let previous_hook = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        log(&format!(
            "PANIC: {info}\nbacktrace:\n{}",
            std::backtrace::Backtrace::force_capture()
        ));
        previous_hook(info);
    }));
}
