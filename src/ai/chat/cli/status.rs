//! What the server reports about the CLI, and the self-test that decides whether a run may start.
//! Not ready when any check fails. A check runs at most once at a time, never under the database
//! writer and never while the cache lock is held; its result is kept for 60 seconds.
use super::{
    agent::private_dir,
    launcher::Spec,
    listener::{finish_group, leader_exited},
    probe::FIXED_CHECKS,
    sandbox::{self, LANDLOCK_ABI},
};
use serde_json::{Value, json};
use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    net::{Ipv4Addr, TcpListener},
    os::unix::{
        fs::{MetadataExt, OpenOptionsExt},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Mutex, MutexGuard},
    thread,
    time::{Duration, Instant},
};

/// The first version with `onFailure: "block"` for hooks: without it a failed hook would let a call through.
pub(crate) const MIN_VERSION: [u32; 3] = [2, 1, 295];
const CACHE_TTL: Duration = Duration::from_secs(60);
const PROBE_TIMEOUT: Duration = Duration::from_secs(30);
const VERSION_TIMEOUT: Duration = Duration::from_secs(10);
const AUTH_TIMEOUT: Duration = Duration::from_secs(10);
const OUTPUT_CAP: usize = 16 * 1024;
const PATH: &str = "/usr/local/bin:/usr/bin:/bin";
/// Managed policy the run cannot override with its own settings. Its presence means not ready.
const MANAGED_SETTINGS: [&str; 2] = [
    "/etc/claude-code/managed-settings.json",
    "/etc/claude-code/managed-settings.d",
];
/// Memory of one run, summed over its process group every 2 seconds. Above it the run ends.
pub(crate) const MEMORY_LIMIT_BYTES: u64 = 2 << 30;
/// Checks that exist only for a run with its own server and proxy listeners.
const PORT_CHECKS: [&str; 2] = ["other_port_connect", "allowed_port_connect"];

/// The CLI executable as checked: its resolved path and the device and inode that were checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Binary {
    pub path: PathBuf,
    pub id: (u64, u64),
}

#[derive(Clone)]
pub(crate) struct Readiness {
    pub ready: bool,
    pub binary: Option<Binary>,
    pub report: Value,
}

struct Check {
    id: &'static str,
    ok: bool,
    detail: String,
}

impl Check {
    fn new(id: &'static str, ok: bool, detail: impl Into<String>) -> Self {
        Self {
            id,
            ok,
            detail: detail.into(),
        }
    }
}

#[derive(Default)]
struct Cache {
    slot: Option<(PathBuf, Instant, Readiness)>,
    checking: bool,
}

static CACHE: Mutex<Cache> = Mutex::new(Cache {
    slot: None,
    checking: false,
});

fn cache() -> MutexGuard<'static, Cache> {
    CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The readiness for this home. A fresh value is returned as it is. Otherwise one check runs, outside
/// every lock; a caller that finds a check running gets the last value for this home, or "checking".
pub(crate) fn check(home: &Path, launcher: &Path) -> Readiness {
    {
        let mut cache = cache();
        if let Some((key, at, readiness)) = &cache.slot
            && key == home
            && at.elapsed() < CACHE_TTL
        {
            return readiness.clone();
        }
        if cache.checking {
            return cache
                .slot
                .as_ref()
                .filter(|(key, _, _)| key == home)
                .map_or_else(checking, |(_, _, readiness)| readiness.clone());
        }
        cache.checking = true;
    }
    let fresh = evaluate(home, launcher);
    let mut cache = cache();
    cache.checking = false;
    cache.slot = Some((home.to_path_buf(), Instant::now(), fresh.clone()));
    fresh
}

/// The last readiness for this home, whatever its age. Never runs a check, so it is safe under locks.
pub(crate) fn last(home: &Path) -> Option<Readiness> {
    cache()
        .slot
        .as_ref()
        .filter(|(key, _, _)| key == home)
        .map(|(_, _, readiness)| readiness.clone())
}

fn checking() -> Readiness {
    Readiness {
        ready: false,
        binary: None,
        report: json!({
            "claude": {"installed": null, "version": null, "supported": null, "signedIn": null,
                "state": "checking", "checks": [], "ready": false, "signInCommand": ""},
            "codex": {"installed": false, "supported": false, "reason": "not_supported"},
        }),
    }
}

