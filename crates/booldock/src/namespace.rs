#[cfg(target_os = "linux")]
use nix::sched::CloneFlags;

use crate::error::{BoolDockError, Result};
use nix::unistd::Pid;

/// Returns the clone flags for all 6 namespace types.
#[cfg(target_os = "linux")]
pub fn container_clone_flags() -> CloneFlags {
    CloneFlags::CLONE_NEWPID
        | CloneFlags::CLONE_NEWNS
        | CloneFlags::CLONE_NEWUTS
        | CloneFlags::CLONE_NEWIPC
        | CloneFlags::CLONE_NEWNET
        | CloneFlags::CLONE_NEWUSER
}

/// Clone a child process into new namespaces.
///
/// Uses nix's `clone` wrapper. The child will execute `child_fn`.
/// Returns the child PID to the parent.
#[cfg(target_os = "linux")]
pub fn clone_child(child_fn: impl FnMut() -> isize) -> Result<Pid> {
    const STACK_SIZE: usize = 2 * 1024 * 1024;
    let mut stack = vec![0u8; STACK_SIZE];

    let flags = container_clone_flags();

    let pid = unsafe {
        nix::sched::clone(
            Box::new(child_fn),
            &mut stack,
            flags,
            Some(nix::sys::signal::Signal::SIGCHLD as i32),
        )
    }
    .map_err(|_| BoolDockError::CloneFailed)?;

    Ok(pid)
}

#[cfg(not(target_os = "linux"))]
pub fn clone_child(mut child_fn: impl FnMut() -> isize) -> Result<Pid> {
    use nix::unistd::ForkResult;

    tracing::warn!("using fork() without namespace isolation (not on Linux)");

    match unsafe { nix::unistd::fork() }.map_err(|_| BoolDockError::CloneFailed)? {
        ForkResult::Parent { child } => Ok(child),
        ForkResult::Child => {
            let code = child_fn();
            std::process::exit(code as i32);
        }
    }
}

/// Write UID and GID mappings for the child process so that the current user
/// is mapped to root (UID 0) inside the user namespace.
#[cfg(target_os = "linux")]
pub fn setup_user_namespace(child_pid: Pid) -> Result<()> {
    let pid = child_pid.as_raw();
    let uid = nix::unistd::getuid().as_raw();
    let gid = nix::unistd::getgid().as_raw();

    // Must write "deny" to setgroups before writing gid_map (kernel requirement)
    let setgroups_path = format!("/proc/{pid}/setgroups");
    std::fs::write(&setgroups_path, "deny")?;

    // Map host UID -> container UID 0
    let uid_map = format!("0 {uid} 1\n");
    let uid_map_path = format!("/proc/{pid}/uid_map");
    std::fs::write(&uid_map_path, &uid_map)?;

    // Map host GID -> container GID 0
    let gid_map = format!("0 {gid} 1\n");
    let gid_map_path = format!("/proc/{pid}/gid_map");
    std::fs::write(&gid_map_path, &gid_map)?;

    tracing::debug!(
        child_pid = pid,
        host_uid = uid,
        host_gid = gid,
        "user namespace mappings written"
    );

    Ok(())
}

#[cfg(not(target_os = "linux"))]
pub fn setup_user_namespace(child_pid: Pid) -> Result<()> {
    tracing::warn!(
        child_pid = child_pid.as_raw(),
        "skipping UID/GID mapping (not on Linux, no user namespace)"
    );
    Ok(())
}
