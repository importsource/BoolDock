use crate::error::Result;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const BASE_DIR: &str = "/tmp/booldock/containers";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ContainerStatus {
    Creating,
    Running,
    Stopped,
}

impl std::fmt::Display for ContainerStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ContainerStatus::Creating => write!(f, "creating"),
            ContainerStatus::Running => write!(f, "running"),
            ContainerStatus::Stopped => write!(f, "stopped"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContainerState {
    pub id: String,
    pub status: ContainerStatus,
    pub pid: Option<u32>,
    pub command: Vec<String>,
    pub rootfs: String,
    pub hostname: String,
    pub created_at: String,
}

impl ContainerState {
    pub fn new(id: String, command: Vec<String>, rootfs: String, hostname: String) -> Self {
        Self {
            id,
            status: ContainerStatus::Creating,
            pid: None,
            command,
            rootfs,
            hostname,
            created_at: now_rfc3339(),
        }
    }

    /// Directory where this container's state is stored.
    pub fn container_dir(&self) -> PathBuf {
        PathBuf::from(BASE_DIR).join(&self.id)
    }

    /// Path to this container's state.json file.
    pub fn state_file(&self) -> PathBuf {
        self.container_dir().join("state.json")
    }

    /// Persist state to disk.
    pub fn save(&self) -> Result<()> {
        let dir = self.container_dir();
        std::fs::create_dir_all(&dir)?;
        let json = serde_json::to_string_pretty(self)?;
        std::fs::write(self.state_file(), json)?;
        Ok(())
    }

    /// Load state from a container ID.
    pub fn load(id: &str) -> Result<Self> {
        let path = PathBuf::from(BASE_DIR).join(id).join("state.json");
        if !path.exists() {
            return Err(crate::error::BoolDockError::ContainerNotFound(
                id.to_string(),
            ));
        }
        let data = std::fs::read_to_string(&path)?;
        let state: ContainerState = serde_json::from_str(&data)?;
        Ok(state)
    }

    /// List all containers.
    pub fn list_all() -> Result<Vec<ContainerState>> {
        let base = PathBuf::from(BASE_DIR);
        if !base.exists() {
            return Ok(Vec::new());
        }
        let mut containers = Vec::new();
        for entry in std::fs::read_dir(&base)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                let state_file = entry.path().join("state.json");
                if state_file.exists() {
                    let data = std::fs::read_to_string(&state_file)?;
                    if let Ok(state) = serde_json::from_str::<ContainerState>(&data) {
                        containers.push(state);
                    }
                }
            }
        }
        Ok(containers)
    }

    /// Remove the container directory from disk.
    pub fn remove(&self) -> Result<()> {
        let dir = self.container_dir();
        if dir.exists() {
            std::fs::remove_dir_all(&dir)?;
        }
        Ok(())
    }
}

/// Returns the base directory for all containers.
pub fn containers_base_dir() -> &'static Path {
    Path::new(BASE_DIR)
}

fn now_rfc3339() -> String {
    // Simple timestamp without pulling in chrono — uses seconds since epoch
    let dur = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    format!("{}", dur.as_secs())
}
