//! Domain model, journal and migration engine for pst2mailcow.

pub mod config;
pub mod domain;
pub mod engine;
pub mod error;
pub mod journal;
pub mod plan;
pub mod sogo;

pub use error::{Error, ErrorCode, Result};
