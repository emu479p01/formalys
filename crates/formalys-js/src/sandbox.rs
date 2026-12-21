//! Process hardening. Everything here runs before any script is compiled.

use std::collections::BTreeMap;

use seccompiler::{
    BpfProgram, SeccompAction, SeccompCmpArgLen, SeccompCmpOp, SeccompCondition, SeccompFilter,
    SeccompRule, apply_filter_all_threads,
};

use crate::Limits;

/// Address space allowed beyond the QuickJS heap: binary, stack and frames.
const ADDRESS_HEADROOM: usize = 384 << 20;
/// Process stack kept free above the script stack limit.
const STACK_MARGIN: u64 = 1 << 20;

/// Closes inherited descriptors, sets resource limits and installs the system
/// call filter. Any error means the caller must not run scripts.
pub fn enter(limits: &Limits) -> Result<(), String> {
    let failed = |what: &str| format!("{what}: {}", std::io::Error::last_os_error());
    // Load the local time zone now; it cannot be read once files are closed off.
    // SAFETY: plain libc calls on valid local values.
    unsafe {
        let mut parts: libc::tm = std::mem::zeroed();
        libc::localtime_r(&0, &mut parts);

        if libc::syscall(libc::SYS_close_range, 3_u32, u32::MAX, 0_u32) != 0 {
            return Err(failed("close inherited descriptors"));
        }
        if libc::prctl(libc::PR_SET_DUMPABLE, 0) != 0 {
            return Err(failed("disable core dumps and tracing"));
        }
        // A script limit beyond the real stack would crash instead of throwing.
        let mut stack: libc::rlimit = std::mem::zeroed();
        if libc::getrlimit(libc::RLIMIT_STACK, &mut stack) != 0 {
            return Err(failed("read stack limit"));
        }
        if (limits.stack_bytes as u64).saturating_add(STACK_MARGIN) > stack.rlim_cur as u64 {
            return Err("script stack limit exceeds the process stack".into());
        }
        let address = limits.memory_bytes.saturating_add(ADDRESS_HEADROOM) as libc::rlim_t;
        for (resource, value) in [
            (libc::RLIMIT_AS, address),
            (libc::RLIMIT_CORE, 0),
            (libc::RLIMIT_FSIZE, 0),
            (libc::RLIMIT_NOFILE, 3),
        ] {
            let limit = libc::rlimit {
                rlim_cur: value,
                rlim_max: value,
            };
            if libc::setrlimit(resource, &limit) != 0 {
                return Err(failed("set resource limit"));
            }
        }
    }
    let filter = filter().map_err(|e| format!("build system call filter: {e}"))?;
    apply_filter_all_threads(&filter).map_err(|e| format!("apply system call filter: {e}"))
}

/// Allow list; anything else kills the process.
fn filter() -> Result<BpfProgram, seccompiler::BackendError> {
    let mut rules: BTreeMap<i64, Vec<SeccompRule>> = [
        libc::SYS_read,
        libc::SYS_write,
        libc::SYS_writev,
        libc::SYS_brk,
        libc::SYS_munmap,
        libc::SYS_mremap,
        libc::SYS_madvise,
        libc::SYS_futex,
        libc::SYS_rt_sigreturn,
        libc::SYS_rt_sigprocmask,
        libc::SYS_rt_sigaction,
        libc::SYS_sigaltstack,
        libc::SYS_clock_gettime,
        libc::SYS_gettimeofday,
        libc::SYS_getrandom,
        libc::SYS_sched_yield,
        libc::SYS_getpid,
        libc::SYS_gettid,
        libc::SYS_exit,
        libc::SYS_exit_group,
    ]
    .into_iter()
    .map(|syscall| (syscall, Vec::new()))
    .collect();

    let rule = |index, op, value| {
        let condition = SeccompCondition::new(index, SeccompCmpArgLen::Dword, op, value)?;
        SeccompRule::new(vec![condition])
    };
    // No executable memory.
    for syscall in [libc::SYS_mmap, libc::SYS_mprotect] {
        let no_exec = SeccompCmpOp::MaskedEq(libc::PROT_EXEC as u64);
        rules.insert(syscall, vec![rule(2, no_exec, 0)?]);
    }
    // abort() may signal this process only.
    let own = u64::from(std::process::id());
    for syscall in [libc::SYS_tkill, libc::SYS_tgkill] {
        rules.insert(syscall, vec![rule(0, SeccompCmpOp::Eq, own)?]);
    }

    SeccompFilter::new(
        rules,
        SeccompAction::KillProcess,
        SeccompAction::Allow,
        std::env::consts::ARCH.try_into()?,
    )?
    .try_into()
}
