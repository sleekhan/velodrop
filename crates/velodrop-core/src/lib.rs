//! VeloDrop core library.
//!
//! Modules:
//! - [`protocol`]  wire format for the TCP transfer protocol
//! - [`config`]    device configuration and on-disk locations (`~/.velodrop`)
//! - [`state`]     file-based IPC shared with the native GUIs (peers / pending / decisions)
//! - [`discovery`] mDNS (Bonjour) advertisement and browsing
//! - [`transfer`]  sending/receiving files over TCP

pub mod config;
pub mod discovery;
pub mod error;
pub mod protocol;
pub mod state;
pub mod transfer;

pub use error::Error;
