//! The operating-system walls around one AI command-line tool: no new privileges,
//! Landlock file and TCP rules, a seccomp filter, resource limits and no spare file descriptors.
//! Everything here is applied to the calling process and inherited by the program it runs.
use std::{
    ffi::CString,
    fs,
    os::unix::{
        ffi::OsStrExt,
        io::{FromRawFd, OwnedFd},
    },
    path::{Path, PathBuf},
};

/// Landlock ABI 6 scopes signals and abstract sockets, so a run cannot reach its parent.
pub(crate) const LANDLOCK_ABI: u32 = 6;

const CREATE_RULESET_VERSION: u32 = 1;
const RULE_PATH_BENEATH: libc::c_uint = 1;
const RULE_NET_PORT: libc::c_uint = 2;

const FS_EXECUTE: u64 = 1 << 0;
const FS_WRITE_FILE: u64 = 1 << 1;
const FS_READ_FILE: u64 = 1 << 2;
const FS_READ_DIR: u64 = 1 << 3;
const FS_REMOVE_DIR: u64 = 1 << 4;
const FS_REMOVE_FILE: u64 = 1 << 5;
const FS_MAKE_DIR: u64 = 1 << 7;
const FS_MAKE_REG: u64 = 1 << 8;
const FS_MAKE_SYM: u64 = 1 << 12;
const FS_TRUNCATE: u64 = 1 << 14;
/// Every file access right of ABI 5. Anything not granted is refused.
const FS_ALL: u64 = (1 << 16) - 1;
/// Rights that only make sense on a directory.
const FS_DIR_ONLY: u64 =
    FS_READ_DIR | FS_REMOVE_DIR | FS_REMOVE_FILE | FS_MAKE_DIR | FS_MAKE_REG | FS_MAKE_SYM;

const NET_BIND_TCP: u64 = 1 << 0;
const NET_CONNECT_TCP: u64 = 1 << 1;
const SCOPE_SIGNAL: u64 = 1 << 0;
const SCOPE_ABSTRACT_UNIX: u64 = 1 << 1;

const READ: u64 = FS_READ_FILE | FS_READ_DIR;
const EXEC: u64 = FS_EXECUTE | FS_READ_FILE;
const WRITE: u64 = FS_WRITE_FILE
    | FS_REMOVE_FILE
    | FS_REMOVE_DIR
    | FS_MAKE_REG
    | FS_MAKE_DIR
    | FS_MAKE_SYM
    | FS_TRUNCATE;

/// What a path grants. Read lists and reads; Exec also runs a file; ReadWrite also creates and removes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Grant {
    Read,
    Exec,
    ReadWrite,
}

pub(crate) struct Policy {
    pub rules: Vec<(PathBuf, Grant)>,
    /// The only TCP port on 127.0.0.1 the run may connect to. No bind at all.
    pub connect_port: Option<u16>,
}

#[repr(C)]
struct RulesetAttr {
    handled_fs: u64,
    handled_net: u64,
    scoped: u64,
}

#[repr(C, packed)]
struct PathBeneath {
    allowed: u64,
    parent_fd: i32,
}

#[repr(C)]
struct NetPort {
    allowed: u64,
    port: u64,
}

/// The Landlock ABI of this kernel, or `None` when Landlock is off.
pub(crate) fn landlock_abi() -> Option<u32> {
    let abi = unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            std::ptr::null::<RulesetAttr>(),
            0usize,
            CREATE_RULESET_VERSION,
        )
    };
    u32::try_from(abi).ok().filter(|abi| *abi > 0)
}

/// Whether the kernel accepts seccomp filters.
pub(crate) fn seccomp_supported() -> bool {
    unsafe { libc::prctl(libc::PR_GET_SECCOMP, 0, 0, 0, 0) >= 0 }
}

