//! 徐农分气阳 × 光相 · 植物版引擎 Rust 运行时（最小版）
//!
//! 分层：
//! - 纯函数内核：`preprocess` → `drivers` → `gxi` → `decide`（无时钟、无 IO，同输入同输出）
//! - 运行时层：`clock`（真实时钟 + chrony 质量）→ `audit`（哈希链事件表）→ `store`（SQLite）→ `render`（看板）

#![recursion_limit = "512"]

pub mod audit;
pub mod backup;
pub mod clock;
pub mod decide;
pub mod drivers;
pub mod exec_gate;
pub mod fetch;
pub mod gxi;
pub mod pipeline;
pub mod preprocess;
pub mod profile;
pub mod realtime;
pub mod render;
pub mod sha256;
pub mod songshu_rev;
pub mod specialize;
pub mod store;
pub mod util;
