//! Windows 功能区的附件操作，只打开系统撰写界面。

use cabin_core::id::EntryId;
use cabin_core::ports::{PortError, PortResult};

use crate::{fax, sendto};

/// 与功能区按钮对应的 Windows 附件目标。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Recipient {
    Email,
    Fax,
}

/// 当前 Windows 用户可以调用的附件处理程序。
#[derive(Clone, Copy, Debug, Default)]
pub struct RecipientAvailability {
    pub email: bool,
    pub fax: bool,
}

pub(crate) fn available() -> RecipientAvailability {
    RecipientAvailability { email: sendto::mail_available(), fax: fax::available() }
}

pub(crate) fn compose(recipient: Recipient, items: &[EntryId]) -> PortResult<()> {
    if items.is_empty() || items.iter().any(|id| !id.as_path().is_some_and(|path| path.is_file())) {
        return Err(PortError::Unsupported("邮件和传真附件需要已存在的文件"));
    }
    match recipient {
        Recipient::Email => {
            let target = sendto::mail_recipient().ok_or(PortError::Unsupported("系统邮件收件人"))?;
            sendto::drop_selection(&target, items)
        }
        Recipient::Fax => match items {
            [item] => fax::compose(item.as_path().ok_or(PortError::NotFound)?),
            _ => Err(PortError::Unsupported("系统传真一次接收一个附件")),
        },
    }
}
