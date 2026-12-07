#![allow(clippy::expect_used)]

pub use xkodr_protocol::error;

#[path = "suite/agent.rs"]
mod suite;
mod test_binary_dispatch;