/// Applies the policy and the seccomp filter. Fails closed: any error stops the launch.
pub(crate) fn apply(policy: &Policy) -> Result<(), String> {
    if landlock_abi().is_none_or(|abi| abi < LANDLOCK_ABI) {
        return Err("landlock_abi_too_low".into());
    }
    let mut opened = Vec::new();
    for (path, grant) in &policy.rules {
        if let Some(rule) = open_rule(path, *grant)? {
            opened.push(rule);
        }
    }
    let ruleset = create_ruleset()?;
    for (fd, access) in &opened {
        add_path_rule(&ruleset, fd, *access)?;
    }
    if let Some(port) = policy.connect_port {
        add_net_rule(&ruleset, port)?;
    }
    no_new_privs()?;
    restrict(&ruleset)?;
    drop(opened);
    drop(ruleset);
    close_spare_fds();
    set_limits()?;
    install_seccomp()
}

/// The directories and files the launched program needs beyond its own rules.
pub(crate) fn system_rules() -> Vec<(PathBuf, Grant)> {
    let triple = if cfg!(target_arch = "aarch64") {
        "aarch64-linux-gnu"
    } else {
        "x86_64-linux-gnu"
    };
    let mut rules = vec![
        (PathBuf::from(format!("/lib/{triple}")), Grant::Exec),
        (PathBuf::from("/lib64"), Grant::Exec),
        (PathBuf::from("/etc/ld.so.cache"), Grant::Read),
        (PathBuf::from("/etc/ld.so.preload"), Grant::Read),
        (PathBuf::from("/dev/null"), Grant::ReadWrite),
        (PathBuf::from("/dev/urandom"), Grant::Read),
        (PathBuf::from("/dev/random"), Grant::Read),
        (PathBuf::from("/proc/self"), Grant::Read),
        (PathBuf::from("/proc/cpuinfo"), Grant::Read),
        (PathBuf::from("/proc/meminfo"), Grant::Read),
        (PathBuf::from("/proc/stat"), Grant::Read),
        (PathBuf::from("/sys/devices/system/cpu"), Grant::Read),
    ];
    rules.retain(|(path, _)| path.exists());
    rules
}

fn open_rule(path: &Path, grant: Grant) -> Result<Option<(OwnedFd, u64)>, String> {
    let Ok(meta) = fs::metadata(path) else {
        return Ok(None);
    };
    let c_path =
        CString::new(path.as_os_str().as_bytes()).map_err(|_| "path_has_nul".to_string())?;
    let fd = unsafe { libc::open(c_path.as_ptr(), libc::O_PATH | libc::O_CLOEXEC) };
    if fd < 0 {
        return Err("open_rule_failed".into());
    }
    let mut access = match grant {
        Grant::Read => READ,
        Grant::Exec => EXEC,
        Grant::ReadWrite => READ | WRITE,
    };
    if !meta.is_dir() {
        access &= !FS_DIR_ONLY;
    }
    Ok(Some((unsafe { OwnedFd::from_raw_fd(fd) }, access)))
}

fn create_ruleset() -> Result<OwnedFd, String> {
    let attr = RulesetAttr {
        handled_fs: FS_ALL,
        handled_net: NET_BIND_TCP | NET_CONNECT_TCP,
        scoped: SCOPE_SIGNAL | SCOPE_ABSTRACT_UNIX,
    };
    let fd = unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            &attr as *const RulesetAttr,
            std::mem::size_of::<RulesetAttr>(),
            0u32,
        )
    };
    let fd = i32::try_from(fd).map_err(|_| "ruleset_failed".to_string())?;
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn add_path_rule(ruleset: &OwnedFd, parent: &OwnedFd, access: u64) -> Result<(), String> {
    use std::os::unix::io::AsRawFd;
    let attr = PathBeneath {
        allowed: access,
        parent_fd: parent.as_raw_fd(),
    };
    let rc = unsafe {
        libc::syscall(
            libc::SYS_landlock_add_rule,
            ruleset_raw(ruleset),
            RULE_PATH_BENEATH,
            &attr as *const PathBeneath,
            0u32,
        )
    };
    if rc != 0 {
        return Err("add_path_rule_failed".into());
    }
    Ok(())
}

