use crate::error::Result;
use nix::unistd::execvp;
#[cfg(target_os = "linux")]
use nix::unistd::sethostname;
use std::ffi::CString;
use std::path::Path;

/// Entry point for the child process running inside the container.
///
/// This function is called after the child is unblocked by the parent (after
/// uid_map/gid_map have been written and the child has been placed in its cgroup).
///
/// Steps:
/// 1. Set hostname
/// 2. Set up filesystem (bind-mount, pivot_root)
/// 3. execvp into the user's command
pub fn child_entry(hostname: &str, rootfs: &Path, command: &[String]) -> Result<()> {
    // 1. Set hostname in the new UTS namespace
    #[cfg(target_os = "linux")]
    {
        sethostname(hostname)?;
        tracing::debug!(hostname, "hostname set");
    }

    #[cfg(not(target_os = "linux"))]
    tracing::warn!(
        hostname,
        "skipping sethostname (would change real hostname — not in a UTS namespace)"
    );

    // 2. Set up the container filesystem
    crate::filesystem::setup_container_fs(rootfs)?;

    // 3. execvp the command
    let cmd = CString::new(command[0].as_str())
        .map_err(|e| crate::error::BoolDockError::Other(e.to_string()))?;
    let args: Vec<CString> = command
        .iter()
        .map(|a| CString::new(a.as_str()).unwrap())
        .collect();
    let args_ref: Vec<&std::ffi::CStr> = args.iter().map(|a| a.as_c_str()).collect();

    tracing::debug!(?command, "execvp");
    execvp(&cmd, &args_ref)?;

    // execvp never returns on success
    unreachable!()
}
