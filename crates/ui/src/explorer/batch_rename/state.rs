use super::*;

impl BatchRenameState {
    pub(in crate::explorer) fn new(dir: PathBuf, items: Vec<BatchItem>, existing: Vec<String>) -> Self {
        let mut state = Self {
            dir,
            items,
            existing,
            destination_names: None,
            now: FileTime::from_system_time(SystemTime::now()),
            find: String::new(),
            replace: String::new(),
            match_case: false,
            regex: false,
            regex_error: None,
            action: BatchActionKind::Rename,
            destination: String::new(),
            extensions: String::new(),
            name_contains: String::new(),
            min_size_kb: String::new(),
            max_size_kb: String::new(),
            modified_days: String::new(),
            match_readonly: false,
            match_hidden: false,
            include_dirs: true,
            set_readonly: false,
            set_hidden: false,
            clear_readonly: false,
            clear_hidden: false,
            preview: BatchPreview::default(),
        };
        state.refresh();
        state
    }

    pub(in crate::explorer) fn rules(&self) -> BatchRules {
        let mut required = FileAttrs::default();
        if self.match_readonly {
            required = required | FileAttrs::READONLY;
        }
        if self.match_hidden {
            required = required | FileAttrs::HIDDEN;
        }
        BatchRules {
            extensions: self
                .extensions
                .split([',', ';', ' ', '\t'])
                .map(str::trim)
                .filter(|part| !part.is_empty())
                .map(str::to_string)
                .collect(),
            name_contains: Some(self.name_contains.trim().to_string()).filter(|text| !text.is_empty()),
            min_size: kilobytes(&self.min_size_kb),
            max_size: kilobytes(&self.max_size_kb),
            modified_within_days: self.modified_days.trim().parse().ok(),
            required_attrs: required,
            excluded_attrs: FileAttrs::default(),
            include_dirs: self.include_dirs,
        }
    }

    /// 当前的查找替换规则；`action` 与正则校验共用同一份拼装。
    pub(in crate::explorer) fn rename_rule(&self) -> FindReplace {
        FindReplace {
            find: self.find.clone(),
            replace: self.replace.clone(),
            match_case: self.match_case,
            regex: self.regex,
        }
    }

    pub(in crate::explorer) fn action(&self) -> BatchAction {
        match self.action {
            BatchActionKind::Rename => BatchAction::FindReplace(self.rename_rule()),
            BatchActionKind::Move => BatchAction::Move {
                destination: PathBuf::from(self.destination.trim()),
            },
            BatchActionKind::Attributes => {
                let mut set = FileAttrs::default();
                if self.set_readonly {
                    set = set | FileAttrs::READONLY;
                }
                if self.set_hidden {
                    set = set | FileAttrs::HIDDEN;
                }
                let mut clear = FileAttrs::default();
                if self.clear_readonly {
                    clear = clear | FileAttrs::READONLY;
                }
                if self.clear_hidden {
                    clear = clear | FileAttrs::HIDDEN;
                }
                BatchAction::Attributes { set, clear }
            }
        }
    }

    pub(in crate::explorer) fn destination_path(&self) -> Option<PathBuf> {
        let text = self.destination.trim();
        (!text.is_empty()).then(|| PathBuf::from(text))
    }

    /// 目标目录变了才重新枚举，预览刷新不重复读盘。
    pub(in crate::explorer) fn reload_destination(&mut self) {
        self.destination_names = self.destination_path().and_then(|path| read_names(&path));
    }

    pub(in crate::explorer) fn refresh(&mut self) {
        self.regex_error = if self.action == BatchActionKind::Rename && self.regex {
            self.rename_rule()
                .prepare()
                .err()
                .map(|error| tr(error.message()).to_string())
        } else {
            None
        };
        let destination = self.destination_path();
        let action = self.action();
        let rules = self.rules();
        let context = PreviewContext {
            dir: &self.dir,
            existing: &self.existing,
            destination: destination.as_deref(),
            destination_existing: self.destination_names.as_deref(),
            now: self.now,
        };
        self.preview = batch_rule::preview(&self.items, &action, &rules, &context);
    }

    pub(in crate::explorer) fn apply(&mut self, edit: BatchEdit) {
        match edit {
            BatchEdit::SelectRow { index, selected } => {
                self.preview.set_selected(index, selected);
                return;
            }
            BatchEdit::Find(text) => self.find = text,
            BatchEdit::Replace(text) => self.replace = text,
            BatchEdit::MatchCase(on) => self.match_case = on,
            BatchEdit::Regex(on) => self.regex = on,
            BatchEdit::Action(action) => {
                self.action = action;
                if action == BatchActionKind::Move && self.destination_names.is_none() {
                    self.reload_destination();
                }
            }
            BatchEdit::Destination(text) => {
                self.destination = text;
                self.reload_destination();
            }
            BatchEdit::Extensions(text) => self.extensions = text,
            BatchEdit::NameContains(text) => self.name_contains = text,
            BatchEdit::MinSize(text) => self.min_size_kb = text,
            BatchEdit::MaxSize(text) => self.max_size_kb = text,
            BatchEdit::ModifiedDays(text) => self.modified_days = text,
            BatchEdit::MatchReadonly(on) => self.match_readonly = on,
            BatchEdit::MatchHidden(on) => self.match_hidden = on,
            BatchEdit::IncludeDirs(on) => self.include_dirs = on,
            BatchEdit::SetReadonly(on) => self.set_readonly = on,
            BatchEdit::SetHidden(on) => self.set_hidden = on,
            BatchEdit::ClearReadonly(on) => self.clear_readonly = on,
            BatchEdit::ClearHidden(on) => self.clear_hidden = on,
        }
        self.refresh();
    }
}

pub(in crate::explorer) fn kilobytes(text: &str) -> Option<u64> {
    text.trim()
        .parse::<u64>()
        .ok()
        .map(|kb| kb.saturating_mul(1024))
}

pub(in crate::explorer) fn read_names(dir: &Path) -> Option<Vec<String>> {
    std::fs::read_dir(dir)
        .ok()
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .filter_map(|entry| entry.file_name().to_str().map(str::to_owned))
                .collect()
        })
}

