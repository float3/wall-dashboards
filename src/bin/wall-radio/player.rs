//! One supervised mpv per playing station.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::ipc;
use crate::station::Source;
use wall_dashboards::now;

/// How often a worker looks whether its mpv is still there.
const TICK: Duration = Duration::from_millis(200);
/// A player that lasted this long was working, so its next restart is quick.
const SETTLED: Duration = Duration::from_secs(60);
const DELAY_FACTOR_MAX: u32 = 20;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    /// Not meant to play.
    #[default]
    Stopped,
    /// mpv runs, but no sound comes out yet, or not at the moment.
    Connecting,
    Playing,
    /// mpv exited; another one starts shortly.
    Restarting,
    /// mpv cannot be started at all; tried again all the same.
    Failed,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    #[serde(rename = "status")]
    pub phase: Phase,
    pub title: Option<String>,
    pub restarts: u32,
    pub last_error: Option<String>,
    pub started_at: u64,
}

impl Status {
    fn started(&mut self) {
        self.phase = Phase::Connecting;
        self.title = None;
        self.started_at = now() as u64;
    }

    fn exited(&mut self, reason: String) {
        self.phase = Phase::Restarting;
        self.title = None;
        self.restarts += 1;
        self.last_error = Some(reason);
    }

    fn failed(&mut self, reason: String) {
        self.phase = Phase::Failed;
        self.title = None;
        self.last_error = Some(reason);
    }

    pub fn heard(&mut self, change: ipc::Change) {
        match change {
            ipc::Change::Title(title) => self.title = title,
            ipc::Change::Audible => self.phase = Phase::Playing,
            ipc::Change::Silent => self.phase = Phase::Connecting,
        }
    }
}

pub type Shared = Arc<Mutex<Status>>;

struct Worker {
    source: Source,
    status: Shared,
    stop: Sender<()>,
    thread: JoinHandle<()>,
}

/// How mpv is run; everything a worker needs besides its source.
#[derive(Clone)]
pub struct Setup {
    pub mpv: PathBuf,
    /// Private to this user: whoever reaches a socket in it commands mpv.
    pub sockets: PathBuf,
    pub restart_delay: Duration,
}

pub struct Player {
    setup: Setup,
    state: Mutex<Workers>,
}

#[derive(Default)]
struct Workers {
    by_id: HashMap<String, Worker>,
    launched: u64,
}

impl Player {
    pub fn new(setup: Setup) -> Player {
        Player {
            setup,
            state: Mutex::default(),
        }
    }

    /// Play `source` for this station, restarting mpv only if it changed.
    pub fn play(&self, id: &str, source: Source) {
        let mut state = self.state.lock().unwrap();
        if state.by_id.get(id).is_some_and(|w| w.source == source) {
            return;
        }
        state.halt(id);
        state.launched += 1;
        let socket = self
            .setup
            .sockets
            .join(format!("mpv-{}.sock", state.launched));
        let status = Shared::default();
        let (stop, stopped) = channel();
        let thread = thread::spawn({
            let setup = self.setup.clone();
            let source = source.clone();
            let status = status.clone();
            move || supervise(&setup, &source, &socket, &status, &stopped)
        });
        let worker = Worker {
            source,
            status,
            stop,
            thread,
        };
        state.by_id.insert(id.to_string(), worker);
    }

    pub fn stop(&self, id: &str) {
        self.state.lock().unwrap().halt(id);
    }

    /// Not playing at all reads as the default status, `Stopped`.
    pub fn status(&self, id: &str) -> Status {
        let state = self.state.lock().unwrap();
        state
            .by_id
            .get(id)
            .map(|w| w.status.lock().unwrap().clone())
            .unwrap_or_default()
    }
}

impl Workers {
    /// Returns once the old mpv is gone, so that two never share an output.
    fn halt(&mut self, id: &str) {
        if let Some(worker) = self.by_id.remove(id) {
            let _ = worker.stop.send(());
            let _ = worker.thread.join();
        }
    }
}

