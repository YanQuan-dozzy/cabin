//! Win11 主页「筛选器」：按文件类别筛选最近使用的文件与收藏夹。
//!
//! 原生命令栏的下拉只有七项（所有文件类型 / Word / Excel / PowerPoint / 图像 / 视频 / PDF），
//! 判定全靠扩展名，不读文件内容也不查 Shell 关联；图片与视频沿用图库 / 预览窗格已有的
//! 扩展名表，三处对同一批文件的归类保持一致。

use std::path::Path;

use crate::entry::extension_of;
use crate::i18n::tr;
use crate::preview::MediaKind;

/// 主页文件表格的类型筛选。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HomeTypeFilter {
    #[default]
    All,
    Word,
    Excel,
    PowerPoint,
    Image,
    Video,
    Pdf,
}

const WORD_EXTENSIONS: &[&str] = &["doc", "docx", "docm", "dot", "dotm", "dotx", "rtf", "odt"];
const EXCEL_EXTENSIONS: &[&str] = &[
    "xls", "xlsx", "xlsm", "xlsb", "xlt", "xltm", "xltx", "ods",
];
const POWERPOINT_EXTENSIONS: &[&str] = &[
    "ppt", "pptx", "pptm", "pps", "ppsm", "ppsx", "pot", "potm", "potx", "odp",
];

impl HomeTypeFilter {
    /// 菜单顺序与原生 Win11 主页的筛选器下拉一致。
    pub const ALL: [Self; 7] = [
        Self::All,
        Self::Word,
        Self::Excel,
        Self::PowerPoint,
        Self::Image,
        Self::Video,
        Self::Pdf,
    ];

    /// 菜单行文案：中文原文即翻译键。
    pub fn label(self) -> &'static str {
        match self {
            Self::All => tr("所有文件类型"),
            Self::Word => "Word",
            Self::Excel => "Excel",
            Self::PowerPoint => "PowerPoint",
            Self::Image => tr("图像"),
            Self::Video => tr("视频"),
            Self::Pdf => "PDF",
        }
    }

    /// 该文件是否通过当前筛选。`All` 不挑类型（目录也算匹配）。
    pub fn matches(self, path: &Path) -> bool {
        if self == Self::All {
            return true;
        }
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            return false;
        };
        let Some(ext) = extension_of(name) else {
            return false;
        };
        let has = |list: &[&str]| list.iter().any(|candidate| ext == *candidate);
        match self {
            Self::All => true,
            Self::Word => has(WORD_EXTENSIONS),
            Self::Excel => has(EXCEL_EXTENSIONS),
            Self::PowerPoint => has(POWERPOINT_EXTENSIONS),
            Self::Image => crate::folder_kind::is_picture_name(name),
            Self::Video => MediaKind::for_name(name) == Some(MediaKind::Video),
            Self::Pdf => ext == "pdf",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_excel_and_powerpoint_accept_their_own_extensions() {
        for name in ["a.doc", "B.DOCX", "c.docm", "d.rtf"] {
            assert!(HomeTypeFilter::Word.matches(Path::new(name)), "{name}");
        }
        for name in ["a.xls", "B.XLSX", "c.xlsm", "d.ods"] {
            assert!(HomeTypeFilter::Excel.matches(Path::new(name)), "{name}");
        }
        for name in ["a.ppt", "B.PPTX", "c.ppsx"] {
            assert!(HomeTypeFilter::PowerPoint.matches(Path::new(name)), "{name}");
        }
        assert!(!HomeTypeFilter::Word.matches(Path::new("a.xlsx")));
        assert!(!HomeTypeFilter::Excel.matches(Path::new("a.csv")));
        assert!(!HomeTypeFilter::PowerPoint.matches(Path::new("a.docx")));
    }

    #[test]
    fn image_video_and_pdf_reuse_the_existing_extension_tables() {
        for name in ["photo.JPG", "shot.png", "raw.HEIC", "clip.bmp"] {
            assert!(HomeTypeFilter::Image.matches(Path::new(name)), "{name}");
        }
        for name in ["movie.mp4", "clip.MKV", "old.wmv"] {
            assert!(HomeTypeFilter::Video.matches(Path::new(name)), "{name}");
        }
        assert!(HomeTypeFilter::Pdf.matches(Path::new("paper.PDF")));
        assert!(!HomeTypeFilter::Pdf.matches(Path::new("paper.docx")));
        // 图片与视频互斥：视频文件不应被「图像」收走。
        assert!(!HomeTypeFilter::Image.matches(Path::new("movie.mp4")));
        assert!(!HomeTypeFilter::Video.matches(Path::new("photo.jpg")));
    }

    #[test]
    fn all_matches_folders_and_files_without_extensions() {
        assert!(HomeTypeFilter::All.matches(Path::new(r"C:\pics")));
        assert!(HomeTypeFilter::All.matches(Path::new("README")));
        assert!(!HomeTypeFilter::Image.matches(Path::new("README")));
        assert!(!HomeTypeFilter::Image.matches(Path::new(r"C:\pics")));
    }

    #[test]
    fn menu_order_follows_native_explorer() {
        assert_eq!(HomeTypeFilter::ALL[0], HomeTypeFilter::All);
        assert_eq!(HomeTypeFilter::ALL.len(), 7);
        assert_eq!(HomeTypeFilter::default(), HomeTypeFilter::All);
        assert_eq!(HomeTypeFilter::All.label(), "所有文件类型");
        assert_eq!(HomeTypeFilter::Image.label(), "图像");
        assert_eq!(HomeTypeFilter::Video.label(), "视频");
    }
}
