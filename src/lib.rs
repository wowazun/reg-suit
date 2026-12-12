//! Local comparison engine and Git snapshot selection for reg-suit.
//!
//! ```no_run
//! use std::path::Path;
//! use reg_suit::{compare, config::Core};
//!
//! let core = Core::parse(&serde_json::json!({"actualDir": "images"}))?;
//! let result = compare(Path::new("."), &core, false)?;
//! println!("{} images changed", result.failed_items.len());
//! # Ok::<(), anyhow::Error>(())
//! ```
mod compare;
pub mod config;
pub mod git;
mod pixels;
mod report;

pub use compare::{Comparison, run as compare};
