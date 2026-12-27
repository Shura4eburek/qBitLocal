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
    #[error("invalid friend code")]
    FriendCodeInvalid,
    #[error("own friend code")]
    FriendCodeOwn,
    #[error("friend code already used or invalid")]
    FriendCodeUsed,
    #[error("friend code expired")]
    FriendCodeExpired,
    #[error("friend code revoked")]
    FriendCodeRevoked,
    #[error("a friend code was entered as a room ID")]
    FriendCodeInRoomField,
    #[error("a room ID was entered as a friend code")]
    RoomIdInFriendField,
    #[error("an invite was entered as a friend code")]
    InviteInFriendField,
    #[error("the user removed you from friends")]
    FriendRemoved,
    #[error("invalid friend key")]
    FriendInvalid,
    #[error("a friend code was entered as a share invite")]
    FriendCodeInInviteField,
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
            Self::FriendCodeInvalid => "FriendCodeInvalid",
            Self::FriendCodeOwn => "FriendCodeOwn",
            Self::FriendCodeUsed => "FriendCodeUsed",
            Self::FriendCodeExpired => "FriendCodeExpired",
            Self::FriendCodeRevoked => "FriendCodeRevoked",
            Self::FriendCodeInRoomField => "FriendCodeInRoomField",
            Self::RoomIdInFriendField => "RoomIdInFriendField",
            Self::InviteInFriendField => "InviteInFriendField",
            Self::FriendRemoved => "FriendRemoved",
            Self::FriendInvalid => "FriendInvalid",
            Self::FriendCodeInInviteField => "FriendCodeInInviteField",
        }
    }
}

impl From<anyhow::Error> for CoreError {
    fn from(e: anyhow::Error) -> Self {
        Self::Internal(format!("{e:#}"))
    }
}

pub type Result<T, E = CoreError> = std::result::Result<T, E>;
