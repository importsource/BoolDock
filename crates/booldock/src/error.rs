use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum BoolDockError {
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Nix errno: {0}")]
    Nix(#[from] nix::errno::Errno),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("rootfs not found: {0}")]
    RootfsNotFound(PathBuf),

    #[error("container not found: {0}")]
    ContainerNotFound(String),

    #[error("invalid memory limit: {0}")]
    InvalidMemoryLimit(String),

    #[error("invalid cpu limit: {0}")]
    InvalidCpuLimit(String),

    #[error("container already stopped: {0}")]
    AlreadyStopped(String),

    #[error("clone failed")]
    CloneFailed,

    #[error("{0}")]
    Other(String),
}

pub type Result<T> = std::result::Result<T, BoolDockError>;
