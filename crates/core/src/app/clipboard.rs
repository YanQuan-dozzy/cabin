use super::*;

impl AppCore {
    // —— 剪贴板 ——

    /// 记录一次「复制 / 剪切」。系统剪贴板由平台层写，这里只留语义副本。
    pub fn set_clipboard(&mut self, mode: ClipMode, items: Vec<EntryId>) {
        self.clipboard = ClipboardContent::new(mode, items);
    }

    pub fn clear_clipboard(&mut self) {
        self.clipboard = None;
    }

    pub fn clipboard_has_files(&self) -> bool {
        self.clipboard.is_some()
    }
}
