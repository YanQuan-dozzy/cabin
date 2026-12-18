//! # cabin-search
//!
//! 搜索的两块**纯逻辑**：
//!
//! - [`query`]：分词、通配、`regex:` 正则、打分（不碰磁盘，全部可单测）；
//! - [`regex`]：查询用的一个小型正则引擎（Thompson NFA，无第三方依赖）；
//! - [`walk`]：`std::fs` 递归遍历，带取消令牌、上限与分批回调（降级路径）。
//!
//! ## 为什么先做遍历、再谈 USN
//!
//! 设计文档 §7.5 要求 USN 索引，但读 journal 要卷句柄 + `SeManageVolumePrivilege`，
//! 普通权限拿不到；Everything 是用 SYSTEM 服务解决的。所以**降级路径是必需品而不是备选**：
//! 先把它做对，UI、查询语义、上限与取消都能被真实使用验证；USN 接上时只换 [`walk`]
//! 这一层的实现，[`Query`] 与 UI 不用改。
//!
//! ## 不用第三方 crate
//!
//! `jwalk` / `nucleo` 各能省几十行，但也会把构建时间与版本约束带进来；
//! 通配匹配与打分规则本身很短（见 `query.rs`），标准库足够。

pub mod index;
pub mod query;
pub use cabin_core::regex;
pub mod walk;

pub use index::{IndexedVolume, search_index, search_index_in};
pub use query::{Candidate, ContentPrefilter, Query, QueryError, QueryErrorKind};
pub use walk::{
    Hit, SearchOptions, SearchStats, refine_hits, score_entry, search_folder, search_roots,
    search_tree,
};
