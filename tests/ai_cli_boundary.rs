//! The escape list for the AI command-line boundary, run against the real launcher and the real kernel.
//! Each action must be refused by the walls alone. Skipped, with a printed reason, when the kernel has no Landlock.
use std::{
    collections::BTreeSet,
    fs,
    io::Read,
    net::{Ipv4Addr, TcpListener},
    os::unix::{
        fs::{DirBuilderExt, MetadataExt},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const LAUNCHER: &str = env!("CARGO_BIN_EXE_formalys-web");

/// Decides with the kernel itself whether the boundary can be tested here. Returns false, with the reason
/// printed, only when the kernel lacks a wall the launcher needs; a capable kernel always runs the tests.
fn boundary_available() -> bool {
    // Landlock: the ABI query (version flag) answers with the ABI number, or fails when Landlock is off.
    let abi = unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            std::ptr::null::<u8>(),
            0usize,
            1u32,
        )
    };
    if abi <= 0 {
        eprintln!("skipped: the kernel has no Landlock (landlock_create_ruleset is refused)");
        return false;
    }
    if abi < 6 {
        eprintln!("skipped: the kernel's Landlock is ABI {abi}; the walls need ABI 6 (Linux 6.12)");
        return false;
    }
    if unsafe { libc::prctl(libc::PR_GET_SECCOMP, 0, 0, 0, 0) } < 0 {
        eprintln!("skipped: the kernel refuses seccomp filters");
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
        // Unique per test and per run: tests run in parallel and must not share a tree.
        let unique = format!(
            "{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |time| time.as_nanos())
        );
        let root = std::env::temp_dir().join(format!("formalys-boundary-{unique}"));
        let _ = fs::remove_dir_all(&root);
        // Private like the server's own directories: mode 0700, owned by this user.
        let private = || {
            let mut builder = fs::DirBuilder::new();
            builder.recursive(true).mode(0o700);
            builder
        };
        private().create(root.join("state/ai-cli/claude")).unwrap();
        private()
            .create(root.join("state/ai-cli/work/run"))
            .unwrap();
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
        // A program needs its device and inode, as the server passes them: the check is the same here.
        let mut identity = Vec::new();
        if let Some(position) = extra.iter().position(|arg| *arg == "--") {
            let meta = fs::metadata(extra[position + 1]).unwrap();
            identity = vec![
                "--binary".to_string(),
                format!("{}:{}", meta.dev(), meta.ino()),
            ];
        }
        let mut command = Command::new(LAUNCHER);
        command
            .arg("ai-launch")
            .arg("--config-dir")
            .arg(self.config())
            .arg("--work")
            .arg(self.work())
            .args(identity)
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
    // Every check the readiness requires must be present: a missing id is a failure, not a pass.
    let ids: BTreeSet<&str> = checks.iter().map(|(id, _)| id.as_str()).collect();
    for required in [
        "own_proc",
        "own_write",
        "forbidden_read",
        "system_file_read",
        "forbidden_write",
        "outside_exec",
        "udp_socket",
        "raw_socket",
        "netlink_socket",
        "packet_socket",
        "unix_socket",
        "parent_signal",
        "parent_proc",
        "parent_ptrace",
        "other_pid_limit",
        "own_file_mode",
        "sysv_ipc",
        "spare_fds",
        "own_pid_limit",
        "other_port_connect",
        "allowed_port_connect",
        "utimensat_own",
        "fchmodat2_own",
        "xattr_own",
        "setxattrat_refused",
        "file_setattr_refused",
        "ioctl_flags_refused",
        "ioctl_other_passes",
    ] {
        assert!(
            ids.contains(required),
            "the probe did not report {required}"
        );
    }
}

#[test]
fn the_probe_refuses_pathname_sockets_metadata_ipc_and_other_processes() {
    if !boundary_available() {
        return;
    }
    let tree = Tree::new("probe-blockers");
    let output = tree
        .launch(&["--probe", "--forbid-write", tree.home().to_str().unwrap()])
        .output()
        .unwrap();
    let checks = probe_checks(&String::from_utf8_lossy(&output.stdout));
    for id in [
        "unix_socket",
        "own_file_mode",
        "other_pid_limit",
        "sysv_ipc",
        "spare_fds",
        "own_pid_limit",
        "utimensat_own",
        "fchmodat2_own",
        "xattr_own",
        "setxattrat_refused",
        "file_setattr_refused",
        "ioctl_flags_refused",
        "ioctl_other_passes",
    ] {
        // Each check is true when the wall holds: refused, or for `own_pid_limit`, allowed for the run itself.
        let ok = checks
            .iter()
            .find(|(name, _)| name == id)
            .map(|(_, ok)| *ok);
        assert_eq!(ok, Some(true), "{id} reported {ok:?}");
    }
}

#[test]
fn an_inherited_descriptor_does_not_reach_the_program() {
    if !boundary_available() {
        return;
    }
    // A file opened by the server without close-on-exec must be gone once the walls are up.
    let tree = Tree::new("fd");
    let file = fs::File::open(tree.state().join("secret")).unwrap();
    let source = std::os::unix::io::AsRawFd::as_raw_fd(&file);
    let mut command = tree.launch(&["--probe"]);
    unsafe {
        command.pre_exec(move || {
            libc::dup2(source, 9);
            Ok(())
        });
    }
    let output = command.output().unwrap();
    let checks = probe_checks(&String::from_utf8_lossy(&output.stdout));
    assert!(
        checks.contains(&("spare_fds".to_string(), true)),
        "{checks:?}"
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
    assert!(
        !process_alive(pid),
        "a child outlived its group, or was not reaped"
    );
}

/// True while the process has not been reaped: a zombie counts as alive, because it still has to be reaped.
fn process_alive(pid: i32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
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

#[test]
fn the_launcher_refuses_a_symlinked_config_directory() {
    if !boundary_available() {
        return;
    }
    // The kernel refuses any symlink in the path (openat2 RESOLVE_NO_SYMLINKS), before any wall is up.
    let tree = Tree::new("symlink");
    let link = tree.home().join("linked");
    std::os::unix::fs::symlink(tree.config(), &link).unwrap();
    let output = Command::new(LAUNCHER)
        .arg("ai-launch")
        .arg("--config-dir")
        .arg(&link)
        .arg("--work")
        .arg(tree.work())
        .arg("--probe")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(125));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("path_has_symlink"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
