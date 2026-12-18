use std::fmt;
use std::path::PathBuf;
use std::rc::Rc;

use super::DragItem;

/// [cabin patch] 一次已确认的拖放手势。首项是指针抓住的条目，供宿主制作拖影。
pub struct DragPayload {
    pub items: Vec<DragItem>,
    pub source_folder: Option<PathBuf>,
}

/// [cabin patch] 在原生起拖的瞬间索取载荷，可同时消费尚未完成的单击手势。
#[derive(Clone)]
pub struct DragItems(Rc<dyn Fn() -> Option<DragPayload>>);

impl DragItems {
    pub fn new(take: impl Fn() -> Option<DragPayload> + 'static) -> Self {
        Self(Rc::new(take))
    }

    pub(crate) fn take(&self) -> Option<DragPayload> {
        (self.0)()
    }
}

impl fmt::Debug for DragItems {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_tuple("DragItems").finish()
    }
}

impl PartialEq for DragItems {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}
