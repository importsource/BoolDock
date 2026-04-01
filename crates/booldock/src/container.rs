use crate::cgroup::CgroupManager;
use crate::config::ContainerConfig;
use crate::error::{BoolDockError, Result};
use crate::id::generate_container_id;
use crate::namespace;
use crate::process;
use crate::state::{ContainerState, ContainerStatus};
use nix::sys::signal::{kill, Signal};
use nix::sys::wait::{waitpid, WaitStatus};
use nix::unistd::Pid;
use std::os::fd::AsRawFd;

/// Create and run a container. Returns the container ID.
///
/// This is the main orchestration function that follows the parent/child flow:
/// parent creates state, sets up cgroup, clones child with namespaces,
/// writes uid/gid maps, signals child to proceed, then waits.
pub fn create_and_run(config: &ContainerConfig) -> Result<String> {
    #[cfg(not(target_os = "linux"))]
    tracing::warn!(
        "running in degraded mode (macOS): no namespace isolation, no cgroups, no UID remapping"
    );

    // Validate rootfs exists
    if !config.rootfs.exists() {
        return Err(BoolDockError::RootfsNotFound(config.rootfs.clone()));
    }

    // 1. Generate container ID
    let id = generate_container_id();
    tracing::info!(id = %id, "creating container");

    // 2. Create state file (Creating)
    let rootfs_str = config.rootfs.canonicalize()?.to_string_lossy().to_string();
    let mut state = ContainerState::new(
        id.clone(),
        config.command.clone(),
        rootfs_str,
        config.hostname.clone(),
    );
    state.save()?;

    // 3. Set up cgroup
    let cgroup = CgroupManager::new(&id);
    cgroup.create()?;
    cgroup.set_memory_limit(config.memory_limit)?;
    cgroup.set_cpu_limit(config.cpu_limit)?;

    // 4. Create sync pipe
    let (read_fd, write_fd) = nix::unistd::pipe()?;
    let read_raw = read_fd.as_raw_fd();
    let write_raw = write_fd.as_raw_fd();

    // 5. Clone child into new namespaces
    let child_hostname = config.hostname.clone();
    let child_rootfs = config.rootfs.canonicalize()?;
    let child_command = config.command.clone();

    let child_pid = namespace::clone_child(move || {
        // Child: close write end, block on read end until parent signals
        nix::unistd::close(write_raw).ok();

        // Block until parent writes a byte (signals uid_map is ready)
        let mut buf = [0u8; 1];
        if nix::unistd::read(read_raw, &mut buf).is_err() {
            eprintln!("booldock: failed to read sync pipe");
            return -1;
        }
        nix::unistd::close(read_raw).ok();

        // Now proceed with container setup
        match process::child_entry(&child_hostname, &child_rootfs, &child_command) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("booldock: child error: {e}");
                -1
            }
        }
    })?;

    // Parent: close read end
    drop(read_fd);

    // 6. Write uid_map/gid_map for the child
    namespace::setup_user_namespace(child_pid)?;

    // 7. Add child PID to cgroup
    cgroup.add_pid(child_pid.as_raw() as u32)?;

    // 8. Signal child to proceed
    nix::unistd::write(&write_fd, &[0u8])?;
    drop(write_fd);

    // 9. Update state to Running
    state.status = ContainerStatus::Running;
    state.pid = Some(child_pid.as_raw() as u32);
    state.save()?;

    tracing::info!(id = %id, pid = child_pid.as_raw(), "container running");

    // 10. Wait for child to exit
    match waitpid(child_pid, None) {
        Ok(WaitStatus::Exited(_, code)) => {
            tracing::info!(id = %id, exit_code = code, "container exited");
        }
        Ok(status) => {
            tracing::info!(id = %id, ?status, "container finished");
        }
        Err(e) => {
            tracing::warn!(id = %id, error = %e, "waitpid error");
        }
    }

    // 11. Update state to Stopped and cleanup cgroup
    state.status = ContainerStatus::Stopped;
    state.pid = None;
    state.save()?;
    cgroup.destroy()?;

    Ok(id)
}

/// Stop a running container by sending SIGKILL.
pub fn stop(container_id: &str) -> Result<()> {
    let mut state = ContainerState::load(container_id)?;

    match state.status {
        ContainerStatus::Stopped => {
            return Err(BoolDockError::AlreadyStopped(container_id.to_string()));
        }
        ContainerStatus::Running => {
            if let Some(pid) = state.pid {
                tracing::info!(id = %container_id, pid, "stopping container");
                kill(Pid::from_raw(pid as i32), Signal::SIGKILL).ok();
            }
            state.status = ContainerStatus::Stopped;
            state.pid = None;
            state.save()?;

            // Clean up cgroup
            let cgroup = CgroupManager::new(container_id);
            cgroup.destroy()?;
        }
        ContainerStatus::Creating => {
            state.status = ContainerStatus::Stopped;
            state.save()?;
        }
    }

    Ok(())
}

/// List all containers and their states.
pub fn list_all() -> Result<Vec<ContainerState>> {
    ContainerState::list_all()
}

/// Remove a stopped container's state directory.
pub fn remove(container_id: &str) -> Result<()> {
    let state = ContainerState::load(container_id)?;
    state.remove()
}
