//! 已保存的搜索与可重放的搜索历史共用一份查询模型。
use std::path::{Path, PathBuf};

/// 搜索范围。默认包括当前文件夹的子目录，主页可由调用方改为全部磁盘。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SearchScope {
    #[default]
    CurrentFolder,
    CurrentFolderOnly,
    AllDrives,
}

/// 已保存搜索的表达式、起始位置和文件夹显示选项。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedSearch {
    pub query: String,
    pub scope: SearchScope,
    pub root: Option<PathBuf>,
    pub show_folders: bool,
}

impl SavedSearch {
    /// 编码为单行，与旧版 saved-searches.txt 兼容。
    pub fn encode(&self) -> String {
        let scope = match self.scope {
            SearchScope::CurrentFolderOnly => "folder",
            SearchScope::CurrentFolder => "tree",
            SearchScope::AllDrives => "drives",
        };
        let root = self.root.as_deref().map(Path::to_string_lossy);
        format!(
            "{scope}\t{}\t{}\t{}",
            u8::from(self.show_folders),
            escape(root.as_deref().unwrap_or_default()),
            escape(&self.query)
        )
    }

    /// 解析一条搜索记录，跳过不认识的范围、标志和空查询。
    pub fn parse(line: &str) -> Option<Self> {
        let mut fields = line.splitn(4, '\t');
        let scope = match fields.next()? {
            "folder" => SearchScope::CurrentFolderOnly,
            "tree" => SearchScope::CurrentFolder,
            "drives" => SearchScope::AllDrives,
            _ => return None,
        };
        let show_folders = match fields.next()? {
            "0" => false,
            "1" => true,
            _ => return None,
        };
        let root = fields.next()?;
        let root = (!root.is_empty()).then(|| PathBuf::from(unescape(root)));
        let query = unescape(fields.next()?);
        (!query.trim().is_empty()).then_some(Self {
            query,
            scope,
            root,
            show_folders,
        })
    }
}

// 每条记录占一行，制表符分隔字段。百分号先转义、最后还原，能保留字面量如 "%09"。
/// 转义搜索记录的字段分隔符与换行。
pub fn escape(value: &str) -> String {
    value
        .replace('%', "%25")
        .replace('\t', "%09")
        .replace('\r', "%0D")
        .replace('\n', "%0A")
}

/// 还原已转义的搜索记录字段。
pub fn unescape(value: &str) -> String {
    value
        .replace("%09", "\t")
        .replace("%0D", "\r")
        .replace("%0A", "\n")
        .replace("%25", "%")
}
