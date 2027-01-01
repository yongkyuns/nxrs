//! Publish bounded multipart media streams using a versioned A/V contract.
//!
//! The default `server` feature provides HTTP and MJPEG sessions. The
//! caller owns connection progress, submits completed frames, and checks
//! admission and session outcomes. Retention and partial writes are bounded.
//! The [`wire`] module describes framing and metadata independently of
//! native camera ownership.
#![cfg_attr(not(feature = "server"), no_std)]
#![forbid(unsafe_code)]

pub mod wire;

#[cfg(feature = "server")]
mod runtime;
#[cfg(feature = "server")]
pub use runtime::{
    CompletedFrame, Failure, HttpSession, Metadata, MjpegSession, OfferResult, Options,
    PollProgress, Progress, RejectReason, Server, ServerStats, SessionError, SessionStats,
    MAX_METADATA_BYTES,
};
