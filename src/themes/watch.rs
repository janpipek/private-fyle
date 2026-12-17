//! Watching the user themes folder for changes made outside fyle.

use std::path::Path;
use std::sync::mpsc::{self, Receiver};

use notify::{EventKind, RecursiveMode, Watcher};

use super::catalog::is_theme_file_name;

/// Watches one folder and reports whether a theme (`.json`) file changed.
pub struct ThemeWatcher {
    _watcher: notify::RecommendedWatcher,
    events: Receiver<()>,
}

impl ThemeWatcher {
    /// Watches `dir` (not its subfolders). Errors are `"<dir>: <error>"`.
    pub fn new(dir: &Path) -> Result<Self, String> {
        let (tx, events) = mpsc::channel();
        let mut watcher =
            notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                let Ok(event) = event else { return };
                let relevant = matches!(
                    event.kind,
                    EventKind::Create(_)
                        | EventKind::Modify(_)
                        | EventKind::Remove(_)
                        | EventKind::Any
                );
                if relevant && event.paths.iter().any(|p| is_theme_file_name(p)) {
                    let _ = tx.send(());
                }
            })
            .map_err(|e| format!("{}: {e}", dir.display()))?;
        watcher
            .watch(dir, RecursiveMode::NonRecursive)
            .map_err(|e| format!("{}: {e}", dir.display()))?;
        Ok(Self {
            _watcher: watcher,
            events,
        })
    }

    /// Whether a theme file changed since the last call.
    pub fn changed(&self) -> bool {
        let mut any = false;
        while self.events.try_recv().is_ok() {
            any = true;
        }
        any
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::ThemeWatcher;

    fn poll(watcher: &ThemeWatcher, limit: Duration) -> bool {
        let start = Instant::now();
        while start.elapsed() < limit {
            if watcher.changed() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }

    #[test]
    fn reports_json_files_only() {
        let dir = tempfile::TempDir::new().expect("temp dir");
        let Ok(watcher) = ThemeWatcher::new(dir.path()) else {
            eprintln!("skipped: file watching is unavailable here");
            return;
        };
        std::fs::write(dir.path().join("notes.txt"), "x").expect("write txt");
        assert!(!poll(&watcher, Duration::from_millis(500)));
        std::fs::write(dir.path().join("a.json"), "{}").expect("write json");
        assert!(poll(&watcher, Duration::from_secs(3)));
    }
}
