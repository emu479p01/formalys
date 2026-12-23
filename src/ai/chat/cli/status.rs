//! What the server reports about the CLI, and the self-test that decides whether a run may start.
//! Not ready when any check fails. The result is cached for 60 seconds.
use super::{
    agent::private_dir,
    launcher::Spec,
    sandbox::{self, LANDLOCK_ABI},
};
use serde_json::{Value, json};
use std::{
    fs::{self, DirBuilder, OpenOptions},
    io::{Read, Write},
    net::{Ipv4Addr, TcpListener},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};

/// The first version with `onFailure: "block"` for hooks: without it a failed hook would let a call through.
pub(crate) const MIN_VERSION: [u32; 3] = [2, 1, 295];
const CACHE_TTL: Duration = Duration::from_secs(60);
const PROBE_TIMEOUT: Duration = Duration::from_secs(30);
const VERSION_TIMEOUT: Duration = Duration::from_secs(10);
const PATH: &str = "/usr/local/bin:/usr/bin:/bin";

#[derive(Clone)]
pub(crate) struct Readiness {
    pub ready: bool,
    pub binary: Option<PathBuf>,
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

static CACHE: Mutex<Option<(PathBuf, Instant, Readiness)>> = Mutex::new(None);

/// The readiness of the CLI for this instance, from the cache when it is fresh.
pub(crate) fn check(home: &Path, launcher: &Path) -> Readiness {
    let mut cache = CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((key, at, readiness)) = cache.as_ref()
        && key == home
        && at.elapsed() < CACHE_TTL
    {
        return readiness.clone();
    }
    let fresh = evaluate(home, launcher);
    *cache = Some((home.to_path_buf(), Instant::now(), fresh.clone()));
    fresh
}

fn evaluate(home: &Path, launcher: &Path) -> Readiness {
    let _ = DirBuilder::new().recursive(true).mode(0o700).create(home);
    let config = home.join("claude");
    let binary = find_binary();
    let mut checks = vec![Check::new(
        "binary",
        binary.is_ok(),
        binary.as_ref().err().copied().unwrap_or("ok"),
    )];
    let version = binary.as_ref().ok().and_then(|path| version_of(path, home));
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
    checks.push(Check::new(
        "seccomp",
        sandbox::seccomp_supported(),
        if sandbox::seccomp_supported() {
            "ok"
        } else {
            "missing"
        },
    ));
    checks.push(config_dir_check(&config));
    checks.push(match binary.as_ref() {
        Ok(_) => self_test(home, launcher),
        Err(_) => Check::new("self_test", false, "skipped"),
    });
    let ready = checks.iter().all(|check| check.ok);
    let installed = binary.is_ok();
    let supported = parsed.is_some_and(|found| found >= MIN_VERSION);
    let sign_in = sign_in_command(&config, binary.as_deref().ok());
    let report = json!({
        "claude": {
            "installed": installed,
            "version": version,
            "supported": supported,
            "landlockAbi": abi.unwrap_or(0),
            "signedIn": null,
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

/// The first existing `claude`, or `FORMALYS_CLAUDE_BIN`. Symlinks are resolved; a file that group or others can write is refused.
fn find_binary() -> Result<PathBuf, &'static str> {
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
    let meta = fs::metadata(&resolved).map_err(|_| "missing")?;
    if !meta.is_file() {
        return Err("not_a_file");
    }
    if meta.permissions().mode() & 0o022 != 0 {
        return Err("writable_by_others");
    }
    Ok(resolved)
}

fn version_of(binary: &Path, home: &Path) -> Option<String> {
    let config = home.join("claude");
    let mut child = Command::new(binary)
        .arg("--version")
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
        .spawn()
        .ok()?;
    let status = wait_for(&mut child, VERSION_TIMEOUT)?;
    if !status.success() {
        return None;
    }
    let mut text = String::new();
    child.stdout.take()?.read_to_string(&mut text).ok()?;
    text.split_whitespace().next().map(str::to_string)
}

fn parse_version(text: &str) -> Option<[u32; 3]> {
    let mut parts = text.trim().split('.').map(|part| part.parse::<u32>().ok());
    Some([parts.next()??, parts.next()??, parts.next()??])
}

fn config_dir_check(config: &Path) -> Check {
    let usable = private_dir(config).is_ok()
        && fs::metadata(config).is_ok_and(|meta| {
            meta.is_dir() && meta.mode() & 0o077 == 0 && meta.uid() == unsafe { libc::geteuid() }
        });
    Check::new(
        "config_dir",
        usable,
        if usable { "ok" } else { "not_private" },
    )
}

/// Runs the probe through the launcher, with the walls on. Every probe check must pass.
fn self_test(home: &Path, launcher: &Path) -> Check {
    let result = run_probe(home, launcher);
    match result {
        Ok(failed) if failed.is_empty() => Check::new("self_test", true, "ok"),
        Ok(failed) => Check::new("self_test", false, format!("failed:{}", failed.join(","))),
        Err(reason) => Check::new("self_test", false, reason),
    }
}

fn run_probe(home: &Path, launcher: &Path) -> Result<Vec<String>, &'static str> {
    let work_root = home.join("work");
    private_dir(&work_root).map_err(|_| "work_dir")?;
    let work = work_root.join(format!("probe-{}", std::process::id()));
    private_dir(&work).map_err(|_| "work_dir")?;
    let secret = home.join("probe-secret");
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
        let mut child = Command::new(launcher)
            .arg("ai-launch")
            .args(spec.to_args())
            .current_dir(&work)
            .env_clear()
            .env("PATH", PATH)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "launch_failed")?;
        let status = wait_for(&mut child, PROBE_TIMEOUT).ok_or("timeout")?;
        let mut text = String::new();
        child
            .stdout
            .take()
            .ok_or("no_output")?
            .read_to_string(&mut text)
            .map_err(|_| "no_output")?;
        drop((other, proxy));
        let mut failed = probe_failures(&text);
        if !status.success() {
            failed.push("exit_status".into());
        }
        Ok(failed)
    })();
    let _ = fs::remove_file(&secret);
    let _ = fs::remove_dir_all(&work);
    outcome
}

