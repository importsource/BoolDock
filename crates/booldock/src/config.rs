use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct ContainerConfig {
    /// Path to the rootfs directory (e.g., ./alpine-miniroot)
    pub rootfs: PathBuf,
    /// Command to execute inside the container
    pub command: Vec<String>,
    /// Hostname for the container's UTS namespace
    pub hostname: String,
    /// Memory limit in bytes, None means unlimited
    pub memory_limit: Option<u64>,
    /// CPU limit as a fraction (e.g., 0.5 = half a core), None means unlimited
    pub cpu_limit: Option<f64>,
}

impl ContainerConfig {
    pub fn new(rootfs: PathBuf, command: Vec<String>) -> Self {
        Self {
            rootfs,
            command,
            hostname: "booldock".to_string(),
            memory_limit: None,
            cpu_limit: None,
        }
    }
}
