// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! ek-sync：核心引擎与 AppService 门面（P4）。
//! 组合 ek-storage / ek-snapshot / ek-data / ek-fs，提供与 .NET GameSaveSync.Sync 等价的语义。

pub mod app_service;
pub mod commit_manager;
pub mod conflict_resolver;
pub mod error;
pub mod mount_manager;
pub mod owner_swap_journal;
pub mod play_session_recorder;
pub mod process;
pub mod profile_switcher;
pub mod restore_manager;
pub mod single_instance;
pub mod sync_engine;

/// crate 版本信息。
pub fn crate_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
