//! Keeps the screen awake while a video is playing.

use std::io::ErrorKind;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};

#[derive(Default)]
pub struct Awake {
    child: Option<Child>,
    failed: bool,
}

impl Awake {
    pub fn set(&mut self, on: bool) {
        if !on {
            self.failed = false;
            self.stop();
            return;
        }
        if let Some(child) = &mut self.child {
            // if the inhibitor exited on its own, do not spawn a new one every frame
            if matches!(child.try_wait(), Ok(Some(_))) {
                self.child = None;
                self.failed = true;
            }
            return;
        }
        if self.failed {
            return;
        }
        match spawn() {
            Some(child) => self.child = Some(child),
            None => self.failed = true,
        }
    }

    fn stop(&mut self) {
        let Some(mut child) = self.child.take() else { return };
        // kill the process group so `tail` ends along with the inhibitor wrapper
        kill_group(child.id());
        let _ = child.kill();
        let _ = child.wait();
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        self.stop();
    }
}

fn spawn() -> Option<Child> {
    let pid = format!("--pid={}", std::process::id());
    for tool in ["elogind-inhibit", "systemd-inhibit"] {
        let started = Command::new(tool)
            .args([
                "--what=idle",
                "--who=Toren Viewer",
                "--why=A video is playing",
                "tail",
                &pid,
                "-f",
                "/dev/null",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            // own process group so stopping can end both the inhibitor and `tail`
            .process_group(0)
            .spawn();
        match started {
            Ok(child) => return Some(child),
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(_) => return None,
        }
    }
    None
}

fn kill_group(pgid: u32) {
    let group = format!("-{pgid}");
    let _ = Command::new("kill")
        .args(["--", &group])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}
