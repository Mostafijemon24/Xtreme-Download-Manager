//! Startup safety: crash logging, one-time move of an older data folder, and opening
//! the core without ever aborting the app because of a bad database.

use crate::core::{AppPaths, Core, RunMode};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Where XDM writes its log (macOS: ~/Library/Logs/XDM; elsewhere inside the data folder).
pub fn log_dir() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        if let Some(h) = dirs::home_dir() {
            return h.join("Library/Logs/XDM");
        }
    }
    crate::ipc::default_data_dir().join("logs")
}

pub fn log_line(msg: &str) {
    let dir = log_dir();
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("xdm.log")) {
        let _ = writeln!(f, "{} {}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"), msg);
    }
}

/// Record every panic with its location and backtrace, so a crash can be diagnosed.
pub fn install_panic_logger() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let bt = std::backtrace::Backtrace::force_capture();
        log_line(&format!("PANIC {} {info}\n{bt}", env!("CARGO_PKG_VERSION")));
        prev(info);
    }));
}

/// Earlier builds kept their database in a folder whose name other apps also use.
/// Copy it (never move it) into XDM's own folder the first time XDM runs.
fn import_previous_data(data_dir: &Path) {
    let target = data_dir.join("xdm.sqlite");
    if target.exists() {
        return;
    }
    let Some(base) = dirs::data_dir() else { return };
    let old_folder = base.join(concat!("Download", "Pro"));
    let old_db = old_folder.join(concat!("download", "pro.sqlite"));
    if !old_db.exists() {
        return;
    }
    let _ = std::fs::create_dir_all(data_dir);
    // Copy the main file and its write-ahead log together so the copy is consistent.
    let mut ok = std::fs::copy(&old_db, &target).is_ok();
    for ext in ["-wal", "-shm"] {
        let src = PathBuf::from(format!("{}{ext}", old_db.display()));
        if src.exists() {
            ok &= std::fs::copy(&src, format!("{}{ext}", target.display())).is_ok();
        }
    }
    log_line(&format!("imported previous download list from {} ({})", old_db.display(), if ok { "ok" } else { "partial" }));
}

/// Move a database that can't be opened out of the way (kept for recovery).
fn set_aside(data_dir: &Path) -> Option<PathBuf> {
    let db = data_dir.join("xdm.sqlite");
    if !db.exists() {
        return None;
    }
    let stamp = crate::util::now();
    let kept = data_dir.join(format!("xdm.sqlite.unreadable-{stamp}"));
    std::fs::rename(&db, &kept).ok()?;
    for ext in ["-wal", "-shm"] {
        let p = PathBuf::from(format!("{}{ext}", db.display()));
        let _ = std::fs::rename(&p, format!("{}{ext}", kept.display()));
    }
    Some(kept)
}

/// Open the core. A damaged or incompatible database never stops XDM from starting:
/// it is set aside (not deleted) and a fresh one is created, with a notice for the person.
pub fn open_core(data_dir: PathBuf, resource_dir: Option<PathBuf>, mode: RunMode) -> Result<(Arc<Core>, Option<String>), String> {
    if !mode.is_test() {
        import_previous_data(&data_dir);
    }
    let paths = || AppPaths { data_dir: data_dir.clone(), resource_dir: resource_dir.clone() };
    match Core::open(paths(), mode.clone()) {
        Ok(c) => Ok((c, None)),
        Err(first) => {
            log_line(&format!("startup: couldn't open the download list: {first:#}"));
            let kept = set_aside(&data_dir);
            match Core::open(paths(), mode.clone()) {
                Ok(c) => {
                    let note = match kept {
                        Some(k) => format!("XDM couldn't read its saved download list ({first}), so it started with a new one. The old file was kept at {}.", k.display()),
                        None => format!("XDM had a problem with its saved settings ({first}) and started fresh."),
                    };
                    log_line(&note);
                    Ok((c, Some(note)))
                }
                Err(second) => {
                    // Last resort: run from a temporary folder so the app still opens.
                    log_line(&format!("startup: fresh database also failed: {second:#}"));
                    let tmp = std::env::temp_dir().join(format!("xdm-recovery-{}", uuid::Uuid::new_v4()));
                    Core::open(AppPaths { data_dir: tmp, resource_dir: resource_dir.clone() }, mode)
                        .map(|c| (c, Some(format!("XDM couldn't use its data folder {} ({second}). It is running with temporary storage; downloads still work but the list won't be kept.", data_dir.display()))))
                        .map_err(|e| e.to_string())
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unreadable_database_does_not_stop_startup() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("xdm.sqlite"), b"this is not a database file at all, just junk bytes......").unwrap();
        let (core, note) = open_core(dir.path().to_path_buf(), None, RunMode::SelfTest(dir.path().join("r.json"))).unwrap();
        assert!(note.unwrap().contains("new one"));
        assert!(core.all().is_empty());
        assert!(std::fs::read_dir(dir.path()).unwrap().any(|e| e.unwrap().file_name().to_string_lossy().starts_with("xdm.sqlite.unreadable-")));
    }

    #[test]
    fn conflicting_old_table_layout_is_handled() {
        // The crash in the screenshot: a `downloads` table from another app/version.
        let dir = tempfile::tempdir().unwrap();
        let c = rusqlite::Connection::open(dir.path().join("xdm.sqlite")).unwrap();
        c.execute_batch("CREATE TABLE downloads (id TEXT PRIMARY KEY, json TEXT NOT NULL); INSERT INTO downloads VALUES ('a', '{\"url\":\"https://example.com/f.zip\",\"name\":\"f.zip\",\"status\":\"completed\",\"completedAt\":1700000000}');").unwrap();
        drop(c);
        let (core, note) = open_core(dir.path().to_path_buf(), None, RunMode::SelfTest(dir.path().join("r.json"))).unwrap();
        assert!(note.is_none(), "converted, not discarded");
        assert_eq!(core.all().len(), 1);
    }
}
