//! Optional local status only. No transcript, task, model, screen or account data crosses this boundary.
use crate::ui::Face;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, mpsc};
use std::thread::JoinHandle;

type Writer = (mpsc::Sender<Option<&'static str>>, JoinHandle<()>);
#[derive(Default)]
struct Control {
    writer: Option<Writer>,
    enabled: bool,
    closed: bool,
    last: Option<&'static str>,
}
pub(super) struct File {
    directory: PathBuf,
    control: Mutex<Control>,
}

fn state(face: &Face, running: bool) -> &'static str {
    if !running {
        "stopped"
    } else if face.question.is_some() {
        "confirming"
    } else if face.bar.as_ref().is_some_and(|bar| bar.stop && bar.moves) {
        "working"
    } else if face.off {
        "paused"
    } else if face.lost || face.open && !face.up {
        "offline"
    } else if face.bar.as_ref().is_some_and(|bar| bar.stop) {
        "paused"
    } else if face.hears || face.mic || face.live && face.open && face.up {
        "listening"
    } else if !face.open {
        "paused"
    } else {
        "idle"
    }
}

impl File {
    /// Constructing a disabled exporter performs no filesystem access and starts no worker.
    pub(super) fn new(directory: PathBuf) -> Self {
        Self { directory, control: Mutex::new(Control::default()) }
    }

    /// Called with the current face; only the resulting fixed state value is sent to the writer.
    pub(super) fn update(&self, enabled: bool, face: &Face, running: bool) {
        let mut c = self.control.lock().unwrap();
        if c.closed || !enabled && !c.enabled {
            return;
        }
        if c.writer.is_none() {
            let (tx, rx) = mpsc::channel();
            let directory = self.directory.clone();
            let Ok(worker) = std::thread::Builder::new().name("sayhand-status".into()).spawn(move || {
                while let Ok(Some(state)) = rx.recv() {
                    let _ = write_snapshot(&directory, state);
                }
            }) else {
                return;
            };
            c.writer = Some((tx, worker));
        }
        c.enabled = enabled;
        let next = if enabled { state(face, running) } else { "stopped" };
        if c.last != Some(next) && c.writer.as_ref().unwrap().0.send(Some(next)).is_ok() {
            c.last = Some(next);
        }
    }

    /// Exit is the one flush barrier: finish queued writes and publish stopped before the process leaves.
    pub(super) fn close(&self) {
        let writer = {
            let mut c = self.control.lock().unwrap();
            c.closed = true;
            let writer = c.writer.take();
            if let Some((tx, _)) = &writer {
                if c.enabled && c.last != Some("stopped") {
                    let _ = tx.send(Some("stopped"));
                }
                let _ = tx.send(None);
            }
            c.enabled = false;
            writer
        };
        if let Some((_, worker)) = writer {
            let _ = worker.join();
        }
    }
}
impl Drop for File {
    fn drop(&mut self) {
        self.close();
    }
}