fn evaluate(home: &Path, launcher: &Path) -> Readiness {
    let _ = private_dir(home);
    let config = home.join("claude");
    // The launcher opens the config directory for every run, the version run included.
    let _ = private_dir(&config);
    let binary = find_binary();
    let mut checks = vec![Check::new(
        "binary",
        binary.is_ok(),
        binary.as_ref().err().copied().unwrap_or("ok"),
    )];
    let version = binary
        .as_ref()
        .ok()
        .and_then(|found| version_of(found, home, launcher));
    let parsed = version.as_deref().and_then(parse_version);
    checks.push(match parsed {
        None => Check::new("version", false, "unknown"),
        Some(found) => Check::new(
            "version",
            found >= MIN_VERSION,
            if found >= MIN_VERSION {
                "ok"
            } else {
                "too_old"
            },
        ),
    });
    let abi = sandbox::landlock_abi();
    checks.push(Check::new(
        "landlock",
        abi.is_some_and(|abi| abi >= LANDLOCK_ABI),
        match abi {
            Some(abi) if abi >= LANDLOCK_ABI => "ok".to_string(),
            Some(abi) => format!("abi_{abi}"),
            None => "missing".to_string(),
        },
    ));
    let seccomp = sandbox::seccomp_supported();
    checks.push(Check::new(
        "seccomp",
        seccomp,
        if seccomp { "ok" } else { "missing" },
    ));
    checks.push(config_dir_check(&config));
    checks.push(openat2_check(home));
    checks.push(managed_check());
    checks.push(match binary.as_ref() {
        Ok(_) => self_test(home, launcher),
        Err(_) => Check::new("self_test", false, "skipped"),
    });
    let ready = checks.iter().all(|check| check.ok);
    let installed = binary.is_ok();
    let supported = parsed.is_some_and(|found| found >= MIN_VERSION);
    let sign_in = sign_in_command(&config, binary.as_ref().ok());
    let report = json!({
        "claude": {
            "installed": installed,
            "version": version,
            "supported": supported,
            "landlockAbi": abi.unwrap_or(0),
            "signedIn": null,
            "limits": {
                "processLimits": ["core", "nofile", "fsize", "cpu"],
                "memoryPerRunBytes": MEMORY_LIMIT_BYTES,
                "cgroup": false,
            },
            "toolApproval": "one-time ticket per call",
            "checks": checks.iter().map(|check| json!({"id": check.id, "ok": check.ok, "detailCode": check.detail})).collect::<Vec<_>>(),
            "ready": ready,
            "signInCommand": sign_in,
        },
        "codex": {"installed": false, "supported": false, "reason": "not_supported"},
    });
    Readiness {
        ready,
        binary: binary.ok(),
        report,
    }
}

/// The report when the server cannot even find its own program. Always not ready.
pub(crate) fn unavailable() -> Value {
    json!({
        "claude": {"installed": false, "version": null, "supported": false, "signedIn": null, "checks": [], "ready": false, "signInCommand": ""},
        "codex": {"installed": false, "supported": false, "reason": "not_supported"},
    })
}

static SIGN_IN: Mutex<Option<(PathBuf, Instant, Option<bool>)>> = Mutex::new(None);

/// Whether the tool says this instance is signed in, or `None` when it cannot be told. Asked
/// again after `CACHE_TTL`, or at once with `again`. Only the boolean leaves this function: the
/// account the tool also reports is dropped, and the credential files are never opened here.
pub(crate) fn signed_in(
    home: &Path,
    launcher: &Path,
    binary: &Binary,
    again: bool,
) -> Option<bool> {
    let cached = SIGN_IN
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    if !again
        && let Some((key, at, answer)) = cached
        && key == home
        && at.elapsed() < CACHE_TTL
    {
        return answer;
    }
    let answer = ask_sign_in(home, launcher, binary);
    *SIGN_IN
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) =
        Some((home.to_path_buf(), Instant::now(), answer));
    answer
}

/// `auth status --json` through the launcher: the run's walls, environment and config directory.
fn ask_sign_in(home: &Path, launcher: &Path, binary: &Binary) -> Option<bool> {
    let config = home.join("claude");
    private_dir(&config).ok()?;
    let work = scratch(home, "auth").ok()?;
    let spec = Spec {
        config_dir: config,
        work: work.clone(),
        binary_id: Some(binary.id),
        program: vec![
            binary.path.as_os_str().to_owned(),
            "auth".into(),
            "status".into(),
            "--json".into(),
        ],
        ..Spec::default()
    };
    let outcome = run_launcher(launcher, &spec, AUTH_TIMEOUT);
    let _ = fs::remove_dir_all(&work);
    // Signed out may end with a failing status, so the answer is read either way.
    let (_, text) = outcome?;
    serde_json::from_str::<Value>(text.trim())
        .ok()?
        .get("loggedIn")?
        .as_bool()
}