fn add_net_rule(ruleset: &OwnedFd, port: u16) -> Result<(), String> {
    let attr = NetPort {
        allowed: NET_CONNECT_TCP,
        port: u64::from(port),
    };
    let rc = unsafe {
        libc::syscall(
            libc::SYS_landlock_add_rule,
            ruleset_raw(ruleset),
            RULE_NET_PORT,
            &attr as *const NetPort,
            0u32,
        )
    };
    if rc != 0 {
        return Err("add_net_rule_failed".into());
    }
    Ok(())
}

fn ruleset_raw(ruleset: &OwnedFd) -> i32 {
    use std::os::unix::io::AsRawFd;
    ruleset.as_raw_fd()
}

fn no_new_privs() -> Result<(), String> {
    if unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) } != 0 {
        return Err("no_new_privs_failed".into());
    }
    Ok(())
}

fn restrict(ruleset: &OwnedFd) -> Result<(), String> {
    let rc = unsafe { libc::syscall(libc::SYS_landlock_restrict_self, ruleset_raw(ruleset), 0u32) };
    if rc != 0 {
        return Err("restrict_self_failed".into());
    }
    Ok(())
}

/// Closes every descriptor above stderr, including the rule descriptors just used.
fn close_spare_fds() {
    unsafe {
        libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, 0u32);
    }
}

