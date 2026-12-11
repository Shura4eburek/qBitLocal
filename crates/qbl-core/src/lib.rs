//! qBitLocal core: P2P transfers and rooms on top of iroh.

pub mod download;
pub mod error;
pub mod events;
pub mod identity;
pub mod invite;
pub mod limits;
pub mod net;
pub mod settings;
pub mod share;
pub mod store;

pub use error::{CoreError, Result};
