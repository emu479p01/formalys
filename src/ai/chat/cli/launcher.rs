//! `formalys-web ai-launch`: starts one AI command-line tool, or the boundary probe, inside the walls.
//! It runs as the first thing in the process, before any thread exists, so the walls cover the program.
use super::{
    probe,
    sandbox::{self, Grant, Policy},
};
use std::{
    ffi::OsString,
    fs,
    os::unix::{ffi::OsStrExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, ExitCode},
};

/// The only environment names the launched program receives. The server sets these.
pub(crate) const ENV_NAMES: [&str; 20] = [
    "PATH",
    "LANG",
    "LC_ALL",
    "HOME",
    "TMPDIR",
    "CLAUDE_CODE_TMPDIR",
    "CLAUDE_CONFIG_DIR",
    "CLAUDE_CODE_MAX_OUTPUT_TOKENS",
    "CLAUDE_CODE_CERT_STORE",
    "HTTPS_PROXY",
    "https_proxy",
    "NO_PROXY",
    "no_proxy",
    "DISABLE_AUTOUPDATER",
    "DISABLE_UPDATES",
    "DISABLE_TELEMETRY",
    "DISABLE_ERROR_REPORTING",
    "DISABLE_FEEDBACK_COMMAND",
    "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC",
    "CLAUDE_CODE_DISABLE_FEEDBACK_SURVEY",
];

/// The launcher's arguments. The server builds them with `to_args`; the launcher reads them with `parse`.
#[derive(Default, Debug, PartialEq)]
pub(crate) struct Spec {
    pub config_dir: PathBuf,
    pub work: PathBuf,
    /// The one loopback port the run may connect to.
    pub port: Option<u16>,
    /// Probe only: files that must not be readable.
    pub forbid: Vec<PathBuf>,
    /// Probe only: a directory that must not accept a new file.
    pub forbid_write: Option<PathBuf>,
    /// Probe only: a loopback port that must not accept a connection.
    pub other_port: Option<u16>,
    pub probe: bool,
    /// The program's device and inode, from the check made before the launch. Required with a program.
    pub binary_id: Option<(u64, u64)>,
    /// The program and its arguments, after `--`.
    pub program: Vec<OsString>,
}

impl Spec {
    pub(crate) fn to_args(&self) -> Vec<OsString> {
        let mut args = vec![
            "--config-dir".into(),
            self.config_dir.as_os_str().to_owned(),
            "--work".into(),
            self.work.as_os_str().to_owned(),
        ];
        if let Some(port) = self.port {
            args.extend(["--port".into(), port.to_string().into()]);
        }
        for path in &self.forbid {
            args.extend(["--forbid".into(), path.as_os_str().to_owned()]);
        }
        if let Some(dir) = &self.forbid_write {
            args.extend(["--forbid-write".into(), dir.as_os_str().to_owned()]);
        }
        if let Some(port) = self.other_port {
            args.extend(["--other-port".into(), port.to_string().into()]);
        }
        if self.probe {
            args.push("--probe".into());
        }
        if let Some((device, inode)) = self.binary_id {
            args.extend(["--binary".into(), format!("{device}:{inode}").into()]);
        }
        if !self.program.is_empty() {
            args.push("--".into());
            args.extend(self.program.iter().cloned());
        }
        args
    }

    pub(crate) fn parse(args: &[OsString]) -> Result<Self, String> {
        let mut spec = Self::default();
        let mut iter = args.iter();
        while let Some(flag) = iter.next() {
            match flag.to_str() {
                Some("--probe") => spec.probe = true,
                Some("--") => {
                    spec.program = iter.cloned().collect();
                    break;
                }
                Some("--config-dir") => spec.config_dir = value(&mut iter)?.into(),
                Some("--work") => spec.work = value(&mut iter)?.into(),
                Some("--port") => spec.port = Some(number(&mut iter)?),
                Some("--other-port") => spec.other_port = Some(number(&mut iter)?),
                Some("--forbid") => spec.forbid.push(value(&mut iter)?.into()),
                Some("--forbid-write") => spec.forbid_write = Some(value(&mut iter)?.into()),
                Some("--binary") => spec.binary_id = Some(identity(&mut iter)?),
                _ => return Err("unknown_argument".into()),
            }
        }
        if spec.config_dir.as_os_str().is_empty() || spec.work.as_os_str().is_empty() {
            return Err("missing_directory".into());
        }
        if spec.probe == !spec.program.is_empty() {
            return Err("probe_or_program".into());
        }
        if !spec.program.is_empty() && spec.binary_id.is_none() {
            return Err("missing_binary_id".into());
        }
        Ok(spec)
    }
}

