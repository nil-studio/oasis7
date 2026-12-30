//! Strict zero-IO L0 domain primitives shared across Oasis7 layers.
//!
//! This crate intentionally contains pure value objects, checked arithmetic,
//! deterministic hashing, and canonical projection commitments only. It must
//! never depend on L1-L4 workspace crates, API/service facades, or runtime I/O.

#![warn(unreachable_pub)]

pub mod canonical_digest;
pub mod chain_resource_hash;
pub mod formal_projection;
pub mod geometry;
pub mod ledger;
pub mod rule_settlement;
pub mod world_entity;
pub mod world_geometry;
pub mod world_resource;

pub use geometry::GeoPos;
pub use ledger::MaterialLedgerId;
pub use world_entity::RobotBodySpec;
pub use world_geometry::ChunkCoord;
pub use world_resource::ResourceKind;
