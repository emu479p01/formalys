//! Worker binary used by the tests. The product starts itself and calls
//! `formalys_js::worker_main` behind a hidden argument instead.
//!
//! `probe <action>` enters the sandbox and then tries something forbidden, and
//! `refused` makes the sandbox impossible to install. Both exist for tests only.

use std::process::ExitCode;

use seccompiler::{BpfProgram, SeccompAction, SeccompFilter, apply_filter};

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("probe") => probe(&args.next().unwrap_or_default()),
        Some("refused") => {
            deny_seccomp();
            formalys_js::worker_main()
        }
        _ => formalys_js::worker_main(),
    }
}

fn deny_seccomp() {
    let rules = [(libc::SYS_seccomp, Vec::new())].into_iter().collect();
    let filter: BpfProgram = SeccompFilter::new(
        rules,
        SeccompAction::Allow,
        SeccompAction::Errno(libc::EPERM as u32),
        std::env::consts::ARCH.try_into().expect("architecture"),
    )
    .and_then(TryInto::try_into)
    .expect("filter");
    apply_filter(&filter).expect("outer filter");
}

fn probe(action: &str) -> ExitCode {
    if formalys_js::sandbox::enter(&formalys_js::Limits::default()).is_err() {
        return ExitCode::from(2);
    }
    let path = c"/etc/hostname".as_ptr();
    // SAFETY: each call gets valid arguments; the point is that the kernel
    // refuses it.
    let result: i64 = unsafe {
        match action {
            "nothing" => 0,
            "env" => {
                let names: Vec<String> = std::env::vars().map(|(name, _)| name).collect();
                println!("{}", names.join(","));
                0
            }
            // Descriptor 3 and up must have been closed.
            "inherited" => (3..64)
                .filter(|fd| libc::write(*fd, path.cast(), 1) >= 0)
                .count() as i64,
            "open" => libc::open(path, libc::O_RDONLY).into(),
            "create" => libc::creat(c"/tmp/formalys-js-probe".as_ptr(), 0o600).into(),
            "socket" => libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0).into(),
            "unix-socket" => libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0).into(),
            "exec" => {
                let argv = [c"/bin/true".as_ptr(), std::ptr::null()];
                libc::execve(argv[0], argv.as_ptr(), [std::ptr::null()].as_ptr()).into()
            }
            "fork" => libc::fork().into(),
            "thread" => std::thread::Builder::new().spawn(|| {}).map_or(-1, |_| 0),
            "signal-parent" => libc::kill(libc::getppid(), libc::SIGTERM).into(),
            "signal-thread" => libc::syscall(
                libc::SYS_tgkill,
                libc::getppid(),
                libc::getppid(),
                libc::SIGTERM,
            ),
            "ptrace" => libc::ptrace(libc::PTRACE_ATTACH, libc::getppid(), 0, 0),
            "exec-memory" => libc::mmap(
                std::ptr::null_mut(),
                4096,
                libc::PROT_READ | libc::PROT_WRITE | libc::PROT_EXEC,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
                -1,
                0,
            ) as i64,
            _ => return ExitCode::from(3),
        }
    };
    if result == 0 {
        ExitCode::SUCCESS
    } else {
        // The call returned instead of being stopped.
        ExitCode::from(1)
    }
}
