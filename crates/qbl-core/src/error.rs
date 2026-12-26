//! Core error type. Codes mirror contracts/ipc.md.

#[derive(Debug, thiserror::Error)]
pub enum CoreError {
    #[error("invalid invite: {0}")]
    InvalidInvite(String),
    #[error("invalid key: {0}")]
    InvalidKey(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("not enough disk space: need {needed} bytes, available {available}")]
    DiskFull { needed: u64, available: u64 },
    #[error("room is full")]
    RoomFull,
    #[error("room not found or nobody online")]
    RoomNotFound,
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("network: {0}")]
    Network(String),
    #[error("internal: {0}")]
    Internal(String),
    #[error("cancelled")]
    Cancelled,
}

impl CoreError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidInvite(_) => "InvalidInvite",
            Self::InvalidKey(_) => "InvalidKey",
            Self::NotFound(_) => "NotFound",
            Self::DiskFull { .. } => "DiskFull",
            Self::RoomFull => "RoomFull",
            Self::RoomNotFound => "RoomNotFound",
            Self::Io(_) => "Io",
            Self::Network(_) => "Network",
            Self::Internal(_) => "Internal",
            Self::Cancelled => "Cancelled",
        }
    }
}

impl From<anyhow::Error> for CoreError {
    fn from(e: anyhow::Error) -> Self {
        Self::Internal(format!("{e:#}"))
    }
}

pub type Result<T, E = CoreError> = std::result::Result<T, E>;
