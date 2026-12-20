//! Runs the real binary. There is no config file, so `chat` starts the daemon
//! and then fails without calling a provider.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

/// A private config directory, and so a private daemon.
struct Sandbox {
    root: PathBuf,
}

impl Sandbox {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("mobius-e2e-{}", rand::random::<u64>()));
        fs::create_dir_all(&root).unwrap();
        Sandbox { root }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_mobius"));
        command
            .args(args)
            .env("XDG_CONFIG_HOME", &self.root)
            .env("APPDATA", &self.root)
            .stdin(Stdio::null());
        command
    }

    /// Runs to the end of the captured output, as `$(...)` in a shell does.
    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    /// Fails for lack of a config, which proves that the daemon answered.
    fn chat(&self) {
        assert_reached_daemon(&self.run(&["chat", "--prompt", "hi"]));
    }

    fn status(&self) -> String {
        let output = self.run(&["daemon", "status"]);
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_string()
    }

    fn pid(&self) -> u32 {
        let state = self.state();
        let pid = state["pid"].as_u64().unwrap() as u32;
        assert!(self.status().starts_with(&format!("running (pid {pid},")));
        pid
    }

    fn state_path(&self) -> PathBuf {
        self.root.join("mobius").join("daemon").join("daemon.json")
    }

    fn state(&self) -> serde_json::Value {
        serde_json::from_slice(&fs::read(self.state_path()).unwrap()).unwrap()
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let stopped = self.command(&["daemon", "stop"]).output();
        let _ = fs::remove_dir_all(&self.root);
        if !std::thread::panicking() {
            let stopped = stopped.unwrap();
            assert!(stopped.status.success(), "left a daemon behind: {stopped:?}");
        }
    }
}

fn assert_reached_daemon(output: &Output) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("can not load config"), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert_eq!(output.status.code(), Some(1));
}

fn kill(pid: u32) {
    let pid = pid.to_string();
    let status = if cfg!(windows) {
        Command::new("taskkill").args(["/F", "/PID", &pid]).status()
    } else {
        Command::new("kill").args(["-9", &pid]).status()
    };
    assert!(status.unwrap().success());
}

#[test]
fn starts_on_demand_without_blocking_captured_output() {
    let sandbox = Sandbox::new();
    assert_eq!(sandbox.status(), "not running");

    let mut child = sandbox
        .command(&["chat", "--prompt", "hi"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut pipes = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
    let (done, finished) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        std::io::copy(&mut pipes.0, &mut std::io::sink()).unwrap();
        std::io::copy(&mut pipes.1, &mut std::io::sink()).unwrap();
        done.send(()).unwrap();
    });
    finished
        .recv_timeout(Duration::from_secs(20))
        .expect("the daemon kept the caller's output open");
    child.wait().unwrap();

    let pid = sandbox.pid();
    sandbox.chat();
    assert_eq!(sandbox.pid(), pid, "the daemon should be reused");
}

#[test]
fn simultaneous_first_runs_share_one_daemon() {
    let sandbox = Sandbox::new();
    let children: Vec<_> = (0..8)
        .map(|_| {
            sandbox
                .command(&["chat", "--prompt", "hi"])
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    for child in children {
        assert_reached_daemon(&child.wait_with_output().unwrap());
    }
    let log = fs::read_to_string(sandbox.state_path().with_file_name("daemon.log")).unwrap();
    assert_eq!(log.matches("listening on port").count(), 1, "{log}");
    sandbox.pid();

    // Daemons that lost the race must not take over from the one that won.
    let output = sandbox.run(&["daemon", "stop"]);
    assert!(output.status.success(), "{output:?}");
    sleep(Duration::from_millis(500));
    assert_eq!(sandbox.status(), "not running");
}

#[test]
fn recovers_from_a_killed_daemon() {
    let sandbox = Sandbox::new();
    sandbox.chat();
    let old = sandbox.pid();
    kill(old);
    let deadline = Instant::now() + Duration::from_secs(5);
    while sandbox.status() != "not running" {
        assert!(Instant::now() < deadline, "the daemon survived");
        sleep(Duration::from_millis(50));
    }
    assert!(sandbox.state_path().exists(), "the state should be stale");
    sandbox.chat();
    assert_ne!(sandbox.pid(), old);
}

#[test]
fn replaces_a_daemon_of_another_version() {
    let sandbox = Sandbox::new();
    sandbox.chat();
    let old = sandbox.pid();
    let mut state = sandbox.state();
    state["version"] = "0.0.0".into();
    fs::write(sandbox.state_path(), state.to_string()).unwrap();
    sandbox.chat();
    assert_ne!(sandbox.pid(), old);
    assert_eq!(sandbox.state()["version"], env!("CARGO_PKG_VERSION"));
}

#[test]
fn stops_on_request() {
    let sandbox = Sandbox::new();
    sandbox.chat();
    let output = sandbox.run(&["daemon", "stop"]);
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "stopped");
    assert_eq!(sandbox.status(), "not running");
    assert!(!sandbox.state_path().exists());
    let output = sandbox.run(&["daemon", "stop"]);
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "not running");
}
