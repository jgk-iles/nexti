//! Nexti core: the one set of operations that the UI, the REST API, the MCP
//! server and ACP pairing all go through. Nothing a human can do is closed to
//! an agent, and the reverse.

pub mod calendar;
pub mod draft;
pub mod model;
pub mod occlusion;
pub mod ops;
pub mod optimizer;
pub mod render;
pub mod scheduler;
pub mod search;
pub mod study;
pub mod typing;

pub use model::*;
