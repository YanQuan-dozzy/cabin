//! 「此电脑」的设备列不属于文件夹列。保留 Shell 顺序作为用户可以切回的默认排序。

use crate::sort::{NameOrder, SortDirection};
use std::cmp::Ordering;

/// 「此电脑」详细信息表中可用于排序的列。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThisPcSort {
    Default,
    Name,
    Type,
    Total,
    Free,
}

impl ThisPcSort {
    /// 右键菜单的顺序、持久化键和翻译键。
    pub const CHOICES: [(Self, &'static str, &'static str); 5] = [
        (Self::Default, "default", "默认"),
        (Self::Name, "name", "名称"),
        (Self::Type, "type", "类型"),
        (Self::Total, "total", "总共大小"),
        (Self::Free, "free", "可用空间"),
    ];
}

/// 设备视图独立记住排序和是否按类型分组，避免改变上个目录的偏好。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThisPcOrder {
    pub sort: ThisPcSort,
    pub direction: SortDirection,
    pub grouped: bool,
}

impl Default for ThisPcOrder {
    fn default() -> Self {
        Self { sort: ThisPcSort::Default, direction: SortDirection::Ascending, grouped: true }
    }
}

/// 与界面相同的名称和类型。容量使用未舍入的字节数，未知容量与零可用空间不同。
#[derive(Debug)]
pub struct ThisPcFields {
    pub name: String,
    pub kind: &'static str,
    pub total: Option<u64>,
    pub free: Option<u64>,
}

impl ThisPcOrder {
    pub(crate) fn encode(self) -> String {
        let key = ThisPcSort::CHOICES.iter().find(|row| row.0 == self.sort)
            .map_or("default", |row| row.1);
        format!("{key},{},{}", self.direction.key(), self.grouped)
    }

    pub(crate) fn decode(text: &str) -> Option<Self> {
        let (key, rest) = text.split_once(',')?;
        let (direction, grouped) = rest.split_once(',')?;
        Some(Self {
            sort: ThisPcSort::CHOICES.iter().find(|row| row.1 == key)?.0,
            direction: SortDirection::from_key(direction)?,
            grouped: grouped.parse().ok()?,
        })
    }

    /// 输入已按原始设备顺序排列。容量相同的项保持相对次序，未知容量在两个方向都排末尾。
    pub fn arrange<T>(self, rows: &mut [T], fields: impl Fn(&T) -> ThisPcFields, names: &dyn NameOrder) {
        let ascending = self.direction == SortDirection::Ascending;
        if self.sort == ThisPcSort::Default {
            if !ascending {
                rows.reverse();
            }
            return;
        }
        let capacity = |a: Option<u64>, b: Option<u64>| match (a, b) {
            (Some(a), Some(b)) => a.cmp(&b),
            _ if ascending => b.is_some().cmp(&a.is_some()),
            _ => a.is_some().cmp(&b.is_some()),
        };
        rows.sort_by(|a, b| {
            let (a, b) = (fields(a), fields(b));
            let order = match self.sort {
                ThisPcSort::Name => names.compare(&a.name, &b.name),
                ThisPcSort::Type => names.compare(a.kind, b.kind),
                ThisPcSort::Total => capacity(a.total, b.total),
                ThisPcSort::Free => capacity(a.free, b.free),
                ThisPcSort::Default => Ordering::Equal,
            };
            if ascending { order } else { order.reverse() }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Settings, sort::NaturalOrder};

    #[test]
    fn drive_order_preserves_shell_order_and_keeps_unknown_space_last() {
        let mut rows = [("Cloud", None), ("Disk10", Some(0)), ("Disk2", Some(3))];
        let fields = |row: &(&str, Option<u64>)| ThisPcFields {
            name: row.0.to_owned(), kind: "", total: None, free: row.1,
        };
        let mut order = ThisPcOrder::default();
        order.arrange(&mut rows, fields, &NaturalOrder);
        assert_eq!(rows[0].0, "Cloud");
        order.sort = ThisPcSort::Name;
        order.arrange(&mut rows, fields, &NaturalOrder);
        assert_eq!(rows[1].0, "Disk2");
        order.sort = ThisPcSort::Free;
        order.arrange(&mut rows, fields, &NaturalOrder);
        assert_eq!(rows.map(|row| row.1), [Some(0), Some(3), None]);
        order.direction = SortDirection::Descending;
        order.arrange(&mut rows, fields, &NaturalOrder);
        assert_eq!(rows.map(|row| row.1), [Some(3), Some(0), None]);
    }

    #[test]
    fn drive_order_round_trips_independently_of_folders() {
        let order = ThisPcOrder {
            sort: ThisPcSort::Total, direction: SortDirection::Descending, grouped: false,
        };
        let settings = Settings { this_pc_order: order, ..Settings::default() };
        let parsed = Settings::parse(&settings.serialize());
        assert_eq!(parsed.this_pc_order, order);
        assert_eq!(parsed.default_sort, Settings::default().default_sort);
        assert_eq!(Settings::parse("this_pc_order=bad").this_pc_order, ThisPcOrder::default());
    }
}
