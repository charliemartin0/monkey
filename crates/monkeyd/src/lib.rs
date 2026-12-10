//! monkeyd: the daemon that holds projects, captains, threads and, later, the
//! model client.

pub mod api;
pub mod client;
pub mod http;
pub mod server;

pub use client::{Client, ClientError};
pub use server::{ServerError, serve};