fn set_limits() -> Result<(), String> {
    let limits = [
        (libc::RLIMIT_CORE, 0),
        (libc::RLIMIT_NOFILE, 256),
        (libc::RLIMIT_FSIZE, 512 << 20),
        (libc::RLIMIT_CPU, 1_200),
    ];
    for (resource, value) in limits {
        let rlimit = libc::rlimit {
            rlim_cur: value,
            rlim_max: value,
        };
        if unsafe { libc::setrlimit(resource, &rlimit) } != 0 {
            return Err("setrlimit_failed".into());
        }
    }
    Ok(())
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SockFilter {
    code: u16,
    jt: u8,
    jf: u8,
    k: u32,
}

#[repr(C)]
struct SockFprog {
    len: u16,
    filter: *const SockFilter,
}

const BPF_LD_W_ABS: u16 = 0x20;
const BPF_JEQ_K: u16 = 0x15;
const BPF_RET_K: u16 = 0x06;
const BPF_ALU_AND_K: u16 = 0x54;
const SECCOMP_RET_KILL: u32 = 0x8000_0000;
const SECCOMP_RET_ERRNO_EPERM: u32 = 0x0005_0001;
const SECCOMP_RET_ALLOW: u32 = 0x7fff_0000;
const SECCOMP_DATA_NR: u32 = 0;
const SECCOMP_DATA_ARCH: u32 = 4;
const SECCOMP_DATA_ARG0: u32 = 16;
const SECCOMP_DATA_ARG1: u32 = 24;
const AF_UNIX: u32 = 1;
const AF_INET: u32 = 2;
const AF_INET6: u32 = 10;
const SOCK_STREAM: u32 = 1;

fn stmt(code: u16, k: u32) -> SockFilter {
    SockFilter {
        code,
        jt: 0,
        jf: 0,
        k,
    }
}

fn jump(k: u32, jt: u8, jf: u8) -> SockFilter {
    SockFilter {
        code: BPF_JEQ_K,
        jt,
        jf,
        k,
    }
}

#[cfg(target_arch = "x86_64")]
const AUDIT_ARCH: u32 = 0xc000_003e;
#[cfg(target_arch = "aarch64")]
const AUDIT_ARCH: u32 = 0xc000_00b7;

/// Syscalls that let a run reach other processes, the kernel's keys, or the host's mounts.
fn denied_syscalls() -> Vec<libc::c_long> {
    vec![
        libc::SYS_ptrace,
        libc::SYS_process_vm_readv,
        libc::SYS_process_vm_writev,
        libc::SYS_pidfd_getfd,
        libc::SYS_io_uring_setup,
        libc::SYS_io_uring_enter,
        libc::SYS_io_uring_register,
        libc::SYS_mount,
        libc::SYS_umount2,
        libc::SYS_pivot_root,
        libc::SYS_unshare,
        libc::SYS_setns,
        libc::SYS_keyctl,
        libc::SYS_add_key,
        libc::SYS_request_key,
        libc::SYS_bpf,
        libc::SYS_perf_event_open,
        libc::SYS_kexec_load,
        libc::SYS_kexec_file_load,
        // Leaving the run's process group would make the group kill miss a process.
        libc::SYS_setsid,
        libc::SYS_setpgid,
    ]
}

/// Allows AF_UNIX, and AF_INET / AF_INET6 only as TCP streams. Everything else is refused:
/// UDP, raw, netlink, packet and vsock sockets.
fn socket_block() -> Vec<SockFilter> {
    vec![
        stmt(BPF_LD_W_ABS, SECCOMP_DATA_ARG0),
        jump(AF_UNIX, 7, 0),
        jump(AF_INET, 2, 0),
        jump(AF_INET6, 1, 0),
        stmt(BPF_RET_K, SECCOMP_RET_ERRNO_EPERM),
        stmt(BPF_LD_W_ABS, SECCOMP_DATA_ARG1),
        SockFilter {
            code: BPF_ALU_AND_K,
            jt: 0,
            jf: 0,
            k: 0xf,
        },
        jump(SOCK_STREAM, 1, 0),
        stmt(BPF_RET_K, SECCOMP_RET_ERRNO_EPERM),
        stmt(BPF_RET_K, SECCOMP_RET_ALLOW),
    ]
}

/// The filter: wrong architecture kills; listed syscalls fail with EPERM; sockets as above.
fn filter_program() -> Vec<SockFilter> {
    let mut program = vec![
        stmt(BPF_LD_W_ABS, SECCOMP_DATA_ARCH),
        jump(AUDIT_ARCH, 1, 0),
        stmt(BPF_RET_K, SECCOMP_RET_KILL),
        stmt(BPF_LD_W_ABS, SECCOMP_DATA_NR),
    ];
    for nr in denied_syscalls() {
        program.push(jump(nr as u32, 0, 1));
        program.push(stmt(BPF_RET_K, SECCOMP_RET_ERRNO_EPERM));
    }
    let block = socket_block();
    program.push(jump(libc::SYS_socket as u32, 0, block.len() as u8));
    program.extend(block);
    program.push(stmt(BPF_RET_K, SECCOMP_RET_ALLOW));
    program
}

fn install_seccomp() -> Result<(), String> {
    let program = filter_program();
    let fprog = SockFprog {
        len: program.len() as u16,
        filter: program.as_ptr(),
    };
    let rc = unsafe { libc::syscall(libc::SYS_seccomp, 1u32, 0u32, &fprog as *const SockFprog) };
    if rc != 0 {
        return Err("seccomp_failed".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_filter_refuses_leaving_the_process_group() {
        let denied = denied_syscalls();
        assert!(denied.contains(&libc::SYS_setsid));
        assert!(denied.contains(&libc::SYS_setpgid));
        assert!(denied.contains(&libc::SYS_ptrace));
    }

    #[test]
    fn filter_jumps_stay_inside_the_program() {
        let program = filter_program();
        for (index, insn) in program.iter().enumerate() {
            if insn.code == BPF_JEQ_K {
                assert!(index + 1 + (insn.jt as usize) < program.len());
                assert!(index + 1 + (insn.jf as usize) < program.len());
            }
        }
    }
}
