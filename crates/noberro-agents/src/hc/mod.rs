//! Client for herdr-core's JSON-RPC API, spoken over `hc connect` child processes.
//!
//! herdr-core answers the requests on one connection in order, so a slow call such as `terminal.wait` holds up
//! every call queued behind it. [`HcClient`] therefore keeps a small pool of `hc connect` children with one request
//! in flight on each: calls share an idle child when one is free and start another one when none is. Every request
//! carries its own id and its answer is matched by that id. A child that exits is replaced on the next call; after a
//! failure, starting a new child waits out a growing backoff, and calls in that window fail at once with
//! [`HcError::Unavailable`].

mod client;
mod conn;
mod error;
mod types;

pub use client::{HcClient, HcConfig, MAX_PUT_BYTES};
pub use error::HcError;
pub use types::{
  CoreInfo, Foreground, InterruptResult, Listing, MachineView, PutResult, ReadResult, SendResult, ServerStatus,
  StatusReport, TemplateInfo, Terminal, WaitResult,
};
