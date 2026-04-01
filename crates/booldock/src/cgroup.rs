use crate::error::Result;
use std::path::PathBuf;

#[cfg(target_os = "linux")]
const CGROUP_ROOT: &str = "/sys/fs/cgroup";

/// Manages a cgroup v2 directory for a single container.
pub struct CgroupManager {
    /// e.g. /sys/fs/cgroup/booldock/<container_id>
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    path: PathBuf,
}

impl CgroupManager {
    /// Create a new cgroup for the given container ID.
    pub fn new(container_id: &str) -> Self {
        #[cfg(target_os = "linux")]
        let path = PathBuf::from(CGROUP_ROOT)
            .join("booldock")
            .join(container_id);

        #[cfg(not(target_os = "linux"))]
        let path = PathBuf::from("/tmp/booldock-cgroup-stub").join(container_id);

        Self { path }
    }

    /// Create the cgroup directory on the filesystem.
    pub fn create(&self) -> Result<()> {
        #[cfg(target_os = "linux")]
        {
            std::fs::create_dir_all(&self.path)?;
            tracing::debug!(path = %self.path.display(), "cgroup created");
        }

        #[cfg(not(target_os = "linux"))]
        tracing::warn!("skipping cgroup creation (not on Linux)");

        Ok(())
    }

    /// Set memory.max (in bytes). Pass None to leave unlimited.
    pub fn set_memory_limit(&self, bytes: Option<u64>) -> Result<()> {
        if let Some(limit) = bytes {
            #[cfg(target_os = "linux")]
            {
                let mem_max = self.path.join("memory.max");
                std::fs::write(&mem_max, limit.to_string())?;
                tracing::debug!(limit, "cgroup memory.max set");
            }

            #[cfg(not(target_os = "linux"))]
            tracing::warn!(limit, "ignoring memory limit (cgroups not available on macOS)");
        }
        Ok(())
    }

    /// Set cpu.max as "quota period". Pass None to leave unlimited.
    /// `fraction` is 0.0–N where 1.0 = one full CPU core.
    pub fn set_cpu_limit(&self, fraction: Option<f64>) -> Result<()> {
        if let Some(frac) = fraction {
            #[cfg(target_os = "linux")]
            {
                let period: u64 = 100_000; // 100ms in microseconds
                let quota = (frac * period as f64) as u64;
                let value = format!("{quota} {period}");
                let cpu_max = self.path.join("cpu.max");
                std::fs::write(&cpu_max, &value)?;
                tracing::debug!(value, "cgroup cpu.max set");
            }

            #[cfg(not(target_os = "linux"))]
            tracing::warn!(frac, "ignoring CPU limit (cgroups not available on macOS)");
        }
        Ok(())
    }

    /// Add a process to this cgroup.
    pub fn add_pid(&self, pid: u32) -> Result<()> {
        #[cfg(target_os = "linux")]
        {
            let procs = self.path.join("cgroup.procs");
            std::fs::write(&procs, pid.to_string())?;
            tracing::debug!(pid, "added PID to cgroup");
        }

        #[cfg(not(target_os = "linux"))]
        tracing::warn!(pid, "skipping cgroup add_pid (not on Linux)");

        Ok(())
    }

    /// Remove/destroy the cgroup directory.
    pub fn destroy(&self) -> Result<()> {
        #[cfg(target_os = "linux")]
        {
            if self.path.exists() {
                // cgroup dirs can only be removed via rmdir when empty
                std::fs::remove_dir(&self.path).ok();
                tracing::debug!(path = %self.path.display(), "cgroup destroyed");
            }
            // Also try to remove the parent booldock dir if empty
            if let Some(parent) = self.path.parent() {
                std::fs::remove_dir(parent).ok();
            }
        }

        #[cfg(not(target_os = "linux"))]
        tracing::debug!("skipping cgroup destroy (not on Linux)");

        Ok(())
    }
}
