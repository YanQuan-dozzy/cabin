//! 多窗口会话存储。
//!
//! ## 规则
//!
//! 每个窗口有一个槽位，只写自己那一份快照；所有窗口的快照合成一个
//! `%LOCALAPPDATA%\Cabin\session.txt`（v2 格式，见 `cabin_core::session::SessionBook`）。
//! 主实例共用一份；`--new-window` 起的二次进程写 `session-<pid>.txt`。
//!
//! - **窗口关闭**：还有别的窗口开着就删掉自己的条目；关的是最后一个就保留条目。
//!   这样下次启动恢复的是"你最后关掉的那个窗口"，而不是"最后一个导航过的窗口"。
//! - **进程被杀 / 崩溃**：关闭回调没机会跑，文件里保留所有窗口 → 下次启动全部恢复
//!   （每个条目开一个窗口）。
//! - **启动时指定目录 / 关掉恢复标签**：旧文件直接丢弃，避免复活过期会话。
//!
//! Reactor 销毁窗口组件时释放槽位。没能创建窗口的组件要丢弃槽位，避免恢复出未显示的窗口。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, OnceLock};

use cabin_core::session::{Session, SessionBook, session_file_name, session_file_pid};

/// 本进程写哪一份会话文件。
///
/// 主实例用 `session.txt`（进程内多窗口本来就按槽位合并，单实例正常场景仍共用一份）；
/// `--new-window` 起的二次进程用 `session-<pid>.txt`，两个进程不再整份互相覆盖。
static FILE_NAME: OnceLock<String> = OnceLock::new();

/// 选定本进程的会话文件名。必须在第一个窗口认领槽位之前调用。
///
/// 重复调用保留第一次的结果：一个进程的文件名一旦参与过读写，就不该中途换。
pub fn scope_to_process(primary: bool) {
    let _ = FILE_NAME.set(session_file_name(primary, std::process::id()));
}

fn file_name() -> &'static str {
    FILE_NAME.get().map_or("session.txt", String::as_str)
}

fn session_path() -> Option<PathBuf> {
    crate::config::config_file(file_name())
}

/// 残留的二次进程会话文件（`session-<pid>.txt`），按文件名排序。
///
/// 只收"进程已经不在"的文件：还活着的二次进程会继续写自己那份，抢来合并会让它
/// 退出时再写一遍，下次启动恢复出重复窗口。
/// 排序让合并顺序可重复，避免同一批文件每次恢复出不同顺序。
fn sibling_session_files() -> Vec<PathBuf> {
    let Some(dir) = crate::config::config_dir() else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok())
        .filter(|entry| {
            entry.file_name().to_str().is_some_and(|name| {
                session_file_pid(name)
                    .is_some_and(|pid| !cabin_shell_win::process_is_running(pid))
            })
        })
        .map(|entry| entry.path())
        .collect();
    paths.sort();
    paths
}

/// 一个进程内的窗口簿记。
#[derive(Debug)]
struct BookState {
    /// 槽位 → 该窗口最后一次写下的标签。
    entries: BTreeMap<u32, Session>,
    /// 下一个可用槽位（从 1 开始）。
    next_slot: u32,
    /// 进程内还活着的窗口数。
    live: usize,
}

impl Default for BookState {
    fn default() -> Self {
        Self {
            entries: BTreeMap::new(),
            next_slot: 1,
            live: 0,
        }
    }
}

impl BookState {
    /// 分配一个槽位并把窗口计入存活数。
    fn claim(&mut self) -> u32 {
        let slot = self.next_slot;
        self.next_slot = self.next_slot.saturating_add(1);
        self.live += 1;
        slot
    }

    /// 窗口关闭。返回 `true` 表示这是最后一个窗口（条目要留给下次启动）。
    fn close(&mut self, slot: u32) -> bool {
        self.live = self.live.saturating_sub(1);
        if self.live == 0 {
            true
        } else {
            self.entries.remove(&slot);
            false
        }
    }
}

static STATE: LazyLock<Mutex<BookState>> = LazyLock::new(|| Mutex::new(BookState::default()));

/// 第一个窗口的认领结果。
#[derive(Debug)]
pub struct Claimed {
    /// 本窗口的槽位。
    pub slot: u32,
    /// 上次留下的窗口会话（按创建顺序）。第一个给本窗口，其余可以各开一个窗口。
    pub sessions: Vec<Session>,
}

/// 认领一个窗口槽位。
///
/// `restore` 为 `true` 时读取上次的文件；否则把旧文件丢掉，从空簿记开始。
/// 只有进程里的第一个窗口会拿到 `sessions`（后续窗口都为空）。
pub fn claim(restore: bool) -> Claimed {
    let mut state = STATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let first = state.live == 0;
    let sessions = if first {
        if restore {
            load().windows
        } else {
            remove_file();
            Vec::new()
        }
    } else {
        Vec::new()
    };
    let slot = state.claim();
    Claimed { slot, sessions }
}

