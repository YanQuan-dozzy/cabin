//! 在 Shell STA 通过系统的只读 OLE DB 提供程序查询 Windows Search 索引。

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::ptr;

use cabin_core::ports::{CancelToken, PortError, PortResult};
use windows::Win32::Storage::EnhancedStorage::PKEY_ItemUrl;
use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PropVariantToStringAlloc};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::System::Search::{
    ICommandText, IDBCreateCommand, IDBCreateSession, IDBInitialize, IDataInitialize, IGetRow,
    IRowset, MSDAINITIALIZE,
};
use windows::Win32::UI::Shell::PathCreateFromUrlW;
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::core::{GUID, HSTRING, Interface, PCWSTR, PWSTR, w};

use crate::com;

// oledbguid.h；Windows Search 使用提供程序的默认 SQL 方言。
const DBGUID_DEFAULT: GUID = GUID::from_u128(0xc8b521fb_5cf3_11ce_ade5_00aa0044773d);

pub(crate) fn search(
    roots: &[PathBuf],
    recursive: bool,
    phrase: &str,
    cancel: &CancelToken,
) -> PortResult<Vec<PathBuf>> {
    cancel.check()?;
    let statement = content_sql(roots, recursive, phrase)?;
    collect_paths(&query_rows(&statement)?, cancel)
}

fn query_rows(statement: &str) -> PortResult<IRowset> {
    let statement = HSTRING::from(statement);
    // SAFETY: 只在 Shell STA 使用这些接口。查询、连接字符串和出参在调用期间有效。
    unsafe {
        let initializer: IDataInitialize = CoCreateInstance(&MSDAINITIALIZE, None, CLSCTX_INPROC_SERVER)
            .map_err(com::map_error)?;
        let mut source = None;
        initializer.GetDataSource(None, CLSCTX_INPROC_SERVER.0, w!("Provider=Search.CollatorDSO.1;Extended Properties='Application=Windows';"),
            &IDBInitialize::IID, &mut source).map_err(com::map_error)?;
        let source: IDBInitialize = source.ok_or(PortError::NotFound)?.cast().map_err(com::map_error)?;
        source.Initialize().map_err(com::map_error)?;
        let session: IDBCreateCommand = source.cast::<IDBCreateSession>().map_err(com::map_error)?
            .CreateSession(None, &IDBCreateCommand::IID).map_err(com::map_error)?
            .cast().map_err(com::map_error)?;
        let command: ICommandText = session.CreateCommand(None, &ICommandText::IID).map_err(com::map_error)?
            .cast().map_err(com::map_error)?;
        command.SetCommandText(&DBGUID_DEFAULT, &statement).map_err(com::map_error)?;
        let mut rows = None;
        command.Execute(None, &IRowset::IID, None, None, Some(&mut rows)).map_err(com::map_error)?;
        rows.ok_or(PortError::NotFound)?.cast().map_err(com::map_error)
    }
}

fn collect_paths(rows: &IRowset, cancel: &CancelToken) -> PortResult<Vec<PathBuf>> {
    cancel.check()?;
    let reader: IGetRow = rows.cast().map_err(com::map_error)?;
    let mut paths = Vec::new();
    let mut buffer = vec![0u16; 32_768];
    loop {
        cancel.check()?;
        let mut count = 0;
        let mut handle = 0usize;
        // SAFETY: 只取一行；提供程序将句柄写到调用者给的存储中，不需分配句柄数组。
        unsafe { rows.GetNextRows(0, 0, &mut count, &mut [&mut handle]) }.map_err(com::map_error)?;
        if count == 0 {
            cancel.check()?;
            return Ok(paths);
        }
        let path = path_from_row(&reader, handle, &mut buffer);
        // SAFETY: 成功取到的一行只释放一次，属性存储在读取结束后已释放。
        unsafe { rows.ReleaseRows(1, &handle, ptr::null(), ptr::null_mut(), ptr::null_mut()) }
            .map_err(com::map_error)?;
        paths.extend(path);
    }
}

