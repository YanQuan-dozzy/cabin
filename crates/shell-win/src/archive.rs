//! 归档创建交给系统 `tar.exe`（libarchive / bsdtar）。先写同目录的暂存文件，再发布完整结果。

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Read};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cabin_core::archive::{ArchiveFormat, ArchiveOptions};
use cabin_core::ports::{CancelToken, PortError, PortResult};
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS};
use windows::Win32::Globalization::CP_ACP;
use windows::Win32::Storage::FileSystem::MoveFileW;
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::core::{HRESULT, PCWSTR};

/// 不给子进程开控制台窗口：`tar.exe` 是控制台程序，直接 spawn 会闪一个黑框。
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// 取消的检查间隔。25ms 足够让"按 Esc 到真的停"看起来是即时的，又不会空转烧 CPU。
const CANCEL_POLL: Duration = Duration::from_millis(25);

/// 压缩进度的一次上报。
///
/// 只有条目数与当前条目名，没有百分比：递归展开后的总条目数事先不可知，
/// 编一个分母就是假进度（批次 G 决策卡 §2.2）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CompressProgress {
    /// 已写入的条目数（两路管道取较大值，见 [`Progress`]）。
    pub entries: u64,
    /// 刚写入的条目名；`tar.exe` 没给出名字时为空串。状态栏用它显示「当前文件」。
    pub current: String,
}

/// 在 `parent` 目录里建一个 ZIP：`archive` 是压缩包的完整路径，`names` 是 `parent`
/// 下的文件名（不带路径）。名字原样交给 `tar.exe`，不经过任何字符串拼接。
pub fn compress_zip(archive: &Path, parent: &Path, names: &[OsString]) -> PortResult<()> {
    compress_zip_cancellable(archive, parent, names, &CancelToken::new())
}

/// 同上，但等 `tar.exe` 期间响应取消。
///
/// 取消不是"发出请求就撒手"：子进程被杀掉、半截压缩包被删除之后才返回 `Err(Cancelled)`，
/// 所以调用方拿到错误时磁盘上不会留下半个 zip（否则用户会看到一个打不开的压缩包）。
pub fn compress_zip_cancellable(
    archive: &Path,
    parent: &Path,
    names: &[OsString],
    cancel: &CancelToken,
) -> PortResult<()> {
    compress_archive_cancellable(
        archive,
        parent,
        names,
        ArchiveOptions::new(ArchiveFormat::Zip),
        cancel,
    )
}

/// 使用指定格式归档同目录下的文件名。取消或失败时保留原有文件，成功时一次发布完整归档。
pub fn compress_archive_cancellable(
    archive: &Path,
    parent: &Path,
    names: &[OsString],
    options: ArchiveOptions,
    cancel: &CancelToken,
) -> PortResult<()> {
    compress_archive_reported(archive, parent, names, options, cancel, None)
}

