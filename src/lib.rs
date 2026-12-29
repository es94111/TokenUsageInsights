//! Token 戰情室的後端：收集、儲存、計價與報表。
//!
//! 網頁伺服器與指令列（`main.rs`）以及原生桌面程式（`desktop/`）共用這個函式庫。
//! 桌面程式只應呼叫 [`reports`] 與標示為 `pub` 的服務，不經過 HTTP。

pub mod antigravity;
pub mod antigravity_metadata;
pub mod blob_export;
pub mod browser;
pub mod cli;
pub mod collect;
pub mod config;
pub mod copilot;
pub mod db;
pub mod grok;
pub mod handlers;
pub mod maintenance;
pub mod mcode;
pub mod muse;
pub mod omp;
pub mod paths;
pub mod pi;
pub mod prices;
pub mod pricing;
pub mod pricing_config;
pub mod reader;
pub mod reporting;
pub mod reports;
pub mod session_details;
pub mod session_files;
pub mod session_identity;
pub mod session_search;
pub mod statusline_command;
pub mod sync;
pub mod timeline;
pub mod updater;
pub mod vscode;

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
/// ISO date (YYYY-MM-DD) of the source commit, or empty when git metadata was unavailable.
pub const APP_BUILD_DATE: &str = env!("APP_BUILD_DATE");
