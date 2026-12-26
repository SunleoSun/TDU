//! Higher-level TDU asset assembly.
//!
//! Keep binary parsing in tdu-formats. This crate owns semantic asset
//! relationships and deterministic material/texture generation shared by the
//! viewer, future asset host and runtime integration.

pub mod procedural;
pub mod road_evidence;
pub mod terrain;
pub mod world;
pub mod world_scene;

pub use tdu_formats;