fn path_from_row(reader: &IGetRow, handle: usize, buffer: &mut [u16]) -> Option<PathBuf> {
    // SAFETY: 句柄仍有效。只读索引返回的 ItemUrl 保留真正的文件系统路径。
    unsafe {
        let row: IPropertyStore = reader.GetRowFromHROW(None, handle, &IPropertyStore::IID).ok()?.cast().ok()?;
        let mut value = row.GetValue(&PKEY_ItemUrl).ok()?;
        let url = PropVariantToStringAlloc(&value);
        let _ = PropVariantClear(&mut value);
        let url = url.ok()?;
        let path = path_from_url(PCWSTR(url.0), buffer);
        CoTaskMemFree(Some(url.0.cast()));
        path
    }
}

fn path_from_url(url: PCWSTR, buffer: &mut [u16]) -> Option<PathBuf> {
    if url.is_null() {
        return None;
    }
    let mut size = u32::try_from(buffer.len()).ok()?;
    // SAFETY: URL 来自 PropVariantToStringAlloc；缓冲区宽字符容量与 size 一致。
    unsafe { PathCreateFromUrlW(url, PWSTR(buffer.as_mut_ptr()), &mut size, 0) }.ok()?;
    let end = buffer.iter().position(|&character| character == 0)?;
    let path = PathBuf::from(OsString::from_wide(&buffer[..end]));
    path.is_absolute().then_some(path)
}

fn content_sql(roots: &[PathBuf], recursive: bool, phrase: &str) -> PortResult<String> {
    if roots.is_empty() || phrase.trim().is_empty() || phrase.contains('\0') {
        return Err(PortError::Unsupported("文件内容搜索需要本地范围和关键词"));
    }
    let depth = if recursive { "SCOPE" } else { "DIRECTORY" };
    let mut conditions = Vec::with_capacity(roots.len());
    for root in roots {
        let root = root.to_str().filter(|text| root.is_absolute() && !text.contains('\0'))
            .ok_or(PortError::Unsupported("搜索范围需要可解析的绝对路径"))?;
        let root = root.strip_prefix(r"\\?\").unwrap_or(root).replace('\\', "/");
        conditions.push(format!("{depth} = 'file:{}'", root.replace('\'', "''")));
    }
    let phrase = phrase.replace('"', "\"\"").replace('\'', "''");
    Ok(format!("SELECT System.ItemUrl FROM SystemIndex WHERE ({}) AND CONTAINS(System.Search.Contents, '\"{phrase}\"') ORDER BY System.Search.Rank DESC",
        conditions.join(" OR ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_sql_quotes_literal_values_and_keeps_both_root_depths() {
        let roots = [PathBuf::from(r"C:\a'测"), PathBuf::from(r"D:\")];
        let sql = content_sql(&roots, false, "a \"b\" 'c").unwrap();
        assert!(sql.contains("(DIRECTORY = 'file:C:/a''测' OR DIRECTORY = 'file:D:/')"));
        assert!(sql.contains("CONTAINS(System.Search.Contents, '\"a \"\"b\"\" ''c\"')"));
        assert!(content_sql(&roots, true, "word").unwrap().contains("(SCOPE = "));
        assert!(content_sql(&[], false, "word").is_err());
        let mut buffer = [0; 256];
        assert_eq!(path_from_url(w!("file:C:/test%20file.txt"), &mut buffer), Some(PathBuf::from(r"C:\test file.txt")));
    }

    #[test]
    fn windows_shell_binds_and_enumerates_an_empty_content_query() {
        let host = crate::ShellHost::spawn().unwrap();
        let query = format!("cabincontent{}{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
        let results = host.search_file_contents(vec![std::env::temp_dir()], false, query, CancelToken::new());
        assert!(results.unwrap().is_empty());
    }
}