/// 同 [`compress_archive_cancellable`]，但用 `tar.exe -v` 的条目行报告进度。
///
/// 只有条目数与当前条目名，没有百分比：递归展开后的条目数无法事先知道（批次 G 决策卡 §2.2）。
/// 回调在读取线程上调用：前 25 条逐条报告（小归档不会一直停在「已写入 1 个」），
/// 之后每 25 条推进一次，避免刷屏；`report` 为 `None` 时不加 `-v`，与原来的调用完全一致。
/// 退出码仍是成败的唯一依据。
///
/// 两路输出都必须有人读：管道写满 64 KB 后 tar 会阻塞在写上，父进程却还在等它退出。
/// bsdtar 的 `a <名字>` 行（「已写入条目」）走 stderr，但不能假定别的版本不写 stdout：
/// 两路都收，只有 `a ` 开头的行计数。两路各记一份、报较大值——同一批条目行若两路都出现，
/// 合成一个计数器就会翻倍。失败文案仍只取 stderr。
/// 成功后补报一次最终条目数：25 条之后按 25 条一拍，最后一批不满就不会自己报出来。
pub fn compress_archive_reported(
    archive: &Path,
    parent: &Path,
    names: &[OsString],
    options: ArchiveOptions,
    cancel: &CancelToken,
    report: Option<Box<dyn Fn(CompressProgress) + Send>>,
) -> PortResult<()> {
    if names.is_empty() {
        return Err(PortError::NotFound);
    }
    if !archive.is_absolute()
        || archive.parent() != Some(parent)
        || archive.as_os_str().encode_wide().any(|unit| unit == 0)
    {
        return Err(PortError::Io("压缩包必须使用输入目录内的有效绝对路径".into()));
    }
    if names.iter().any(|name| !valid_input_name(name)) {
        return Err(PortError::Io("压缩项必须是当前目录中的文件名".into()));
    }
    options.validate()?;
    cancel.check()?;
    let staged = StagedArchive::create(parent)?;
    let verbose = report.is_some();
    let mut child = spawn_tar(&staged, parent, names, options, verbose)?;
    let progress = Arc::new(Progress::new(report));
    let mut readers: [Option<std::thread::JoinHandle<String>>; 2] = [None, None];
    if let Some(stdout) = child.stdout.take() {
        match spawn_drain(stdout, Arc::clone(&progress), PIPE_STDOUT, false) {
            Ok(reader) => readers[PIPE_STDOUT] = Some(reader),
            Err(error) => {
                terminate(child, readers);
                return Err(PortError::Io(format!("无法读取 tar.exe 的标准输出：{error}")));
            }
        }
    }
    if let Some(stderr) = child.stderr.take() {
        match spawn_drain(stderr, Arc::clone(&progress), PIPE_STDERR, true) {
            Ok(reader) => readers[PIPE_STDERR] = Some(reader),
            Err(error) => {
                terminate(child, readers);
                return Err(PortError::Io(format!("无法读取 tar.exe 的错误输出：{error}")));
            }
        }
    }

    let status = loop {
        if cancel.is_cancelled() {
            terminate(child, readers);
            return Err(PortError::Cancelled);
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => std::thread::sleep(CANCEL_POLL),
            Err(error) => {
                terminate(child, readers);
                return Err(PortError::Io(format!("等待 tar.exe 失败：{error}")));
            }
        }
    };

    // 线程要以 EOF 结束：tar 退出后管道关闭，两路都会读到结尾，join 不会挂住。
    let stderr = readers[PIPE_STDERR]
        .take()
        .and_then(|reader| reader.join().ok())
        .unwrap_or_default();
    if let Some(reader) = readers[PIPE_STDOUT].take() {
        let _ = reader.join();
    }
    if verbose && progress.count() == 0 {
        // `-v` 开了却一条条目行都没认出来：进度会一直停在 0，比报错更难查。
        tracing::warn!("tar.exe -v 没有输出以 `a ` 开头的条目行，压缩进度将保持 0");
    }
    // **结果优先，取消只作旁证**（与 `extract.rs` 的 `settle_extract` 同一条规则）：
    // `tar.exe` 已经成功退出，用户在这之后才按下的 Esc 不该否定一份完整的归档。
    if status.success() {
        if cancel.is_cancelled() {
            tracing::debug!(?archive, "压缩已成功，忽略随后到达的取消标志");
        }
        staged.publish(archive)?;
        // 发布成功才补报最终条目数：进度按 25 条一拍，最后一批不满就永远不报。
        progress.finish();
        return Ok(());
    }
    // 失败之后的取消仍是用户意图：半成品由 `StagedArchive::drop` 收掉。
    if cancel.is_cancelled() {
        return Err(PortError::Cancelled);
    }
    // bsdtar 把原因写在 stderr（权限不足 / 文件被独占 / 目标已存在…），原样带给状态栏。
    let detail = stderr.trim();
    if detail.contains("Unsupported compression option")
        || detail.contains("Can't launch external program")
        || detail.contains("compression not supported on this platform")
    {
        Err(PortError::Unsupported("当前 Windows 的压缩格式"))
    } else if detail.is_empty() {
        Err(PortError::Io(format!(
            "压缩失败（tar.exe 退出码 {:?}）",
            status.code()
        )))
    } else {
        Err(PortError::Io(format!("压缩失败：{detail}")))
    }
}