impl Drop for Workers {
    fn drop(&mut self) {
        for id in self.by_id.keys().cloned().collect::<Vec<_>>() {
            self.halt(&id);
        }
    }
}

/// The arguments are a list, never a shell line, and everything after `--` is
/// a file or URL to mpv, never an option.
fn arguments(source: &Source, socket: &Path) -> Vec<OsString> {
    let mut ipc = OsString::from("--input-ipc-server=");
    ipc.push(socket);
    let mut args: Vec<OsString> = [
        // The user's own mpv.conf and scripts have no business here, and a
        // radio stream needs neither yt-dlp nor a playlist that points at
        // local files.
        "--no-config",
        "--load-scripts=no",
        "--ytdl=no",
        "--load-unsafe-playlists=no",
        "--no-video",
        "--no-terminal",
        "--idle=no",
        "--cache=yes",
        "--ao=pulse",
    ]
    .map(OsString::from)
    .into();
    if let Some(output) = &source.output {
        args.push(format!("--audio-device=pulse/{output}").into());
    }
    args.push(ipc);
    args.push("--".into());
    args.push((&source.url).into());
    args
}

fn supervise(
    setup: &Setup,
    source: &Source,
    socket: &Path,
    status: &Shared,
    stopped: &Receiver<()>,
) {
    let mut factor = 1;
    loop {
        let began = Instant::now();
        let _ = std::fs::remove_file(socket);
        status.lock().unwrap().started();
        let spawned = Command::new(&setup.mpv)
            .args(arguments(source, socket))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn();
        match spawned {
            Ok(child) => match watch(child, socket, status, stopped) {
                Some(reason) => status.lock().unwrap().exited(reason),
                None => break,
            },
            Err(err) => {
                let reason = format!("cannot start mpv: {err}");
                status.lock().unwrap().failed(reason);
            }
        }

        if began.elapsed() > SETTLED {
            factor = 1;
        }
        // Anything but the time running out is the wish to stop.
        let wait = stopped.recv_timeout(setup.restart_delay * factor);
        if wait != Err(RecvTimeoutError::Timeout) {
            break;
        }
        factor = (factor * 2).min(DELAY_FACTOR_MAX);
    }
    let _ = std::fs::remove_file(socket);
}

