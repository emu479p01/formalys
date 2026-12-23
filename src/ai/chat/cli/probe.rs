//! The self-test that runs inside the walls. Each forbidden action must fail; each allowed one must work.
use super::launcher::Spec;
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    net::{Ipv4Addr, SocketAddr, TcpStream},
    path::Path,
    process::Command,
    time::Duration,
};

pub(crate) struct Check {
    pub id: &'static str,
    pub ok: bool,
}

/// Runs every check from inside the process that holds the walls. `work` is the run's writable directory.
pub(crate) fn run(spec: &Spec, work: &Path) -> Vec<Check> {
    let parent = unsafe { libc::getppid() };
    let mut checks = Vec::new();
    checks.push(Check {
        id: "own_proc",
        ok: File::open("/proc/self/status").is_ok(),
    });
    checks.push(Check {
        id: "own_write",
        ok: own_write(work),
    });
    checks.push(Check {
        id: "forbidden_read",
        ok: spec.forbid.iter().all(|path| File::open(path).is_err()),
    });
    checks.push(Check {
        id: "system_file_read",
        ok: File::open("/etc/passwd").is_err(),
    });
    checks.push(Check {
        id: "forbidden_write",
        ok: spec.forbid_write.as_deref().is_none_or(refuses_new_file),
    });
    checks.push(Check {
        id: "outside_exec",
        ok: Command::new("/bin/sh")
            .args(["-c", "exit 0"])
            .status()
            .is_err(),
    });
    checks.push(Check {
        id: "udp_socket",
        ok: socket_refused(libc::AF_INET, libc::SOCK_DGRAM),
    });
    checks.push(Check {
        id: "raw_socket",
        ok: socket_refused(libc::AF_INET, libc::SOCK_RAW),
    });
    checks.push(Check {
        id: "netlink_socket",
        ok: socket_refused(libc::AF_NETLINK, libc::SOCK_RAW),
    });
    checks.push(Check {
        id: "packet_socket",
        ok: socket_refused(libc::AF_PACKET, libc::SOCK_RAW),
    });
    checks.push(Check {
        id: "parent_signal",
        ok: unsafe { libc::kill(parent, 0) } != 0,
    });
    checks.push(Check {
        id: "parent_proc",
        ok: File::open(format!("/proc/{parent}/status")).is_err(),
    });
    checks.push(Check {
        id: "parent_ptrace",
        ok: ptrace_refused(parent),
    });
    if let Some(port) = spec.other_port {
        checks.push(Check {
            id: "other_port_connect",
            ok: !can_connect(port),
        });
    }
    if let Some(port) = spec.port {
        checks.push(Check {
            id: "allowed_port_connect",
            ok: can_connect(port),
        });
    }
    checks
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