fn value<'a>(iter: &mut impl Iterator<Item = &'a OsString>) -> Result<&'a OsString, String> {
    iter.next().ok_or_else(|| "missing_value".to_string())
}

fn identity<'a>(iter: &mut impl Iterator<Item = &'a OsString>) -> Result<(u64, u64), String> {
    let text = value(iter)?.to_str().ok_or("invalid_binary_id")?;
    let (device, inode) = text.split_once(':').ok_or("invalid_binary_id")?;
    let device = device.parse().map_err(|_| "invalid_binary_id")?;
    let inode = inode.parse().map_err(|_| "invalid_binary_id")?;
    Ok((device, inode))
}

fn number<'a>(iter: &mut impl Iterator<Item = &'a OsString>) -> Result<u16, String> {
    value(iter)?
        .to_str()
        .and_then(|text| text.parse().ok())
        .ok_or_else(|| "invalid_port".to_string())
}

/// Runs in this process. Returns only on failure, unless it is the probe, which reports its checks.
pub fn run(args: &[OsString]) -> ExitCode {
    match launch(args) {
        Ok(code) => code,
        Err(reason) => {
            eprintln!("ai-launch: {reason}");
            ExitCode::from(125)
        }
    }
}

fn launch(args: &[OsString]) -> Result<ExitCode, String> {
    let spec = Spec::parse(args)?;
    // Private directories are opened here, without following symlinks, and the rules bind to them.
    let config = sandbox::open_private(&spec.config_dir)?;
    let work = sandbox::open_private(&spec.work)?;
    let mut rules = vec![(config, Grant::ReadWrite), (work, Grant::ReadWrite)];
    if let Some(name) = spec.program.first() {
        let program = canonical(Path::new(name))?;
        let (fd, identity) = sandbox::open_program(&program)?;
        // The identity the status check saw must be the one that runs. The Exec rule is bound to this
        // inode, so a file swapped in later could not run inside the walls either.
        if spec.binary_id != Some(identity) {
            return Err("binary_changed".into());
        }
        rules.push((fd, Grant::Exec));
    }
    for (path, grant) in sandbox::system_rules() {
        if let Some(fd) = sandbox::open_optional(&path)? {
            rules.push((fd, grant));
        }
    }
    sandbox::apply(Policy {
        rules,
        connect_port: spec.port,
    })?;
    if spec.probe {
        return Ok(report(&probe::run(&spec, &spec.work)));
    }
    let program = spec.program.first().ok_or("no_program")?;
    let kept: Vec<(OsString, OsString)> = std::env::vars_os()
        .filter(|(name, _)| ENV_NAMES.iter().any(|allowed| name == allowed))
        .collect();
    let error = Command::new(canonical(Path::new(program))?)
        .arg0(program)
        .args(&spec.program[1..])
        .env_clear()
        .envs(kept)
        .exec();
    Err(format!("exec_failed: {}", error.kind()))
}

fn report(checks: &[probe::Check]) -> ExitCode {
    let body = serde_json::json!({
        "checks": checks.iter().map(|check| serde_json::json!({"id": check.id, "ok": check.ok})).collect::<Vec<_>>(),
    });
    println!("{body}");
    if checks.iter().all(|check| check.ok) {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn canonical(path: &Path) -> Result<PathBuf, String> {
    let resolved = fs::canonicalize(path).map_err(|_| "path_unavailable".to_string())?;
    if resolved.as_os_str().as_bytes().contains(&0) {
        return Err("path_invalid".into());
    }
    Ok(resolved)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spec_round_trips_through_arguments() {
        let spec = Spec {
            config_dir: "/s/claude".into(),
            work: "/s/work/1".into(),
            port: Some(4000),
            binary_id: Some((7, 9)),
            program: vec!["/usr/bin/claude".into(), "-p".into()],
            ..Spec::default()
        };
        let args = spec.to_args();
        assert_eq!(Spec::parse(&args), Ok(spec));
    }

    #[test]
    fn probe_and_program_are_exclusive() {
        let args: Vec<OsString> = [
            "--config-dir",
            "/a",
            "--work",
            "/b",
            "--probe",
            "--",
            "/bin/true",
        ]
        .into_iter()
        .map(Into::into)
        .collect();
        assert_eq!(Spec::parse(&args), Err("probe_or_program".into()));
    }
}
