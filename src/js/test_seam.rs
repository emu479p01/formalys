//! Test-only seam for script HTTP. A test maps a fake host name to a local
//! server and allows that exact address; nothing else is relaxed. Only builds
//! with the `js-test-seam` feature contain this module.
use std::{
    net::SocketAddr,
    sync::{Mutex, MutexGuard},
};

#[derive(Default)]
struct Seam {
    hosts: Vec<(String, Vec<SocketAddr>)>,
    allowed: Vec<SocketAddr>,
}

static SEAM: Mutex<Seam> = Mutex::new(Seam {
    hosts: Vec::new(),
    allowed: Vec::new(),
});

fn seam() -> MutexGuard<'static, Seam> {
    SEAM.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Answers DNS for `name` with `answers`, one per lookup; the last answer repeats.
pub fn map_host(name: &str, answers: &[SocketAddr]) {
    seam().hosts.push((name.to_owned(), answers.to_vec()));
}

/// Lets the request reach this exact address, as a validated public address would.
pub fn allow(address: SocketAddr) {
    seam().allowed.push(address);
}

type Hook = std::sync::Arc<dyn Fn() + Send + Sync>;

static CHECKS: Mutex<Vec<(std::path::PathBuf, Hook)>> = Mutex::new(Vec::new());

/// Runs `hook` each time a script check of this instance is about to run, while
/// the database lock is free.
pub fn on_check(state_dir: &std::path::Path, hook: impl Fn() + Send + Sync + 'static) {
    let mut hooks = CHECKS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    hooks.push((state_dir.to_path_buf(), std::sync::Arc::new(hook)));
}

static READY: Mutex<Vec<(std::path::PathBuf, Hook)>> = Mutex::new(Vec::new());

/// Runs `hook` each time a worker of this instance was loaded ahead of a write,
/// before that write takes the database lock.
pub fn on_ready(state_dir: &std::path::Path, hook: impl Fn() + Send + Sync + 'static) {
    let mut hooks = READY
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    hooks.push((state_dir.to_path_buf(), std::sync::Arc::new(hook)));
}

pub(crate) fn when_ready(state_dir: &std::path::Path) {
    run(&READY, state_dir);
}

static NO_WORKER: Mutex<Vec<std::path::PathBuf>> = Mutex::new(Vec::new());

/// From now on no worker is there for a check that this instance makes off the
/// database lock.
pub fn no_worker(state_dir: &std::path::Path) {
    let mut dirs = NO_WORKER
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    dirs.push(state_dir.to_path_buf());
}

pub(crate) fn has_no_worker(state_dir: &std::path::Path) -> bool {
    let dirs = NO_WORKER
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    dirs.iter().any(|dir| dir == state_dir)
}

pub(crate) fn during_check(state_dir: &std::path::Path) {
    run(&CHECKS, state_dir);
}

fn run(hooks: &Mutex<Vec<(std::path::PathBuf, Hook)>>, state_dir: &std::path::Path) {
    let hook = hooks
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .iter()
        .rfind(|(dir, _)| dir == state_dir)
        .map(|(_, hook)| hook.clone());
    if let Some(hook) = hook {
        hook();
    }
}

pub(crate) fn lookup(name: &str) -> Option<Vec<SocketAddr>> {
    let mut seam = seam();
    let entry = seam.hosts.iter_mut().find(|(host, _)| host == name)?;
    let answer = if entry.1.len() > 1 {
        entry.1.remove(0)
    } else {
        entry.1[0]
    };
    Some(vec![answer])
}

pub(crate) fn allows(address: &SocketAddr) -> bool {
    seam().allowed.contains(address)
}