/// Follow one mpv until it exits, and say why, or until told to stop.
fn watch(
    mut child: Child,
    socket: &Path,
    status: &Shared,
    stopped: &Receiver<()>,
) -> Option<String> {
    let mut link = None;
    loop {
        if stopped.recv_timeout(TICK) != Err(RecvTimeoutError::Timeout) {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        match child.try_wait() {
            Ok(None) => {}
            Ok(Some(code)) => {
                // Closes the link first, so that nothing it still had to say
                // lands in the next run.
                drop(link);
                return Some(format!("mpv exited: {code}"));
            }
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                return Some(format!("lost mpv: {err}"));
            }
        }
        // mpv takes a moment to create its socket.
        if link.is_none() {
            link = ipc::connect(socket, status.clone()).ok();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(url: &str, output: Option<&str>) -> Source {
        Source {
            url: url.to_string(),
            output: output.map(str::to_string),
        }
    }

    #[test]
    fn the_url_is_never_an_option() {
        let args = arguments(&source("http://a.example/", Some("usb")), Path::new("s"));
        let args: Vec<&str> = args.iter().map(|a| a.to_str().unwrap()).collect();
        assert_eq!(args[args.len() - 2..], ["--", "http://a.example/"]);
        assert!(args.contains(&"--audio-device=pulse/usb"));
        assert!(args.contains(&"--input-ipc-server=s"));
        for flag in ["--no-config", "--ytdl=no", "--load-unsafe-playlists=no"] {
            assert!(args.contains(&flag), "{flag}");
        }
    }

    #[test]
    fn no_output_means_the_default_sink() {
        let args = arguments(&source("http://a.example/", None), Path::new("s"));
        let device = |a: &OsString| a.to_str().unwrap().starts_with("--audio-device");
        assert!(!args.iter().any(device));
    }

    #[test]
    fn says_when_mpv_is_missing() {
        let player = Player::new(Setup {
            mpv: "/nonexistent/mpv".into(),
            sockets: std::env::temp_dir(),
            restart_delay: Duration::from_secs(30),
        });
        player.play("1", source("http://a.example/", None));
        let began = Instant::now();
        while player.status("1").phase != Phase::Failed {
            assert!(began.elapsed() < Duration::from_secs(10));
            thread::sleep(Duration::from_millis(10));
        }
        assert!(player
            .status("1")
            .last_error
            .unwrap()
            .contains("cannot start mpv"));
        player.stop("1");
        assert_eq!(player.status("1"), Status::default());
    }

    /// Against a stand-in mpv that writes down what it was given.
    #[cfg(unix)]
    mod supervised {
        use super::*;
        use crate::testing::TempDir;
        use std::os::unix::fs::PermissionsExt;

        fn player(dir: &TempDir, script: &str) -> Player {
            let mpv = dir.path().join("mpv");
            // Moved into place by a shell: a script this process itself had
            // open for writing can fail to start while another test forks.
            let body = format!("#!/bin/sh\ncd '{}'\n{script}\n", dir.path().display());
            let staged = dir.path().join("mpv.new");
            std::fs::write(&staged, body).unwrap();
            std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o700)).unwrap();
            let copy = Command::new("cp").arg("-p").args([&staged, &mpv]).status();
            assert!(copy.unwrap().success());
            Player::new(Setup {
                mpv,
                sockets: dir.path().to_path_buf(),
                restart_delay: Duration::from_millis(20),
            })
        }

        fn eventually(what: &str, check: impl Fn() -> bool) {
            let began = Instant::now();
            while !check() {
                assert!(began.elapsed() < Duration::from_secs(20), "never: {what}");
                thread::sleep(Duration::from_millis(10));
            }
        }

        #[test]
        fn restarts_what_exits() {
            let dir = TempDir::new();
            let player = player(&dir, "echo run >> runs; exit 3");
            player.play("1", source("http://a.example/", None));
            eventually("two restarts", || player.status("1").restarts >= 2);
            let error = player.status("1").last_error.unwrap();
            assert!(error.contains('3'), "{error}");

            player.stop("1");
            let runs = || std::fs::read_to_string(dir.path().join("runs")).unwrap();
            let before = runs();
            thread::sleep(Duration::from_millis(300));
            assert_eq!(runs(), before);
        }

        #[test]
        fn restarts_only_for_a_new_source() {
            let dir = TempDir::new();
            let player = player(&dir, "echo $$ >> pids; exec sleep 60");
            let pids = || -> Vec<String> {
                std::fs::read_to_string(dir.path().join("pids"))
                    .unwrap_or_default()
                    .lines()
                    .map(str::to_string)
                    .collect()
            };
            player.play("1", source("http://a.example/", None));
            eventually("a start", || pids().len() == 1);
            player.play("1", source("http://a.example/", None));
            player.play("1", source("http://b.example/", None));
            eventually("a second start", || pids().len() == 2);
            let alive = |pid: &str| Path::new("/proc").join(pid).exists();
            assert!(!alive(&pids()[0]));
            assert!(alive(&pids()[1]));
            player.stop("1");
            assert!(!alive(&pids()[1]));
        }

        #[test]
        fn passes_a_hostile_url_untouched() {
            let dir = TempDir::new();
            let player = player(&dir, "printf '%s\\n' \"$@\" > args; exec sleep 60");
            let url = "http://a.example/$(touch${IFS}owned);`id`&--script=x";
            player.play("1", source(url, None));
            let args = || std::fs::read_to_string(dir.path().join("args")).unwrap_or_default();
            eventually("arguments", || args().ends_with(&format!("--\n{url}\n")));
            assert!(!dir.path().join("owned").exists());
        }
    }
}
