//! 「映射网络驱动器」的表单模型与校验。
//!
//! 平台层只负责执行（`shell-win/netdrive.rs`：`WNetAddConnection2W` /
//! `WNetCancelConnection2W`），这里放的全是能单测的纯逻辑：
//!
//! - 目标路径必须是 UNC（`\\server\share`），盘符映射到本地路径没有意义；
//! - 盘符可以是「自动」（让系统挑一个空闲字母）或用户指定的一个；
//! - 用户名 / 密码留空表示用当前登录身份（原生同款）。
//!
//! 为什么不直接调用 `WNetUseConnectionW` 让它自己挑盘符：它的错误码不区分
//! 「没有空闲盘符」和「口令错误」，自绘对话框里给不出有用的提示。

/// 用户填的一张表单。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MapDriveDraft {
    /// `None` = 自动挑一个空闲盘符。
    pub drive: Option<char>,
    /// `\\server\share` 或 `\\server\share\子目录`。
    pub remote: String,
    /// 留空 = 用当前 Windows 身份。
    pub user: String,
    pub password: String,
    /// 「登录时重新连接」：写进用户配置文件（`CONNECT_UPDATE_PROFILE`）。
    pub persistent: bool,
}

impl MapDriveDraft {
    /// 出厂默认：自动盘符 + 登录时重连（原生的默认勾选）。
    pub fn new() -> Self {
        Self {
            drive: None,
            remote: String::new(),
            user: String::new(),
            password: String::new(),
            persistent: true,
        }
    }

    /// 解析用户填的盘符输入框：空 = 自动，`Z` / `Z:` 都接受。
    ///
    /// 只在对话框里用：输入框是自由文本，用户可能填 `Z://` 或 `zz`。
    pub fn parse_drive(text: &str) -> Result<Option<char>, String> {
        let text = text.trim().trim_end_matches([':', '\\', '/']);
        if text.is_empty() {
            return Ok(None);
        }
        let mut chars = text.chars();
        let Some(letter) = chars.next() else {
            return Ok(None);
        };
        if chars.next().is_some() {
            return Err("盘符只能是一个字母（例如 Z:），留空表示自动".to_string());
        }
        let letter = letter.to_ascii_uppercase();
        if !letter.is_ascii_alphabetic() {
            return Err("盘符必须是英文字母".to_string());
        }
        // A / B 是软驱保留位：系统允许，但映射上去在资源管理器里也是灰的。
        if letter <= 'B' {
            return Err(format!("{letter}: 是软驱保留位，请选 D: 之后的字母"));
        }
        Ok(Some(letter))
    }

    /// 校验并折算成执行请求。错误文案直接显示在对话框里，所以要求是人话。
    pub fn request(&self) -> Result<MapRequest, String> {
        let remote = self.remote.trim();
        if remote.is_empty() {
            return Err("请填写网络位置，例如 \\\\server\\share".to_string());
        }
        if !is_unc(remote) {
            return Err("网络位置要以 \\\\ 开头，格式是 \\\\服务器\\共享名".to_string());
        }
        let user = self.user.trim();
        if user.is_empty() && !self.password.is_empty() {
            // 有口令没用户名：`WNetAddConnection2W` 会当成匿名连接，报一个看不懂的错。
            return Err("填写了密码就必须填写用户名".to_string());
        }
        Ok(MapRequest {
            remote: remote.to_string(),
            drive: self.drive,
            user: (!user.is_empty()).then(|| user.to_string()),
            password: (!self.password.is_empty()).then(|| self.password.clone()),
            persistent: self.persistent,
        })
    }
}

/// 折算后交给平台层的请求（已经校验过）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MapRequest {
    pub remote: String,
    /// `None` = 自动。
    pub drive: Option<char>,
    pub user: Option<String>,
    pub password: Option<String>,
    pub persistent: bool,
}

