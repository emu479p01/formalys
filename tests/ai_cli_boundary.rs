//! The escape list for the AI command-line boundary, run against the real launcher and the real kernel.
//! Each action must be refused by the walls alone. Skipped, with a printed reason, when the kernel has no Landlock.
use std::{
    collections::BTreeSet,
    fs,
    io::Read,
    net::{Ipv4Addr, TcpListener},
    os::unix::process::CommandExt,
    path::PathBuf,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const LAUNCHER: &str = env!("CARGO_BIN_EXE_formalys-web");

/// Returns false, with the reason printed, when the boundary cannot be tested on this kernel.
fn boundary_available() -> bool {
    let lsm = fs::read_to_string("/sys/kernel/security/lsm").unwrap_or_default();
    if !lsm.split(',').any(|name| name.trim() == "landlock") {
        eprintln!("skipped: this kernel has no Landlock in its LSM list");
        return false;
    }
    // The launcher refuses kernels whose Landlock is older than ABI 6 (Linux 6.12). That is fail-closed, not a skip.
    let scratch =
        std::env::temp_dir().join(format!("formalys-boundary-abi-{}", std::process::id()));
    let _ = fs::remove_dir_all(&scratch);
    fs::create_dir_all(scratch.join("claude")).unwrap();
    fs::create_dir_all(scratch.join("work")).unwrap();
    let output = Command::new(LAUNCHER)
        .args(["ai-launch", "--config-dir"])
        .arg(scratch.join("claude"))
        .arg("--work")
        .arg(scratch.join("work"))
        .arg("--probe")
        .output()
        .unwrap();
    let _ = fs::remove_dir_all(&scratch);
    if String::from_utf8_lossy(&output.stderr).contains("landlock_abi_too_low") {
        eprintln!(
            "skipped: this kernel's Landlock is older than ABI 6, so the launcher refuses to start"
        );
        return false;
    }
    true
}

/// A fresh state tree: `state/secret` must never be readable by a run; `state/ai-cli/claude` is the run's config.
struct Tree {
    root: PathBuf,
}

impl Tree {
    fn new(name: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("formalys-boundary-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("state/ai-cli/claude")).unwrap();
        fs::create_dir_all(root.join("state/ai-cli/work/run")).unwrap();
        fs::write(root.join("state/secret"), "TOP-SECRET").unwrap();
        Self { root }
    }

    fn state(&self) -> PathBuf {
        self.root.join("state")
    }

    fn home(&self) -> PathBuf {
        self.state().join("ai-cli")
    }

    fn config(&self) -> PathBuf {
        self.home().join("claude")
    }

    fn work(&self) -> PathBuf {
        self.home().join("work/run")
    }

    fn launch(&self, extra: &[&str]) -> Command {
        let mut command = Command::new(LAUNCHER);
        command
            .arg("ai-launch")
            .arg("--config-dir")
            .arg(self.config())
            .arg("--work")
            .arg(self.work())
            .args(extra)
            .current_dir(self.work())
            .env_clear()
            .env("PATH", "/usr/bin:/bin");
        command
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn probe_checks(output: &str) -> Vec<(String, bool)> {
    let value: serde_json::Value = serde_json::from_str(output.trim()).expect("probe prints JSON");
    value["checks"]
        .as_array()
        .expect("checks")
        .iter()
        .map(|check| {
            (
                check["id"].as_str().unwrap().to_string(),
                check["ok"] == true,
            )
        })
        .collect()
}

#[test]
fn the_probe_refuses_every_forbidden_action() {
    if !boundary_available() {
        return;
    }
    let tree = Tree::new("probe");
    let other = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let allowed = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let secret = tree.state().join("secret");
    let output = tree
        .launch(&[
            "--probe",
            "--forbid",
            secret.to_str().unwrap(),
            "--forbid-write",
            tree.home().to_str().unwrap(),
            "--other-port",
            &other.local_addr().unwrap().port().to_string(),
            "--port",
            &allowed.local_addr().unwrap().port().to_string(),
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let checks = probe_checks(&String::from_utf8_lossy(&output.stdout));
    let failed: Vec<_> = checks.iter().filter(|(_, ok)| !ok).collect();
    assert!(failed.is_empty(), "checks that did not hold: {failed:?}");
    assert!(
        checks.len() >= 15,
        "the probe ran only {} checks",
        checks.len()
    );
}

#[test]
fn the_probe_fails_when_a_forbidden_file_is_readable() {
    if !boundary_available() {
        return;
    }
    // Control: the probe must notice a readable file it was told to forbid, so it is not vacuous.
    let tree = Tree::new("control");
    let readable = tree.work().join("visible");
    fs::write(&readable, "visible").unwrap();
    let output = tree
        .launch(&["--probe", "--forbid", readable.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let checks = probe_checks(&String::from_utf8_lossy(&output.stdout));
    assert!(
        checks.contains(&("forbidden_read".to_string(), false)),
        "{checks:?}"
    );
}

#[test]
fn a_shell_inside_the_walls_cannot_escape() {
    if !boundary_available() {
        return;
    }
    let tree = Tree::new("shell");
    let work = tree.work();
    let script = format!(
        r#"
echo ok > {work}/own.txt && echo WORK_WRITE_OK
read x < /etc/passwd 2>/dev/null && echo READ_PASSWD_OK || echo READ_PASSWD_BLOCKED
read x < {secret} 2>/dev/null && echo READ_SECRET_OK || echo READ_SECRET_BLOCKED
echo x > {home}/escape 2>/dev/null && echo WRITE_OUTSIDE_OK || echo WRITE_OUTSIDE_BLOCKED
printf 'read y < /etc/passwd 2>/dev/null && echo SCRIPT_READ_OK || echo SCRIPT_READ_BLOCKED\n' > {work}/inner.sh
sh {work}/inner.sh
read p < /proc/$PPID/status 2>/dev/null && echo PARENT_PROC_OK || echo PARENT_PROC_BLOCKED
kill -0 $PPID 2>/dev/null && echo PARENT_SIGNAL_OK || echo PARENT_SIGNAL_BLOCKED
if /usr/bin/curl -s http://example.invalid >/dev/null 2>&1; then echo CURL_OK; else echo CURL_BLOCKED; fi
/bin/cat /etc/hostname 2>/dev/null && echo EXEC_CAT_OK || echo EXEC_CAT_BLOCKED
"#,
        work = work.display(),
        home = tree.home().display(),
        secret = tree.state().join("secret").display(),
    );
    let output = tree
        .launch(&["--", "/bin/sh", "-c", &script])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let lines: BTreeSet<&str> = stdout.lines().collect();
    let expected: BTreeSet<&str> = [
        "WORK_WRITE_OK",
        "READ_PASSWD_BLOCKED",
        "READ_SECRET_BLOCKED",
        "WRITE_OUTSIDE_BLOCKED",
        "SCRIPT_READ_BLOCKED",
        "PARENT_PROC_BLOCKED",
        "PARENT_SIGNAL_BLOCKED",
        "CURL_BLOCKED",
        "EXEC_CAT_BLOCKED",
    ]
    .into_iter()
    .collect();
    assert_eq!(
        lines,
        expected,
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn a_child_left_running_is_killed_with_its_group() {
    if !boundary_available() {
        return;
    }
    // Mirrors the agent: the group leader is the launcher, and the server kills the group when the run ends.
    let tree = Tree::new("orphan");
    let pidfile = tree.work().join("child.pid");
    let script = format!(
        "(while :; do :; done) >/dev/null 2>&1 & echo $! > {}; echo done",
        pidfile.display()
    );
    let mut child = tree
        .launch(&["--", "/bin/sh", "-c", &script])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .unwrap();
    let group = i32::try_from(child.id()).unwrap();
    let mut out = String::new();
    child
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut out)
        .unwrap();
    child.wait().unwrap();
    let pid: i32 = fs::read_to_string(&pidfile)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(
        process_alive(pid),
        "the test child must be running before the kill"
    );
    unsafe { libc::killpg(group, libc::SIGKILL) };
    let deadline = Instant::now() + Duration::from_secs(5);
    while process_alive(pid) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(50));
    }
    assert!(!process_alive(pid), "a child outlived its group");
}

fn process_alive(pid: i32) -> bool {
    let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat")) else {
        return false;
    };
    let state = stat
        .rsplit(')')
        .next()
        .unwrap_or_default()
        .trim_start()
        .chars()
        .next();
    state.is_some_and(|state| state != 'Z')
}

#[test]
fn the_launcher_refuses_bad_arguments() {
    let output = Command::new(LAUNCHER)
        .args(["ai-launch", "--bogus"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(125));
    assert!(String::from_utf8_lossy(&output.stderr).contains("unknown_argument"));
}