fn valid_input_name(name: &OsStr) -> bool {
    Path::new(name).file_name() == Some(name)
        && name.as_encoded_bytes().iter().all(|&byte| {
            byte >= b' ' && !b"<>:\"|?*".contains(&byte)
        })
}

/// 每条进度之间至少隔多少个条目：状态栏只显示「已写入 k 个条目」，不必每条都刷。
const REPORT_EVERY: u64 = 25;

/// 失败文案保留的前缀上限。bsdtar 的报错很短，超过 16 KB 的部分对用户没有意义。
const DIAGNOSTIC_LIMIT: usize = 16 * 1024;

/// 两路管道在 [`Progress`] 里的下标。
const PIPE_STDOUT: usize = 0;
const PIPE_STDERR: usize = 1;

/// 进度回调 + 已写入条目数。
///
/// 两路各记一份：bsdtar 的 `a <名字>` 行正常走 stderr，但别的版本可能写 stdout。
/// 若同一批条目行两路都出现，共用一份计数就会翻倍；取两路最大值既不会漏也不会翻倍。
struct Progress {
    pipes: [AtomicU64; 2],
    report: Mutex<Reporter>,
}

/// 回调与「上次报到的数 / 名字」放同一把锁里：报数必须单调，否则状态栏会往回跳；
/// 名字要与计数同一次上报，不能先到名再到数。
struct Reporter {
    last: u64,
    current: String,
    callback: Option<Box<dyn Fn(CompressProgress) + Send>>,
}

impl Progress {
    fn new(report: Option<Box<dyn Fn(CompressProgress) + Send>>) -> Self {
        Self {
            pipes: [AtomicU64::new(0), AtomicU64::new(0)],
            report: Mutex::new(Reporter {
                last: 0,
                current: String::new(),
                callback: report,
            }),
        }
    }

    /// 记一条「已写入条目」：前 [`REPORT_EVERY`] 条逐条报告，之后每 [`REPORT_EVERY`] 条报一次。
    ///
    /// 小归档（少于 25 个条目）以前只在第一条报一次，状态栏停在「已写入 1 个」直到进程结束
    /// 才跳到总数；逐条报前 25 条既补上了这段空白，又给大归档的更新频率封了顶。
    fn written(&self, pipe: usize, name: &[u8]) {
        self.pipes[pipe].fetch_add(1, Ordering::Relaxed);
        let count = self.count();
        let Ok(mut reporter) = self.report.lock() else {
            return;
        };
        if count <= reporter.last {
            return;
        }
        // 名字先落下来：最后一批不满 25 条时，`finish` 补报的计数要配得上当前文件名。
        let current = decode_entry_name(name);
        if !current.is_empty() {
            reporter.current.clone_from(&current);
        }
        if count <= REPORT_EVERY || count.is_multiple_of(REPORT_EVERY) {
            reporter.last = count;
            if let Some(callback) = reporter.callback.as_ref() {
                callback(CompressProgress {
                    entries: count,
                    current: current.clone(),
                });
            }
        }
    }

    /// 成功路径收尾：25 条之后按 [`REPORT_EVERY`] 的节拍报，最后一批不满 25 条就永远不报。
    /// 补一次最终值，状态栏才停在真实条目数上，而不是停在最近的 25 的倍数。
    fn finish(&self) {
        let count = self.count();
        let Ok(mut reporter) = self.report.lock() else {
            return;
        };
        if count == 0 || count <= reporter.last {
            return;
        }
        reporter.last = count;
        if let Some(callback) = reporter.callback.as_ref() {
            callback(CompressProgress {
                entries: count,
                current: reporter.current.clone(),
            });
        }
    }

    fn count(&self) -> u64 {
        self.pipes[PIPE_STDOUT]
            .load(Ordering::Relaxed)
            .max(self.pipes[PIPE_STDERR].load(Ordering::Relaxed))
    }
}

