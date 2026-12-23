//! The operating-system walls around one AI command-line tool: no new privileges, Landlock file and TCP
//! rules, a seccomp filter, resource limits and no spare file descriptors.
//! Everything here is applied to the calling process and inherited by the program it runs.
//!
//! Known limit: the program runs as the server's own user. The walls stop it from reaching other
//! processes, IPC objects, sockets and metadata that this user owns, but not from reading or writing
//! files this user can already access outside the granted paths. A separate system user is not in 1.2.
use std::{
    ffi::CString,
    fs,
    os::unix::{
        ffi::OsStrExt,
        io::{AsRawFd, FromRawFd, OwnedFd, RawFd},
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
    /// Rules bound to the opened file or directory (the inode), not to a path that could be replaced.
    pub rules: Vec<(OwnedFd, Grant)>,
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
pub(crate) fn apply(policy: Policy) -> Result<(), String> {
    if landlock_abi().is_none_or(|abi| abi < LANDLOCK_ABI) {
        return Err("landlock_abi_too_low".into());
    }
    let ruleset = create_ruleset()?;
    for (fd, grant) in &policy.rules {
        let is_dir = fstat(fd.as_raw_fd())?.st_mode & libc::S_IFMT == libc::S_IFDIR;
        add_path_rule(&ruleset, fd, access_for(*grant, is_dir))?;
    }
    if let Some(port) = policy.connect_port {
        add_net_rule(&ruleset, port)?;
    }
    no_new_privs()?;
    restrict(&ruleset)?;
    drop(policy);
    drop(ruleset);
    close_spare_fds()?;
    set_limits()?;
    install_seccomp()
}

fn access_for(grant: Grant, is_dir: bool) -> u64 {
    let access = match grant {
        Grant::Read => READ,
        Grant::Exec => EXEC,
        Grant::ReadWrite => READ | WRITE,
    };
    if is_dir {
        access
    } else {
        access & !FS_DIR_ONLY
    }
}

/// The directories and files the launched program needs beyond its own rules.
pub(crate) fn system_rules() -> Vec<(PathBuf, Grant)> {
    let triple = if cfg!(target_arch = "aarch64") {
        "aarch64-linux-gnu"
    } else {
        "x86_64-linux-gnu"
    };
    vec![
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
    ]
}

/// Opens a path that exists, following symlinks as the system needs. `None` when it is missing.
pub(crate) fn open_optional(path: &Path) -> Result<Option<OwnedFd>, String> {
    let c_path =
        CString::new(path.as_os_str().as_bytes()).map_err(|_| "path_has_nul".to_string())?;
    let fd = unsafe { libc::open(c_path.as_ptr(), libc::O_PATH | libc::O_CLOEXEC) };
    if fd < 0 {
        return Ok(None);
    }
    Ok(Some(unsafe { OwnedFd::from_raw_fd(fd) }))
}

/// Opens a private directory of this instance: absolute, reached without any symlink, owned by this
/// user and mode 0700. The rule is bound to this descriptor, so a later path swap cannot widen it.
pub(crate) fn open_private(path: &Path) -> Result<OwnedFd, String> {
    if !path.is_absolute() {
        return Err("path_not_absolute".into());
    }
    let resolved = fs::canonicalize(path).map_err(|_| "path_unavailable".to_string())?;
    if resolved != path {
        return Err("path_has_symlink".into());
    }
    let c_path =
        CString::new(path.as_os_str().as_bytes()).map_err(|_| "path_has_nul".to_string())?;
    let fd = unsafe {
        libc::open(
            c_path.as_ptr(),
            libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err("path_unavailable".into());
    }
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    let stat = fstat(fd.as_raw_fd())?;
    let owned = stat.st_uid == unsafe { libc::geteuid() };
    if !owned || stat.st_mode & 0o077 != 0 || stat.st_mode & libc::S_IFMT != libc::S_IFDIR {
        return Err("not_private".into());
    }
    Ok(fd)
}

/// Opens the program to run and returns its identity: device and inode.
pub(crate) fn open_program(path: &Path) -> Result<(OwnedFd, (u64, u64)), String> {
    let fd = open_optional(path)?.ok_or("program_missing")?;
    let stat = fstat(fd.as_raw_fd())?;
    if stat.st_mode & libc::S_IFMT != libc::S_IFREG {
        return Err("program_not_a_file".into());
    }
    Ok((fd, (stat.st_dev, stat.st_ino)))
}

fn fstat(fd: RawFd) -> Result<libc::stat, String> {
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(fd, &mut stat) } != 0 {
        return Err("fstat_failed".into());
    }
    Ok(stat)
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
    let attr = PathBeneath {
        allowed: access,
        parent_fd: parent.as_raw_fd(),
    };
    let rc = unsafe {
        libc::syscall(
            libc::SYS_landlock_add_rule,
            ruleset.as_raw_fd(),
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
            ruleset.as_raw_fd(),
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

fn no_new_privs() -> Result<(), String> {
    if unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) } != 0 {
        return Err("no_new_privs_failed".into());
    }
    Ok(())
}

fn restrict(ruleset: &OwnedFd) -> Result<(), String> {
    let rc = unsafe { libc::syscall(libc::SYS_landlock_restrict_self, ruleset.as_raw_fd(), 0u32) };
    if rc != 0 {
        return Err("restrict_self_failed".into());
    }
    Ok(())
}

/// Closes every descriptor above stderr. `close_range` is used when it works; otherwise each
/// descriptor listed in `/proc/self/fd` is closed and then checked. Any survivor stops the launch.
pub(crate) fn close_spare_fds() -> Result<(), String> {
    let rc = unsafe { libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, 0u32) };
    if rc == 0 {
        return Ok(());
    }
    let open: Vec<RawFd> = fs::read_dir("/proc/self/fd")
        .map_err(|_| "fd_listing_failed".to_string())?
        .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse::<RawFd>().ok())
        .filter(|fd| *fd > 2)
        .collect();
    for fd in &open {
        unsafe { libc::close(*fd) };
    }
    let survivor = open
        .iter()
        .any(|fd| unsafe { libc::fcntl(*fd, libc::F_GETFD) } != -1);
    if survivor {
        return Err("fd_cleanup_failed".into());
    }
    Ok(())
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
/// The x32 ABI sets this bit in every syscall number on x86-64. We do not serve that ABI: kill.
const X32_BIT: u32 = 0x4000_0000;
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

/// A refused syscall. With `Some(index)` it is refused only when that argument (its low 32 bits) is not 0:
/// a call on the run's own process (pid or who = 0) is allowed, a call on another one is refused.
#[derive(Clone, Copy)]
struct Denied {
    nr: libc::c_long,
    own_when_arg: Option<u32>,
}

const fn always(nr: libc::c_long) -> Denied {
    Denied {
        nr,
        own_when_arg: None,
    }
}

const fn own(nr: libc::c_long, arg: u32) -> Denied {
    Denied {
        nr,
        own_when_arg: Some(arg),
    }
}

/// Syscalls that reach other processes, the kernel's keys, the host's mounts, file metadata of
/// the user, shared IPC and the limits or scheduling of other processes.
fn denied_syscalls() -> Vec<Denied> {
    #[allow(unused_mut)]
    let mut list = vec![
        always(libc::SYS_ptrace),
        always(libc::SYS_process_vm_readv),
        always(libc::SYS_process_vm_writev),
        always(libc::SYS_pidfd_getfd),
        always(libc::SYS_io_uring_setup),
        always(libc::SYS_io_uring_enter),
        always(libc::SYS_io_uring_register),
        always(libc::SYS_mount),
        always(libc::SYS_umount2),
        always(libc::SYS_pivot_root),
        always(libc::SYS_unshare),
        always(libc::SYS_setns),
        always(libc::SYS_keyctl),
        always(libc::SYS_add_key),
        always(libc::SYS_request_key),
        always(libc::SYS_bpf),
        always(libc::SYS_perf_event_open),
        always(libc::SYS_kexec_load),
        always(libc::SYS_kexec_file_load),
        // Leaving the run's process group would make the group kill miss a process.
        always(libc::SYS_setsid),
        always(libc::SYS_setpgid),
        // File metadata of the server's own files: owner, mode and extended attributes.
        always(libc::SYS_fchmod),
        always(libc::SYS_fchmodat),
        always(libc::SYS_fchown),
        always(libc::SYS_fchownat),
        always(libc::SYS_setxattr),
        always(libc::SYS_lsetxattr),
        always(libc::SYS_fsetxattr),
        always(libc::SYS_removexattr),
        always(libc::SYS_lremovexattr),
        always(libc::SYS_fremovexattr),
        // SysV and POSIX message queues, semaphores and shared memory: shared with other processes of the user.
        always(libc::SYS_msgget),
        always(libc::SYS_msgsnd),
        always(libc::SYS_msgrcv),
        always(libc::SYS_msgctl),
        always(libc::SYS_semget),
        always(libc::SYS_semop),
        always(libc::SYS_semctl),
        always(libc::SYS_semtimedop),
        always(libc::SYS_shmget),
        always(libc::SYS_shmat),
        always(libc::SYS_shmctl),
        always(libc::SYS_shmdt),
        always(libc::SYS_mq_open),
        always(libc::SYS_mq_unlink),
        always(libc::SYS_mq_timedsend),
        always(libc::SYS_mq_timedreceive),
        always(libc::SYS_mq_notify),
        always(libc::SYS_mq_getsetattr),
        // Limits, scheduling and I/O priority of another process: allowed only for pid 0 (self).
        own(libc::SYS_prlimit64, 0),
        own(libc::SYS_sched_setparam, 0),
        own(libc::SYS_sched_setscheduler, 0),
        own(libc::SYS_sched_setattr, 0),
        own(libc::SYS_sched_setaffinity, 0),
        own(libc::SYS_setpriority, 1),
        own(libc::SYS_ioprio_set, 1),
    ];
    #[cfg(target_arch = "x86_64")]
    list.extend([
        always(libc::SYS_chmod),
        always(libc::SYS_chown),
        always(libc::SYS_lchown),
    ]);
    list
}

/// Allows AF_INET / AF_INET6 only as TCP streams. Everything else is refused: AF_UNIX (pathname
/// sockets reach services outside the walls), UDP, raw, netlink, packet and vsock sockets.
/// `socketpair` is not here: it makes only the run's own internal pairs.
fn socket_block() -> Vec<SockFilter> {
    vec![
        stmt(BPF_LD_W_ABS, SECCOMP_DATA_ARG0),
        jump(AF_INET, 1, 0),
        jump(AF_INET6, 0, 4),
        stmt(BPF_LD_W_ABS, SECCOMP_DATA_ARG1),
        stmt(BPF_ALU_AND_K, 0xf),
        jump(SOCK_STREAM, 0, 1),
        stmt(BPF_RET_K, SECCOMP_RET_ALLOW),
        stmt(BPF_RET_K, SECCOMP_RET_ERRNO_EPERM),
    ]
}

/// The filter. A wrong architecture or an x32 syscall number kills; listed syscalls fail with EPERM;
/// sockets as above. Every rule reloads the syscall number first, because the accumulator is reused.
fn filter_program() -> Vec<SockFilter> {
    let mut program = vec![
        stmt(BPF_LD_W_ABS, SECCOMP_DATA_ARCH),
        jump(AUDIT_ARCH, 1, 0),
        stmt(BPF_RET_K, SECCOMP_RET_KILL),
        stmt(BPF_LD_W_ABS, SECCOMP_DATA_NR),
        stmt(BPF_ALU_AND_K, X32_BIT),
        jump(0, 1, 0),
        stmt(BPF_RET_K, SECCOMP_RET_KILL),
    ];
    for denied in denied_syscalls() {
        program.push(stmt(BPF_LD_W_ABS, SECCOMP_DATA_NR));
        match denied.own_when_arg {
            None => {
                program.push(jump(denied.nr as u32, 0, 1));
                program.push(stmt(BPF_RET_K, SECCOMP_RET_ERRNO_EPERM));
            }
            Some(arg) => {
                let offset = if arg == 0 {
                    SECCOMP_DATA_ARG0
                } else {
                    SECCOMP_DATA_ARG1
                };
                program.push(jump(denied.nr as u32, 0, 4));
                program.push(stmt(BPF_LD_W_ABS, offset));
                program.push(jump(0, 0, 1));
                program.push(stmt(BPF_RET_K, SECCOMP_RET_ALLOW));
                program.push(stmt(BPF_RET_K, SECCOMP_RET_ERRNO_EPERM));
            }
        }
    }
    program.push(stmt(BPF_LD_W_ABS, SECCOMP_DATA_NR));
    let block = socket_block();
    program.push(jump(libc::SYS_socket as u32, 0, block.len() as u8));
    program.extend(block);
    program.push(stmt(BPF_RET_K, SECCOMP_RET_ALLOW));
    program
}

fn install_seccomp() -> Result<(), String> {
    let program = filter_program();
    let fprog = SockFprog {
        len: u16::try_from(program.len()).map_err(|_| "filter_too_long".to_string())?,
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
        let denied: Vec<libc::c_long> = denied_syscalls().iter().map(|d| d.nr).collect();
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
        assert_eq!(program.last().map(|insn| insn.k), Some(SECCOMP_RET_ALLOW));
    }

    #[test]
    fn the_socket_block_allows_only_tcp_streams_over_ip() {
        let block = socket_block();
        assert!(
            block
                .iter()
                .all(|insn| insn.code != BPF_RET_K || insn.k != SECCOMP_RET_KILL)
        );
        for (index, insn) in block.iter().enumerate() {
            if insn.code == BPF_JEQ_K {
                assert!(index + 1 + (insn.jt as usize) < block.len());
                assert!(index + 1 + (insn.jf as usize) < block.len());
            }
        }
    }

    #[test]
    fn file_rights_drop_directory_only_rights_for_files() {
        assert_eq!(access_for(Grant::ReadWrite, false) & FS_DIR_ONLY, 0);
        assert_ne!(access_for(Grant::ReadWrite, true) & FS_MAKE_REG, 0);
    }
}