fn write_secret(path: &Path) -> Result<(), &'static str> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| "random")?;
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .map_err(|_| "secret_file")?;
    file.write_all(&bytes).map_err(|_| "secret_file")
}

/// The probe prints `{"checks":[{"id","ok"}]}`. Returns the ids that failed; empty means every check passed.
fn probe_failures(text: &str) -> Vec<String> {
    let Ok(value) = serde_json::from_str::<Value>(text.trim()) else {
        return vec!["unreadable".into()];
    };
    let checks = value["checks"].as_array().cloned().unwrap_or_default();
    let mut failed: Vec<String> = checks
        .iter()
        .filter(|check| check["ok"] != true)
        .filter_map(|check| check["id"].as_str().map(str::to_string))
        .collect();
    if checks.len() < 10 {
        failed.push("too_few_checks".into());
    }
    failed
}

fn wait_for(child: &mut std::process::Child, limit: Duration) -> Option<std::process::ExitStatus> {
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if started.elapsed() < limit => thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

fn sign_in_command(config: &Path, binary: Option<&Path>) -> String {
    let program = binary.map_or_else(
        || "claude".to_string(),
        |path| quote(&path.to_string_lossy()),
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

    #[test]
    fn probe_output_names_every_failed_check() {
        let all = r#"{"checks":[{"id":"a","ok":true},{"id":"b","ok":true},{"id":"c","ok":true},{"id":"d","ok":true},{"id":"e","ok":true},{"id":"f","ok":true},{"id":"g","ok":true},{"id":"h","ok":true},{"id":"i","ok":true},{"id":"j","ok":true}]}"#;
        assert!(probe_failures(all).is_empty());
        let one_failed = all.replace(r#""id":"j","ok":true"#, r#""id":"j","ok":false"#);
        assert_eq!(probe_failures(&one_failed), vec!["j".to_string()]);
        assert!(probe_failures(r#"{"checks":[]}"#).contains(&"too_few_checks".to_string()));
        assert_eq!(probe_failures("garbage"), vec!["unreadable".to_string()]);
    }

    #[test]
    fn status_passes_the_self_test_when_claude_is_installed() {
        if find_binary().is_err() {
            eprintln!("skipped: no claude on PATH");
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
        let home = std::env::temp_dir().join(format!("formalys-status-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        let readiness = evaluate(&home, &launcher);
        let _ = fs::remove_dir_all(&home);
        assert!(readiness.ready, "{}", readiness.report);
    }

    #[test]
    fn sign_in_command_quotes_paths() {
        let command = sign_in_command(Path::new("/a b/claude"), Some(Path::new("/bin/it's")));
        assert_eq!(
            command,
            "CLAUDE_CONFIG_DIR='/a b/claude' '/bin/it'\\''s' auth login"
        );
    }
}