/// `\\server\share` 形状检查。
///
/// 只看形状不看可达性：网络通不通要等 `WNetAddConnection2W` 才知道，
/// 这里挡的是「填了个 `C:\` 或 `server\share`」这类一眼错的输入。
pub fn is_unc(path: &str) -> bool {
    let Some(rest) = path.strip_prefix(r"\\") else {
        // `//server/share` 也接受：用户在地址栏里习惯正斜杠。
        let Some(rest) = path.strip_prefix("//") else {
            return false;
        };
        return split_server_share(rest).is_some();
    };
    split_server_share(rest).is_some()
}

fn split_server_share(rest: &str) -> Option<(&str, &str)> {
    let mut parts = rest.splitn(2, ['\\', '/']);
    let server = parts.next()?;
    let share = parts.next().unwrap_or_default();
    // 共享名后面还可能跟子目录，取第一段。
    let share = share.split(['\\', '/']).next().unwrap_or_default();
    if server.is_empty() || share.is_empty() {
        return None;
    }
    // 盘符 / 非法字符：`:` 在 UNC 里不合法，`*?<>|"` 同理。
    let bad = |text: &str| text.contains([':', '*', '?', '<', '>', '|', '"']);
    (!bad(server) && !bad(share)).then_some((server, share))
}

/// 盘符的显示形式：`Z:`。
pub fn drive_label(drive: char) -> String {
    format!("{}:", drive.to_ascii_uppercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unc_paths_are_recognised() {
        assert!(is_unc(r"\\server\share"));
        assert!(is_unc(r"\\server\share\sub\dir"));
        assert!(is_unc("//server/share"));
        assert!(is_unc(r"\\10.0.0.1\data"));
    }

    #[test]
    fn non_unc_paths_are_rejected() {
        assert!(!is_unc(""), "空");
        assert!(!is_unc(r"C:\Users"), "本地路径");
        assert!(!is_unc(r"\\server"), "只有服务器");
        assert!(!is_unc(r"\\server\"), "共享名为空");
        assert!(!is_unc(r"\\\share"), "服务器为空");
        assert!(!is_unc(r"\\ser:ver\share"), "UNC 里不能有冒号");
    }

    #[test]
    fn empty_form_reports_the_expected_format() {
        let error = MapDriveDraft::new().request().expect_err("空表单不能通过");
        assert!(error.contains(r"\\server\share"), "{error}");
    }

    #[test]
    fn password_without_user_is_rejected() {
        let draft = MapDriveDraft {
            remote: r"\\server\share".to_string(),
            password: "secret".to_string(),
            ..MapDriveDraft::new()
        };
        assert!(draft.request().is_err(), "有密码没用户名");
    }

    #[test]
    fn request_trims_and_keeps_optional_fields_empty() {
        let draft = MapDriveDraft {
            remote: "  \\\\server\\share  ".to_string(),
            drive: Some('z'),
            user: "  ".to_string(),
            ..MapDriveDraft::new()
        };
        let request = draft.request().expect("合法表单");
        assert_eq!(request.remote, r"\\server\share");
        assert_eq!(request.drive, Some('z'));
        assert_eq!(request.user, None);
        assert_eq!(request.password, None);
        assert!(request.persistent, "默认勾选「登录时重新连接」");
    }

    #[test]
    fn drive_input_accepts_letter_or_empty() {
        assert_eq!(MapDriveDraft::parse_drive(""), Ok(None));
        assert_eq!(MapDriveDraft::parse_drive("   "), Ok(None));
        assert_eq!(MapDriveDraft::parse_drive("z"), Ok(Some('Z')));
        assert_eq!(MapDriveDraft::parse_drive("Z:"), Ok(Some('Z')));
        assert_eq!(MapDriveDraft::parse_drive("Y:////"), Ok(Some('Y')));

        assert!(MapDriveDraft::parse_drive("ZZ").is_err(), "两个字母");
        assert!(MapDriveDraft::parse_drive("1").is_err(), "不是字母");
        assert!(MapDriveDraft::parse_drive("A:").is_err(), "软驱保留位");
    }

    #[test]
    fn drive_labels_are_uppercased() {
        assert_eq!(drive_label('z'), "Z:");
        assert_eq!(drive_label('C'), "C:");
    }
}