fn write_snapshot(directory: &Path, state: &str) -> std::io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    std::fs::create_dir_all(directory)?;
    let temp = directory.join(format!(".sayhand-status-{}-{}.tmp", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&temp)?;
    let result = (|| {
        writeln!(file, "{{\"version\":1,\"state\":\"{state}\"}}")?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temp, directory.join("sayhand-status.json"))
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    } // Only our exclusively created temporary file.
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overlay::Bar;

    fn directory(name: &str) -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        std::env::temp_dir().join(format!("sayhand-status-{name}-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)))
    }
    fn work() -> Bar {
        Bar { text: "private task and screen content".into(), stop: true, moves: true, screen: [123, 456, 789, 999], scale: 1.25 }
    }
    fn read(path: &Path) -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(path.join("sayhand-status.json")).unwrap()).unwrap()
    }
    fn wait(path: &Path, expected: &str) {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            if std::fs::read(path.join("sayhand-status.json")).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()).is_some_and(|v| v["state"] == expected) {
                break;
            }
            assert!(std::time::Instant::now() < until, "state was not written");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[test]
    fn fixed_state_priority_does_not_read_private_text() {
        let mut f = Face { open: true, up: true, live: true, mic: true, bar: Some(work()), ..Default::default() };
        assert_eq!(state(&f, true), "working");
        f.off = true;
        f.lost = true;
        f.question = Some("private confirmation text".into());
        assert_eq!(state(&f, true), "confirming");
        assert_eq!(state(&f, false), "stopped");
        assert_eq!(state(&Face { off: true, ..Default::default() }, true), "paused");
        assert_eq!(state(&Face { lost: true, ..Default::default() }, true), "offline");
        assert_eq!(state(&Face { open: true, ..Default::default() }, true), "offline");
        assert_eq!(state(&Face { open: true, up: true, ..Default::default() }, true), "idle");
        assert_eq!(state(&Face { open: true, up: true, hears: true, ..Default::default() }, true), "listening");
        assert_eq!(state(&Face { bar: Some(Bar { moves: false, ..work() }), ..Default::default() }, true), "paused");
    }

    #[test]
    fn disabled_by_default_never_touches_the_directory_or_existing_file() {
        let path = directory("disabled");
        let file = File::new(path.clone());
        file.update(false, &Face::default(), true);
        file.close();
        assert!(!path.exists());
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("sayhand-status.json"), "existing user content").unwrap();
        let file = File::new(path.clone());
        file.update(false, &Face::default(), false);
        file.close();
        assert_eq!(std::fs::read_to_string(path.join("sayhand-status.json")).unwrap(), "existing user content");
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn updates_export_only_two_fixed_fields_and_close_flushes_stopped() {
        let path = directory("writes");
        let file = File::new(path.clone());
        file.update(true, &Face { question: Some("DO NOT EXPORT".into()), bar: Some(work()), ..Default::default() }, true);
        wait(&path, "confirming");
        assert_eq!(read(&path), serde_json::json!({"version":1,"state":"confirming"}));
        file.update(true, &Face { bar: Some(work()), ..Default::default() }, true);
        wait(&path, "working");
        file.close();
        file.close();
        assert_eq!(read(&path), serde_json::json!({"version":1,"state":"stopped"}));
        assert_eq!(std::fs::read_dir(&path).unwrap().count(), 1);
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn unchanged_status_and_repeated_disable_do_not_write_again() {
        let path = directory("dedup");
        let file = File::new(path.clone());
        let face = Face { open: true, up: true, ..Default::default() };
        file.update(true, &face, true);
        wait(&path, "idle");
        std::fs::write(path.join("sayhand-status.json"), "unchanged sentinel").unwrap();
        file.update(true, &face, true);
        // A test-only barrier after the update, without close() intentionally replacing it by stopped.
        let (tx, worker) = file.control.lock().unwrap().writer.take().unwrap();
        tx.send(None).unwrap();
        worker.join().unwrap();
        assert_eq!(std::fs::read_to_string(path.join("sayhand-status.json")).unwrap(), "unchanged sentinel");
        file.close();
        let file = File::new(path.clone());
        file.update(true, &face, true);
        wait(&path, "idle");
        file.update(false, &face, true);
        wait(&path, "stopped");
        std::fs::write(path.join("sayhand-status.json"), "disabled sentinel").unwrap();
        file.update(false, &face, false);
        file.close();
        assert_eq!(std::fs::read_to_string(path.join("sayhand-status.json")).unwrap(), "disabled sentinel");
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn atomic_replacement_preserves_other_files_and_reenable_is_supported() {
        let path = directory("replace");
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("keep.txt"), "user file").unwrap();
        std::fs::write(path.join("sayhand-status.json"), "old snapshot").unwrap();
        let file = File::new(path.clone());
        file.update(true, &Face { open: true, up: true, ..Default::default() }, true);
        wait(&path, "idle");
        file.update(false, &Face::default(), false);
        wait(&path, "stopped");
        file.update(true, &Face { open: true, up: true, hears: true, ..Default::default() }, true);
        wait(&path, "listening");
        file.close();
        assert_eq!(std::fs::read_to_string(path.join("keep.txt")).unwrap(), "user file");
        assert_eq!(read(&path)["state"], "stopped");
        assert_eq!(std::fs::read_dir(&path).unwrap().count(), 2);
        std::fs::remove_dir_all(path).unwrap();
    }
}
