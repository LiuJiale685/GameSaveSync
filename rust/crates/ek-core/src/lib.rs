// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! ek-core：协议模型、确定性 JSON、路径规范化与仓库逻辑路径。
//! 最底层 crate，不依赖任何其他内部 crate。

pub mod commit_graph;
pub mod json;
pub mod local;
pub mod models;
pub mod path;
pub mod paths;
pub mod protocol;
pub mod time_util;
pub mod game_ids;

pub use models::*;
pub use protocol::{RepoIntegrityError, RepoSchemaError};