/// 更新某个窗口的会话快照，并立刻落盘。
pub fn persist(slot: u32, session: Session) {
    remember(slot, session);
    flush();
}

/// 当前标签组的视图或排序改变时，保存这部分会话。导航和切标签各有自己的保存入口。
pub fn persist_tab_views(slot: u32, current: Session) {
    let mut state = STATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some(session) = state.entries.get_mut(&slot) else {
        return;
    };
    if session.same_locations(&current)
        && session.active == current.active
        && session.views != current.views
    {
        session.views = current.views;
        write(&state);
    }
}

/// 只把快照存进内存，不落盘。
///
/// 导航是高频动作（双击进目录、前进后退、地址栏跳转），每次都写 `session.txt` 就是每条
/// 路径一次建目录 + 写 + rename。先攒在内存里，由调用方按节拍调 [`flush`]。
///
/// 关窗口走的是 [`window_closed`]，它读的也是内存——所以"最后一次导航"不会丢。
pub fn remember(slot: u32, session: Session) {
    let mut state = STATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    state.entries.insert(slot, session);
}

/// 把内存里的簿记落盘。
pub fn flush() {
    let state = STATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    write(&state);
}

/// 窗口已销毁：更新存活数，并决定是否保留它的会话。
pub fn window_closed(slot: u32) {
    let mut state = STATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let _last = state.close(slot);
    write(&state);
}

/// 丢弃未创建成功的窗口已认领的会话槽位。
pub fn abandon(slot: u32) {
    let mut state = STATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let _ = state.close(slot);
    state.entries.remove(&slot);
    if state.live != 0 {
        write(&state);
    }
}

fn write(state: &BookState) {
    let book = SessionBook::new(state.entries.values().cloned().collect());
    let Some(path) = session_path() else {
        return;
    };
    // 原子写：会话文件解析失败会丢掉所有窗口的标签，不能让崩溃留下半份。
    if let Err(error) = crate::config::write_atomic(&path, book.serialize().as_bytes()) {
        tracing::warn!(%error, path = %path.display(), "写入会话失败");
    }
}

fn load() -> SessionBook {
    let primary = file_name() == "session.txt";
    let mut books = Vec::new();
    if let Some(path) = session_path() {
        if let Some(book) = read_book(&path) {
            books.push(book);
        }
    }
    if primary {
        // 主进程把二次进程留下的会话并进来，读成功就删掉，避免下次重复恢复。
        for path in sibling_session_files() {
            let Some(book) = read_book(&path) else {
                continue;
            };
            books.push(book);
            let _ = std::fs::remove_file(&path);
        }
    }
    SessionBook::merge(books)
}

/// 读一份会话文件。文件不存在、读失败、内容损坏都按"没有这份"处理：
/// 恢复是锦上添花，不能因为一份坏文件让窗口起不来。
fn read_book(path: &Path) -> Option<SessionBook> {
    match std::fs::read_to_string(path) {
        Ok(text) => Some(SessionBook::parse(&text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            tracing::warn!(%error, path = %path.display(), "读取会话失败，跳过这份文件");
            None
        }
    }
}

fn remove_file() {
    if let Some(path) = session_path() {
        let _ = std::fs::remove_file(path);
    }
    // 主进程丢弃会话时一并清掉二次进程的残留，避免下次又恢复出旧窗口。
    if file_name() == "session.txt" {
        for path in sibling_session_files() {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(path: &str) -> Session {
        Session::new(vec![std::path::PathBuf::from(path)], 0)
    }

    #[test]
    fn slots_are_unique_and_monotonic() {
        let mut state = BookState::default();
        assert_eq!(state.claim(), 1);
        assert_eq!(state.claim(), 2);
        assert_eq!(state.claim(), 3);
        assert_eq!(state.live, 3);
    }

    #[test]
    fn closing_a_window_removes_its_entry_but_the_last_one_is_kept() {
        let mut state = BookState::default();
        let first = state.claim();
        let second = state.claim();
        state.entries.insert(first, session("C:/a"));
        state.entries.insert(second, session("C:/b"));

        // 先关第二个：条目删掉，第一个还在。
        assert!(!state.close(second));
        assert!(state.entries.contains_key(&first));
        assert!(!state.entries.contains_key(&second));

        // 再关最后一个：条目保留，下次启动恢复它。
        assert!(state.close(first));
        assert!(state.entries.contains_key(&first));
        assert_eq!(state.live, 0);
    }

    #[test]
    fn closing_a_never_persisted_window_is_harmless() {
        let mut state = BookState::default();
        let slot = state.claim();
        // 只有一个窗口：按"最后一个窗口"处理，本来也没有条目可留。
        assert!(state.close(slot));
        assert!(state.entries.is_empty());
    }
}
