// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! ek-snapshot：ObjectStore（内容寻址去重）+ SnapshotBuilder（稳定性检查）。

pub mod builder;
pub mod object_store;

pub use builder::{SnapshotBuilder, SnapshotOptions, SnapshotResult};
pub use object_store::{ObjectStore, ObjectVerifyResult, SnapshotError};