/// The first existing `claude`, or `FORMALYS_CLAUDE_BIN`. The file and every directory above it must be
/// owned by root or by this user and not writable by group or others.
fn find_binary() -> Result<Binary, &'static str> {
    let candidate = match std::env::var_os("FORMALYS_CLAUDE_BIN") {
        Some(path) => PathBuf::from(path),
        None => std::env::var_os("PATH")
            .and_then(|paths| {
                std::env::split_paths(&paths)
                    .map(|dir| dir.join("claude"))
                    .find(|path| path.is_file())
            })
            .ok_or("missing")?,
    };
    let resolved = fs::canonicalize(&candidate).map_err(|_| "missing")?;
    let owner = unsafe { libc::geteuid() };
    let meta = fs::metadata(&resolved).map_err(|_| "missing")?;
    if !meta.is_file() {
        return Err("not_a_file");
    }
    if !trusted(&meta, owner) {
        return Err("untrusted_file");
    }
    for dir in resolved.ancestors().skip(1) {
        let meta = fs::metadata(dir).map_err(|_| "missing")?;
        if !meta.is_dir() || !trusted(&meta, owner) {
            return Err("untrusted_directory");
        }
    }
    Ok(Binary {
        path: resolved,
        id: (meta.dev(), meta.ino()),
    })
}

fn trusted(meta: &fs::Metadata, owner: u32) -> bool {
    (meta.uid() == 0 || meta.uid() == owner) && meta.mode() & 0o022 == 0
}

/// The version, from `--version` run through the launcher: the walls and no network apply to it too.
fn version_of(binary: &Binary, home: &Path, launcher: &Path) -> Option<String> {
    let work = scratch(home, "version").ok()?;
    let spec = Spec {
        config_dir: home.join("claude"),
        work: work.clone(),
        binary_id: Some(binary.id),
        program: vec![binary.path.as_os_str().to_owned(), "--version".into()],
        ..Spec::default()
    };
    let outcome = run_launcher(launcher, &spec, VERSION_TIMEOUT);
    let _ = fs::remove_dir_all(&work);
    let (ok, text) = outcome?;
    if !ok {
        return None;
    }
    text.split_whitespace().next().map(str::to_string)
}

fn parse_version(text: &str) -> Option<[u32; 3]> {
    let mut parts = text.trim().split('.').map(|part| part.parse::<u32>().ok());
    Some([parts.next()??, parts.next()??, parts.next()??])
}

fn config_dir_check(config: &Path) -> Check {
    let usable = private_dir(config).is_ok() && sandbox::open_private(config).is_ok();
    Check::new(
        "config_dir",
        usable,
        if usable { "ok" } else { "not_private" },
    )
}

/// The per-directory symlink check is `openat2` with `RESOLVE_NO_SYMLINKS`. A kernel without it is not ready:
/// there is no fallback that could prove a path is symlink-free.
fn openat2_check(home: &Path) -> Check {
    let usable = sandbox::open_no_symlinks(home, libc::O_PATH | libc::O_DIRECTORY).is_ok();
    Check::new(
        "openat2",
        usable,
        if usable {
            "ok"
        } else {
            "unavailable_or_symlink"
        },
    )
}

fn managed_check() -> Check {
    let present = MANAGED_SETTINGS.iter().any(|path| Path::new(path).exists());
    Check::new(
        "managed_settings",
        !present,
        if present { "present" } else { "ok" },
    )
}

/// Runs the probe through the launcher, with the walls on. Every required check must pass.
fn self_test(home: &Path, launcher: &Path) -> Check {
    match run_probe(home, launcher) {
        Ok(failed) if failed.is_empty() => Check::new("self_test", true, "ok"),
        Ok(failed) => Check::new("self_test", false, format!("failed:{}", failed.join(","))),
        Err(reason) => Check::new("self_test", false, reason),
    }
}

