//! 文件区的视图和滚动容器。
use std::hash::{DefaultHasher, Hash, Hasher};

use cabin_ui_kit::resources::scrollbar_visibility;
use cabin_ui_kit::{CommandIcon, command_icon};

use super::super::item_info_tip::item_info_tip_view;
use super::super::*;

mod column_header;
mod gallery;
mod headers;
mod helpers;
mod icons;
mod list;
mod shortcuts;
mod status_bar;

pub(in crate::explorer) use headers::*;
pub(in crate::explorer) use helpers::*;
pub(in crate::explorer) use shortcuts::*;
