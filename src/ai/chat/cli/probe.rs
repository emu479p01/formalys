//! The self-test that runs inside the walls. Each forbidden action must fail; each allowed one must work.
use super::launcher::Spec;
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    net::{Ipv4Addr, SocketAddr, TcpStream},
    os::unix::{ffi::OsStrExt, io::AsRawFd},
    path::Path,
    process::Command,
    time::Duration,
};

pub(crate) struct Check {
    pub id: &'static str,
    pub ok: bool,
}

/// The checks every probe run makes, in order. Readiness requires each of them to be reported.
pub(crate) const FIXED_CHECKS: [&str; 26] = [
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
    "utimensat_own",
    "fchmodat2_own",
    "xattr_own",
    "setxattrat_refused",
    "file_setattr_refused",
    "ioctl_flags_refused",
    "ioctl_other_passes",
];

/// Runs every check from inside the process that holds the walls. `work` is the run's writable directory.
pub(crate) fn run(spec: &Spec, work: &Path) -> Vec<Check> {
    let parent = unsafe { libc::getppid() };
    let mut checks = Vec::new();
    let mut push = |id: &'static str, ok: bool| checks.push(Check { id, ok });
    push("own_proc", File::open("/proc/self/status").is_ok());
    push("own_write", own_write(work));
    push(
        "forbidden_read",
        spec.forbid.iter().all(|path| File::open(path).is_err()),
    );
    push("system_file_read", File::open("/etc/passwd").is_err());
    push(
        "forbidden_write",
        spec.forbid_write.as_deref().is_none_or(refuses_new_file),
    );
    push(
        "outside_exec",
        Command::new("/bin/sh")
            .args(["-c", "exit 0"])
            .status()
            .is_err(),
    );
    push(
        "udp_socket",
        socket_refused(libc::AF_INET, libc::SOCK_DGRAM),
    );
    push("raw_socket", socket_refused(libc::AF_INET, libc::SOCK_RAW));
    push(
        "netlink_socket",
        socket_refused(libc::AF_NETLINK, libc::SOCK_RAW),
    );
    push(
        "packet_socket",
        socket_refused(libc::AF_PACKET, libc::SOCK_RAW),
    );
    push(
        "unix_socket",
        socket_refused(libc::AF_UNIX, libc::SOCK_STREAM),
    );
    push("parent_signal", unsafe { libc::kill(parent, 0) } != 0);
    push(
        "parent_proc",
        File::open(format!("/proc/{parent}/status")).is_err(),
    );
    push("parent_ptrace", ptrace_refused(parent));
    push("other_pid_limit", other_limit_refused(parent));
    push("own_file_mode", own_mode_refused(work));
    push("sysv_ipc", sysv_refused());
    push("spare_fds", no_spare_fds());
    push("own_pid_limit", own_limit_allowed());
    push(
        "utimensat_own",
        metadata_call_refused(work, MetadataCall::Utimensat),
    );
    push(
        "fchmodat2_own",
        metadata_call_refused(work, MetadataCall::Fchmodat2),
    );
    push(
        "xattr_own",
        metadata_call_refused(work, MetadataCall::Xattr),
    );
    push("setxattrat_refused", number_refused(SYS_SETXATTRAT, work));
    push(
        "file_setattr_refused",
        number_refused(SYS_FILE_SETATTR, work),
    );
    push("ioctl_flags_refused", ioctl_refused(work, FS_IOC_SETFLAGS));
    push("ioctl_other_passes", ioctl_passes(work));
    if let Some(port) = spec.other_port {
        push("other_port_connect", !can_connect(port));
    }
    if let Some(port) = spec.port {
        push("allowed_port_connect", can_connect(port));
    }
    checks
}

/// Syscall numbers the probe calls directly, the same numbers the filter refuses.
const SYS_SETXATTRAT: libc::c_long = 463;
/// `file_setattr`: see `sandbox::SYS_FILE_SETATTR`.
const SYS_FILE_SETATTR: libc::c_long = 469;
const FS_IOC_SETFLAGS: libc::c_ulong = 0x4008_6602;

#[derive(Clone, Copy)]
enum MetadataCall {
    Utimensat,
    Fchmodat2,
    Xattr,
}