fn run_probe(home: &Path, launcher: &Path) -> Result<Vec<String>, &'static str> {
    let work = scratch(home, "probe")?;
    let secret = home.join(format!("probe-secret-{}", random_name()?));
    let outcome = (|| {
        write_secret(&secret)?;
        let other = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|_| "listener")?;
        let proxy = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|_| "listener")?;
        let spec = Spec {
            config_dir: home.join("claude"),
            work: work.clone(),
            port: proxy.local_addr().ok().map(|address| address.port()),
            other_port: other.local_addr().ok().map(|address| address.port()),
            forbid: vec![secret.clone()],
            forbid_write: Some(home.to_path_buf()),
            probe: true,
            ..Spec::default()
        };
        let (ok, text) = run_launcher(launcher, &spec, PROBE_TIMEOUT).ok_or("timeout")?;
        drop((other, proxy));
        let mut failed = probe_failures(&text);
        if !ok {
            failed.push("exit_status".into());
        }
        Ok(failed)
    })();
    let _ = fs::remove_file(&secret);
    let _ = fs::remove_dir_all(&work);
    outcome
}

/// Runs the launcher with the run's environment and returns (succeeded, stdout). The launcher leads
/// its own process group; the group is killed before the leader is reaped, and after that nothing is
/// signalled. Output is read in full but only the first `OUTPUT_CAP` bytes are kept.
fn run_launcher(launcher: &Path, spec: &Spec, limit: Duration) -> Option<(bool, String)> {
    let config = spec.config_dir.to_string_lossy().into_owned();
    let mut command = Command::new(launcher);
    command
        .arg("ai-launch")
        .args(spec.to_args())
        .current_dir(&spec.work)
        .env_clear()
        .env("PATH", PATH)
        .env("HOME", &config)
        .env("CLAUDE_CONFIG_DIR", &config)
        .env("DISABLE_AUTOUPDATER", "1")
        .env("DISABLE_TELEMETRY", "1")
        .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0);
    let mut child = command.spawn().ok()?;
    let pid = i32::try_from(child.id()).ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = thread::spawn(move || {
        let mut kept = Vec::new();
        let mut chunk = [0u8; 4096];
        while let Ok(read) = stdout.read(&mut chunk) {
            if read == 0 {
                break;
            }
            let room = OUTPUT_CAP.saturating_sub(kept.len());
            kept.extend_from_slice(&chunk[..read.min(room)]);
        }
        kept
    });
    let exited = leader_exited(pid, Instant::now() + limit);
    let status = finish_group(&mut child);
    let text = reader.join().unwrap_or_default();
    Some((
        exited && status.is_some_and(|status| status.success()),
        String::from_utf8_lossy(&text).into_owned(),
    ))
}

/// A new directory of this instance's work root with a random name, private to this user.
fn scratch(home: &Path, prefix: &str) -> Result<PathBuf, &'static str> {
    let root = home.join("work");
    private_dir(&root).map_err(|_| "work_dir")?;
    let dir = root.join(format!("{prefix}-{}", random_name()?));
    private_dir(&dir).map_err(|_| "work_dir")?;
    Ok(dir)
}

fn random_name() -> Result<String, &'static str> {
    let mut bytes = [0u8; 8];
    getrandom::fill(&mut bytes).map_err(|_| "random")?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn write_secret(path: &Path) -> Result<(), &'static str> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| "random")?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|_| "secret_file")?;
    file.write_all(&bytes).map_err(|_| "secret_file")
}

/// The probe prints `{"checks":[{"id","ok"}]}`. Returns the failed ids. Every required id must be
/// present and passing: a missing id is a failure too.
fn probe_failures(text: &str) -> Vec<String> {
    let Ok(value) = serde_json::from_str::<Value>(text.trim()) else {
        return vec!["unreadable".into()];
    };
    let checks = value["checks"].as_array().cloned().unwrap_or_default();
    let mut failed = Vec::new();
    for id in FIXED_CHECKS.iter().chain(PORT_CHECKS.iter()) {
        match checks.iter().find(|check| check["id"] == *id) {
            None => failed.push(format!("missing:{id}")),
            Some(check) if check["ok"] != true => failed.push((*id).to_string()),
            Some(_) => {}
        }
    }
    failed
}

fn sign_in_command(config: &Path, binary: Option<&Binary>) -> String {
    let program = binary.map_or_else(
        || "claude".to_string(),
        |found| quote(&found.path.to_string_lossy()),
    );
    format!(
        "CLAUDE_CONFIG_DIR={} {program} auth login",
        quote(&config.to_string_lossy())
    )
}

fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn parses_the_version_line() {
        assert_eq!(
            parse_version("2.1.357 (Claude Code)".split_whitespace().next().unwrap()),
            Some([2, 1, 357])
        );
        assert_eq!(parse_version("2.1"), None);
        assert!([2, 1, 357] >= MIN_VERSION);
        assert!([2, 1, 294] < MIN_VERSION);
    }

    fn passing_report(omit: Option<&str>, fail: Option<&str>) -> String {
        let checks: Vec<Value> = FIXED_CHECKS
            .iter()
            .chain(PORT_CHECKS.iter())
            .filter(|id| Some(**id) != omit)
            .map(|id| json!({"id": id, "ok": Some(*id) != fail}))
            .collect();
        json!({"checks": checks}).to_string()
    }

    #[test]
    fn probe_output_must_name_every_required_check() {
        assert!(probe_failures(&passing_report(None, None)).is_empty());
        assert_eq!(
            probe_failures(&passing_report(None, Some("unix_socket"))),
            vec!["unix_socket".to_string()]
        );
        assert_eq!(
            probe_failures(&passing_report(Some("sysv_ipc"), None)),
            vec!["missing:sysv_ipc".to_string()]
        );
        assert_eq!(probe_failures("garbage"), vec!["unreadable".to_string()]);
        assert!(probe_failures(r#"{"checks":[]}"#).len() > 1);
    }

    #[test]
    fn a_binary_writable_by_others_is_not_trusted() {
        let dir = std::env::temp_dir().join(format!("formalys-trust-{}", random_name().unwrap()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("claude");
        fs::write(&file, b"x").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
        let owner = unsafe { libc::geteuid() };
        assert!(trusted(&fs::metadata(&file).unwrap(), owner));
        fs::set_permissions(&file, fs::Permissions::from_mode(0o775)).unwrap();
        assert!(!trusted(&fs::metadata(&file).unwrap(), owner));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn status_passes_the_self_test_when_claude_is_installed() {
        if find_binary().is_err() {
            eprintln!("skipped: no trusted claude on PATH");
            return;
        }
        let launcher = std::env::current_exe().ok().and_then(|exe| {
            exe.ancestors()
                .take(6)
                .map(|dir| dir.join("formalys-web"))
                .find(|path| path.is_file())
        });
        let Some(launcher) = launcher else {
            eprintln!("skipped: formalys-web is not built next to the test binary");
            return;
        };
        let home = std::env::temp_dir().join(format!("formalys-status-{}", random_name().unwrap()));
        let _ = fs::remove_dir_all(&home);
        let readiness = evaluate(&home, &launcher);
        let _ = fs::remove_dir_all(&home);
        assert!(readiness.ready, "{}", readiness.report);
    }

    #[test]
    fn sign_in_is_only_the_boolean_the_tool_reports_and_is_cached() {
        let root = std::env::temp_dir().join(format!("formalys-auth-{}", random_name().unwrap()));
        let home = root.join("home");
        fs::create_dir_all(&home).unwrap();
        let write = |name: &str, body: &str| {
            let path = root.join(name);
            fs::write(&path, body).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
            path
        };
        // A launcher without walls that only starts the program, and a tool that answers from a file.
        let launcher = write(
            "launcher",
            "#!/bin/bash\nwhile [ \"$#\" -gt 0 ] && [ \"$1\" != \"--\" ]; do shift; done\nshift\nexec \"$@\"\n",
        );
        let claude = write(
            "claude",
            "#!/bin/bash\n[ \"$1 $2 $3\" = \"auth status --json\" ] && [ -z \"$CARGO_PKG_NAME\" ] || exit 9\ncat \"$CLAUDE_CONFIG_DIR/answer\"\n",
        );
        let meta = fs::metadata(&claude).unwrap();
        let binary = Binary {
            path: claude,
            id: (meta.dev(), meta.ino()),
        };
        let answer = |text: &str| {
            private_dir(&home.join("claude")).unwrap();
            fs::write(home.join("claude/answer"), text).unwrap();
        };
        let ask = |again| signed_in(&home, &launcher, &binary, again);

        answer(r#"{"loggedIn":true,"email":"person@example.test","orgName":"x"}"#);
        assert_eq!(ask(true), Some(true));
        answer(r#"{"loggedIn":false}"#);
        assert_eq!(ask(false), Some(true), "not run on every request");
        assert_eq!(ask(true), Some(false));
        for unknown in ["not json", r#"{"loggedIn":"yes"}"#, ""] {
            answer(unknown);
            assert_eq!(ask(true), None, "{unknown}");
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn sign_in_command_quotes_paths() {
        let binary = Binary {
            path: PathBuf::from("/bin/it's"),
            id: (1, 2),
        };
        let command = sign_in_command(Path::new("/a b/claude"), Some(&binary));
        assert_eq!(
            command,
            "CLAUDE_CONFIG_DIR='/a b/claude' '/bin/it'\\''s' auth login"
        );
    }
}