fn spawn_drain(
    source: impl Read + Send + 'static,
    progress: Arc<Progress>,
    pipe: usize,
    keep: bool,
) -> io::Result<std::thread::JoinHandle<String>> {
    std::thread::Builder::new().spawn(move || drain_pipe(source, &progress, pipe, keep))
}

/// 读一路管道到结尾：`a <名字>` 行推进度，其余行在 `keep` 时留下来当失败原因。
///
/// 只有 `a ` 开头的行计入条目数。bsdtar 正常写到 stderr，要是某个版本改成写 stdout、
/// 或者前缀变了，`entries` 会停在 0——调用方据此留 warn，而不是静默给一条恒 0 的进度。
fn drain_pipe(mut source: impl Read, progress: &Progress, pipe: usize, keep: bool) -> String {
    let mut kept = Vec::new();
    let mut line = Vec::new();
    let mut chunk = [0; 4096];
    loop {
        match source.read(&mut chunk) {
            Ok(0) => break,
            Ok(count) => {
                for &byte in &chunk[..count] {
                    if byte != b'\n' {
                        // 超长行截断在预算内：前缀还在，`a ` 判断不受影响。
                        if line.len() < DIAGNOSTIC_LIMIT {
                            line.push(byte);
                        }
                        continue;
                    }
                    finish_line(&line, progress, pipe, keep, &mut kept);
                    line.clear();
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    // 管道在写到一半时关闭，最后一行没有换行：同样按一整行处理。
    finish_line(&line, progress, pipe, keep, &mut kept);
    String::from_utf8_lossy(&kept).into_owned()
}

fn finish_line(line: &[u8], progress: &Progress, pipe: usize, keep: bool, kept: &mut Vec<u8>) {
    if let Some(name) = cabin_core::archive::tar_written_entry(line) {
        progress.written(pipe, name);
        return;
    }
    // 空行不进正文：`-v` 与诊断混在一起时，正文里堆一串空行只会更难读。
    if line.is_empty() || !keep || kept.len() >= DIAGNOSTIC_LIMIT {
        return;
    }
    kept.extend_from_slice(line);
    kept.push(b'\n');
}

/// 解码 `tar.exe -v` 的条目名。
///
/// bsdtar 按控制台代码页写名字：中文系统默认是 CP936，`chcp 65001` 之后才是 UTF-8。
/// 先按 UTF-8 解（合法就用），不合法再按系统 ANSI 代码页解；两者都不成才退回有损 UTF-8
/// ——宁可显示一个带替换符的名字，也不要因为解码失败让进度整条空掉。
fn decode_entry_name(bytes: &[u8]) -> String {
    if bytes.is_ascii() {
        return String::from_utf8_lossy(bytes).into_owned();
    }
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        Err(_) => cabin_fs_win::decode_with_codepage(bytes, CP_ACP)
            .unwrap_or_else(|| String::from_utf8_lossy(bytes).into_owned()),
    }
}

/// 等子进程退出后才回收暂存文件，避免 Windows 文件句柄尚未释放。
fn terminate(child: Child, readers: [Option<std::thread::JoinHandle<String>>; 2]) {
    let mut child = child;
    let _ = child.kill();
    let _ = child.wait();
    // 子进程已退出，管道关闭，两个读线程都会读到 EOF。
    for reader in readers.into_iter().flatten() {
        let _ = reader.join();
    }
}

struct StagedArchive {
    directory: PathBuf,
    file: PathBuf,
    relative: PathBuf,
}

impl StagedArchive {
    fn create(parent: &Path) -> PortResult<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        for _ in 0..128 {
            let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
            let name = format!(".cabin-archive-{}-{sequence}", std::process::id());
            let directory = parent.join(&name);
            match fs::create_dir(&directory) {
                Ok(()) => {
                    return Ok(Self {
                        file: directory.join("output"),
                        relative: Path::new(&name).join("output"),
                        directory,
                    });
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => {
                    return Err(PortError::Io(format!("无法创建压缩暂存目录：{error}")));
                }
            }
        }
        Err(PortError::Io("无法为压缩操作分配暂存目录".into()))
    }

    fn publish(&self, archive: &Path) -> PortResult<()> {
        let from: Vec<_> = self.file.as_os_str().encode_wide().chain([0]).collect();
        let to: Vec<_> = archive.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: 两段路径在调用期间有效且以 NUL 结尾。同目录内 MoveFileW 不覆盖已有文件。
        unsafe { MoveFileW(PCWSTR(from.as_ptr()), PCWSTR(to.as_ptr())) }.map_err(|error| {
            if [ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS]
                .iter()
                .any(|code| error.code() == HRESULT::from_win32(code.0))
            {
                PortError::Io("同名压缩包已存在".into())
            } else {
                PortError::Io(format!("无法保存压缩包：{error}"))
            }
        })
    }
}

impl Drop for StagedArchive {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.file);
        let _ = fs::remove_dir(&self.directory);
    }
}

fn spawn_tar(
    staged: &StagedArchive,
    parent: &Path,
    names: &[OsString],
    options: ArchiveOptions,
    verbose: bool,
) -> PortResult<Child> {
    let tar = system_tar()?;
    let mut command = Command::new(&tar);
    let (format, filter, level_module) = match options.format {
        ArchiveFormat::Zip => ("zip", None, "zip"),
        ArchiveFormat::SevenZip => ("7zip", None, "7zip"),
        ArchiveFormat::Tar => ("paxr", None, ""),
        ArchiveFormat::TarGzip => ("paxr", Some("-z"), "gzip"),
        ArchiveFormat::TarBzip2 => ("paxr", Some("-j"), "bzip2"),
        ArchiveFormat::TarXz => ("paxr", Some("-J"), "xz"),
    };
    let external_filter = matches!(options.format, ArchiveFormat::TarBzip2 | ArchiveFormat::TarXz);
    if external_filter {
        // 老的 bsdtar 在打开输出时可能查找外部滤镜。此时工作目录与 PATH 都限于系统目录，
        // 输出打开后才由 -C 切到源目录，不能在选中的目录或用户 PATH 下寻找程序。
        let system = tar.parent().ok_or(PortError::NotFound)?;
        command.current_dir(system).env("PATH", system);
    } else {
        command.current_dir(parent);
    }
    command
        .env_remove("TAR_WRITER_OPTIONS")
        .env_remove("TAR_READER_OPTIONS")
        .env_remove("TAR_OPTIONS")
        .arg("--format")
        .arg(format)
        .arg("-cf")
        .arg(if external_filter { &staged.file } else { &staged.relative });
    if let Some(flag) = filter {
        command.arg(flag);
    }
    if verbose {
        // 只要条目名（写到 stderr），不要 `-vv` 的详细字段：行数就是已写条目数。
        command.arg("-v");
    }
    let mut writer_options = Vec::new();
    if options.format == ArchiveFormat::Zip {
        // Win10 的 bsdtar 默认可能用本机代码页写路径，导致 Shell 读错归档内的名称。
        writer_options.push("zip:hdrcharset=UTF-8".to_owned());
    }
    if let Some(level) = options.level {
        writer_options.push(format!("{level_module}:compression-level={level}"));
    }
    if !writer_options.is_empty() {
        command
            .arg("--options")
            .arg(writer_options.join(","));
    }
    if external_filter {
        command.arg("-C").arg(parent);
    }
    command
        .arg("--")
        .args(names.iter().map(|name| {
            // bsdtar 的归档项语法在 `--` 后仍解释 `@` 和 `-C` 开头的参数。
            let bytes = name.as_encoded_bytes();
            if bytes.starts_with(b"@") || bytes.starts_with(b"-C") {
                let mut literal = OsString::from("./");
                literal.push(name);
                literal
            } else {
                name.clone()
            }
        }))
        // 三路都截住：没有控制台可写，读 stdin 会挂住。
        // stdout 也要接管：`-v` 的条目行按版本可能走这一路，没人读就会把 64 KB 管道写满。
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW);
    command
        .spawn()
        .map_err(|error| PortError::Io(format!("无法启动 tar.exe：{error}")))
}