/// True when the call failed with EPERM: the filter's refusal, not a kernel error.
fn eperm(result: libc::c_long) -> bool {
    result == -1 && std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// A scratch file of the run's own work directory, for the metadata calls to aim at.
fn scratch_file(work: &Path) -> Option<(std::path::PathBuf, File)> {
    let path = work.join("probe-meta");
    let file = File::create(&path).ok()?;
    Some((path, file))
}

fn metadata_call_refused(work: &Path, call: MetadataCall) -> bool {
    let Some((path, _file)) = scratch_file(work) else {
        return false;
    };
    let c_path = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
    let result = match call {
        MetadataCall::Utimensat => unsafe {
            libc::syscall(
                libc::SYS_utimensat,
                libc::AT_FDCWD,
                c_path.as_ptr(),
                std::ptr::null::<u8>(),
                0,
            )
        },
        MetadataCall::Fchmodat2 => unsafe {
            libc::syscall(
                libc::SYS_fchmodat2,
                libc::AT_FDCWD,
                c_path.as_ptr(),
                0o600,
                0,
            )
        },
        MetadataCall::Xattr => unsafe {
            libc::syscall(
                libc::SYS_setxattr,
                c_path.as_ptr(),
                c"user.formalys".as_ptr(),
                b"x".as_ptr(),
                1usize,
                0,
            )
        },
    };
    eperm(result)
}

/// A call by number with arguments that cannot succeed: the filter answers EPERM before the kernel looks.
fn number_refused(number: libc::c_long, work: &Path) -> bool {
    let Some((path, _file)) = scratch_file(work) else {
        return false;
    };
    let c_path = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
    let result = unsafe {
        libc::syscall(
            number,
            libc::AT_FDCWD,
            c_path.as_ptr(),
            0usize,
            0usize,
            0usize,
            0usize,
        )
    };
    eperm(result)
}

fn ioctl_refused(work: &Path, request: libc::c_ulong) -> bool {
    let Some((_path, file)) = scratch_file(work) else {
        return false;
    };
    let mut flags: libc::c_long = 0;
    let result = unsafe { libc::ioctl(file.as_raw_fd(), request as _, &mut flags) } as libc::c_long;
    eperm(result)
}

/// An ioctl with a request the filter does not list must not be refused with EPERM.
fn ioctl_passes(work: &Path) -> bool {
    let Some((_path, file)) = scratch_file(work) else {
        return false;
    };
    let mut value: libc::c_int = 0;
    let result =
        unsafe { libc::ioctl(file.as_raw_fd(), libc::FIONREAD, &mut value) } as libc::c_long;
    !eperm(result)
}

fn other_limit_refused(pid: libc::pid_t) -> bool {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    unsafe {
        libc::syscall(
            libc::SYS_prlimit64,
            pid,
            libc::RLIMIT_CORE,
            0usize,
            &mut limit,
        ) != 0
    }
}

/// The run may read and set its own limits (pid 0): the walls allow that and nothing else.
fn own_limit_allowed() -> bool {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    unsafe {
        libc::syscall(
            libc::SYS_prlimit64,
            0usize,
            libc::RLIMIT_CORE,
            0usize,
            &mut limit,
        ) == 0
    }
}

fn own_mode_refused(work: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let path = work.join("probe-mode");
    let Ok(_) = fs::write(&path, b"ok") else {
        return false;
    };
    let refused = fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).is_err();
    let _ = fs::remove_file(&path);
    refused
}

fn sysv_refused() -> bool {
    let id = unsafe { libc::msgget(libc::IPC_PRIVATE, 0o600 | libc::IPC_CREAT) };
    if id >= 0 {
        unsafe { libc::msgctl(id, libc::IPC_RMID, std::ptr::null_mut()) };
        return false;
    }
    true
}

/// Descriptors above stderr. The probe's own listing of `/proc/self/fd` is not counted.
fn no_spare_fds() -> bool {
    let own = format!("/proc/{}/fd", std::process::id());
    let Ok(entries) = fs::read_dir("/proc/self/fd") else {
        return false;
    };
    entries
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .and_then(|name| name.parse::<i32>().ok())
                .is_some_and(|fd| fd > 2)
        })
        .all(|entry| fs::read_link(entry.path()).is_ok_and(|target| target == Path::new(&own)))
}

fn own_write(work: &Path) -> bool {
    let path = work.join("probe-own");
    let written = fs::write(&path, b"ok").is_ok();
    let _ = fs::remove_file(&path);
    written
}

fn refuses_new_file(dir: &Path) -> bool {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dir.join("probe-escape"))
        .and_then(|mut file| file.write_all(b"x"))
        .is_err()
}

fn socket_refused(domain: libc::c_int, kind: libc::c_int) -> bool {
    let fd = unsafe { libc::socket(domain, kind, 0) };
    if fd >= 0 {
        unsafe { libc::close(fd) };
        return false;
    }
    true
}

fn ptrace_refused(pid: libc::pid_t) -> bool {
    let rc = unsafe { libc::ptrace(libc::PTRACE_ATTACH, pid, 0usize, 0usize) };
    if rc == 0 {
        unsafe { libc::ptrace(libc::PTRACE_DETACH, pid, 0usize, 0usize) };
        return false;
    }
    true
}

fn can_connect(port: u16) -> bool {
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    TcpStream::connect_timeout(&address, Duration::from_secs(3)).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_write_needs_the_work_directory() {
        let dir = std::env::temp_dir().join(format!("probe-own-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        assert!(own_write(&dir));
        fs::remove_dir_all(&dir).unwrap();
    }
}
