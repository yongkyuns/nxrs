//! Publish typed telemetry through a caller-owned byte stream.
//!
//! The [`publication`] module offers latest-value delivery with one in-flight
//! frame and one waiting sample. The [`logs`] module supplies bounded log
//! framing. The `collector-tls` feature adds TLS delivery, while
//! `queued-logs` and `persistent-logs` enable optional log retention paths.
//!
//! Capabilities own message schemas. The application selects sources,
//! scheduling, transport and retention, and handles transport recovery.
#![forbid(unsafe_code)]

pub mod collector;
pub mod logs;
pub mod publication;

pub mod maintenance;
