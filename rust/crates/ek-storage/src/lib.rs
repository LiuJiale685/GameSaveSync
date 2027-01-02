// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! ek-storage：RepositoryStore trait、本地文件夹适配器与仓库元数据读写。

pub mod folder_store;
pub mod migrate;
pub mod store;
pub use folder_store::FolderRepositoryStore;
pub use migrate::{migrate_v1_repo, MigrateReport};
pub use store::{RepoFileService, RepositoryStore, StoreError};