/// 系统 `tar.exe` 的完整路径。
///
/// 用绝对路径而不是依赖 `PATH`：`PATH` 里可能挂着 Git 自带的 GNU tar（它不认 `-a` 的
/// zip 格式），也可能被用户的工具链改过。本进程是 x64，所以 `System32` 不会被
/// WOW64 重定向到 `SysWOW64`。
fn system_tar() -> PortResult<PathBuf> {
    let mut buffer = [0; 260];
    // SAFETY: 传入的 UTF-16 缓冲区在调用期间可写。
    let length = unsafe { GetSystemDirectoryW(Some(&mut buffer)) } as usize;
    if length == 0 || length >= buffer.len() {
        return Err(PortError::Io("无法定位 Windows 系统目录".into()));
    }
    let tar = PathBuf::from(OsString::from_wide(&buffer[..length])).join("tar.exe");
    if tar.is_file() {
        Ok(tar)
    } else {
        Err(PortError::Unsupported(
            "系统缺少 tar.exe（Windows 10 1803 起才自带）",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 每个用例一个独立目录：`cargo test` 默认并发跑，共用一个目录会互相删文件。
    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cabin-archive-{}-{}-{tag}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or_default()
        ));
        std::fs::create_dir_all(&dir).expect("临时目录应能创建");
        dir
    }

    #[test]
    fn compresses_selected_names_into_a_real_zip() {
        let dir = scratch("two");
        std::fs::write(dir.join("a.txt"), b"hello").expect("写测试文件");
        // 高度重复的内容：压完明显小于原文件，才能证明走的是 deflate 而不是存储。
        std::fs::write(dir.join("b.txt"), "x".repeat(5000)).expect("写测试文件");
        let archive = dir.join("打包.zip");

        compress_zip(
            &archive,
            &dir,
            &[OsString::from("a.txt"), OsString::from("b.txt")],
        )
        .expect("压缩应成功");

        let bytes = std::fs::read(&archive).expect("压缩包应存在");
        assert_eq!(&bytes[..4], b"PK\x03\x04", "应当是 ZIP 本地文件头");
        assert!(
            bytes.windows(5).any(|w| w == b"a.txt"),
            "中央目录里应当有 a.txt"
        );
        assert!(
            bytes.windows(5).any(|w| w == b"b.txt"),
            "中央目录里应当有 b.txt"
        );
        assert!(
            bytes.len() < 1000,
            "5000 字节的重复内容压完仍有 {} 字节，说明没有真正压缩",
            bytes.len()
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn verbose_creation_reports_a_monotonic_entry_count() {
        let dir = scratch("verbose");
        let mut names = Vec::new();
        for index in 0..40 {
            let name = format!("file-{index}.txt");
            std::fs::write(dir.join(&name), b"payload").expect("写测试文件");
            names.push(OsString::from(name));
        }
        let counts = Arc::new(Mutex::new(Vec::new()));
        let reported = Arc::new(Mutex::new(Vec::new()));
        let sink = counts.clone();
        let seen_names = reported.clone();
        let result = compress_archive_reported(
            &dir.join("verbose.zip"),
            &dir,
            &names,
            ArchiveOptions::new(ArchiveFormat::Zip),
            &CancelToken::new(),
            Some(Box::new(move |progress| {
                sink.lock().expect("记录条目数").push(progress.entries);
                seen_names.lock().expect("记录当前文件").push(progress.current);
            })),
        );
        result.expect("压缩应成功");

        let counts = counts.lock().expect("读取条目数").clone();
        assert!(
            !counts.is_empty(),
            "tar.exe -v 的 `a ` 条目行应出现在 stdout 或 stderr 之一；为空说明进度没有数据源"
        );
        assert!(
            counts.windows(2).all(|pair| pair[0] < pair[1]),
            "条目计数必须单调递增，实际 {counts:?}"
        );
        assert!(counts.iter().all(|count| *count <= 40), "不能多于实际条目：{counts:?}");
        // 当前文件名：至少要有一条带上名字，否则状态栏的「正在写入」永远是空的。
        let reported = reported.lock().expect("读取当前文件").clone();
        assert!(
            reported.iter().any(|name| name.starts_with("file-") && name.ends_with(".txt")),
            "进度应带上当前条目名，实际 {reported:?}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 进度只认 `a ` 开头的条目行，且两路管道都要数（bsdtar 写 stderr，别的版本可能写 stdout）。
    #[test]
    fn progress_counts_entry_lines_from_both_pipes() {
        use std::io::Cursor;

        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        let progress = Progress::new(Some(Box::new(move |progress| {
            sink.lock().expect("记录条目数").push(progress.entries);
        })));

        let kept = drain_pipe(Cursor::new(b"tar: warning\n".to_vec()), &progress, PIPE_STDERR, true);
        drain_pipe(
            Cursor::new(b"a one.txt\na two.txt\n".to_vec()),
            &progress,
            PIPE_STDOUT,
            false,
        );

        assert_eq!(progress.count(), 2, "两路的 `a ` 行都要计入条目数");
        assert_eq!(&*kept, "tar: warning\n", "诊断行要留在失败文案里");
        assert_eq!(
            *seen.lock().expect("读取条目数"),
            vec![1, 2],
            "前 25 条逐条报告，小归档不会停在「已写入 1 个」"
        );
    }

    /// 同一批条目行两路都出现时只取较大值：共用一份计数器会把条目数翻倍。
    #[test]
    fn the_same_entries_on_both_pipes_are_not_counted_twice() {
        use std::io::Cursor;

        let progress = Progress::new(None);
        for pipe in [PIPE_STDOUT, PIPE_STDERR] {
            drain_pipe(
                Cursor::new(b"a one.txt\na two.txt\n".to_vec()),
                &progress,
                pipe,
                false,
            );
        }
        assert_eq!(progress.count(), 2, "两路同一批条目行不能相加");
    }

    /// 超过 25 条后回到稀疏节拍；成功路径的收尾把最后一批补到真实条目数。
    #[test]
    fn a_final_report_closes_the_tail_of_a_partial_batch() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        let progress = Progress::new(Some(Box::new(move |progress| {
            sink.lock().expect("记录条目数").push(progress.entries);
        })));

        for index in 0..30 {
            progress.written(PIPE_STDERR, format!("part-{index}.txt").as_bytes());
        }
        progress.finish();

        let mut expected: Vec<u64> = (1..=25).collect();
        expected.push(30);
        assert_eq!(
            *seen.lock().expect("读取条目数"),
            expected,
            "前 25 条逐条报，之后到 30 条只在收尾补一次"
        );
    }

    /// 没有换行的尾行同样算一条：管道在写到一半时关闭就是这样。
    #[test]
    fn a_trailing_line_without_a_newline_still_counts() {
        use std::io::Cursor;

        let progress = Progress::new(None);
        drain_pipe(Cursor::new(b"a last.txt".to_vec()), &progress, PIPE_STDERR, false);
        assert_eq!(progress.count(), 1);
    }

    #[test]
    fn a_name_starting_with_a_dash_is_still_a_file() {
        // `--` 之后的名字不能再被当成开关，否则这种文件永远压不进去。
        let dir = scratch("dash");
        // 用 `fs::write` 而不是留一个 `File` 句柄：bsdtar 打开条目时不共享写，句柄还开着就会
        // 报「Couldn't open -n.txt: Permission denied」，与本用例要验的「短横线名字」无关。
        std::fs::write(dir.join("-n.txt"), b"dash").expect("写测试文件");
        let archive = dir.join("dash.zip");

        compress_zip(&archive, &dir, &[OsString::from("-n.txt")]).expect("压缩应成功");
        let bytes = std::fs::read(&archive).expect("压缩包应存在");
        assert!(bytes.windows(6).any(|w| w == b"-n.txt"), "条目名应保留");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_empty_selection_is_rejected_instead_of_making_an_empty_zip() {
        let dir = scratch("empty");
        let error = compress_zip(&dir.join("x.zip"), &dir, &[]).unwrap_err();
        assert!(matches!(error, PortError::NotFound), "空选择应直接报错");
        assert!(!dir.join("x.zip").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_cancelled_compress_leaves_no_half_written_zip() {
        let dir = scratch("cancel");
        // 4 MB 的重复内容：足够让 tar 忙一会儿，但压缩本身很快，测试不会变慢。
        std::fs::write(dir.join("big.txt"), "x".repeat(4 * 1024 * 1024)).expect("写测试文件");
        let target = dir.join("cancel.zip");
        let cancel = CancelToken::new();
        cancel.cancel();

        let error = compress_zip_cancellable(&target, &dir, &[OsString::from("big.txt")], &cancel)
            .expect_err("取消应当返回错误");
        assert!(error.is_cancelled(), "应报取消，实际 {error}");
        assert!(
            !target.exists(),
            "取消后半截压缩包必须删掉，否则用户看到一个打不开的 zip"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tar_7zip_and_gzip_tar_are_real_round_trip_archives() {
        let dir = scratch("formats");
        let source = "Cabin archive test\n".repeat(1000);
        fs::write(dir.join("source.txt"), &source).expect("写测试文件");
        let names = [OsString::from("source.txt")];
        let formats = [
            (ArchiveFormat::Tar, None, (257, b"ustar".as_slice())),
            (ArchiveFormat::SevenZip, Some(5), (0, b"7z\xbc\xaf\x27\x1c".as_slice())),
            (ArchiveFormat::TarGzip, Some(5), (0, b"\x1f\x8b\x08".as_slice())),
        ];
        for (format, level, (offset, signature)) in formats {
            let target = dir.join(format!("bundle{}", format.extension()));
            compress_archive_cancellable(
                &target, &dir, &names, ArchiveOptions { format, level }, &CancelToken::new(),
            )
            .expect("系统归档格式应能写入");
            let bytes = fs::read(&target).expect("读取归档签名");
            assert_eq!(bytes.get(offset..offset + signature.len()), Some(signature));
            if format != ArchiveFormat::Tar {
                assert!(bytes.len() < source.len(), "压缩格式必须压缩重复内容");
            }
            let extracted = Command::new(system_tar().expect("定位 tar"))
                .args(["-xOf", "-"])
                .stdin(Stdio::from(fs::File::open(&target).expect("打开归档")))
                .creation_flags(CREATE_NO_WINDOW)
                .output()
                .expect("子进程应能解包");
            assert!(extracted.status.success(), "{}", String::from_utf8_lossy(&extracted.stderr));
            assert_eq!(extracted.stdout, source.as_bytes());
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn failed_and_cancelled_compression_do_not_replace_existing_files() {
        let dir = scratch("publish");
        let target = dir.join("existing.zip");
        fs::write(&target, b"existing contents").expect("写已有压缩包");
        fs::write(dir.join("input.txt"), b"archive member").expect("写测试文件");

        let names = [OsString::from("input.txt")];
        assert!(compress_zip(&target, &dir, &names).is_err());
        assert!(compress_zip(&dir.join("failed.zip"), &dir, &["absent.txt".into()]).is_err());
        let cancel = CancelToken::new();
        cancel.cancel();
        assert!(compress_zip_cancellable(&target, &dir, &names, &cancel)
            .expect_err("应当取消").is_cancelled());

        assert_eq!(fs::read(&target).expect("已有文件仍然存在"), b"existing contents");
        assert_eq!(fs::read_dir(&dir).expect("目录内只剩输入与旧输出").count(), 2);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn names_matching_bsdtar_operand_syntax_are_archived_literally() {
        let dir = scratch("literal");
        for name in ["@report.txt", "-Cfolder.txt"] {
            fs::write(dir.join(name), b"ordinary file").expect("写测试文件");
        }
        let archive = dir.join("literal.zip");
        compress_zip(&archive, &dir, &["@report.txt".into(), "-Cfolder.txt".into()])
            .expect("特殊开头的文件名仍应正常压缩");
        let bytes = fs::read(archive).expect("读取归档");
        for name in [b"@report.txt".as_slice(), b"-Cfolder.txt".as_slice()] {
            assert!(bytes.windows(name.len()).any(|part| part == name));
        }

        let _ = fs::remove_dir_all(&dir);
    }
}
