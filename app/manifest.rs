//! 在 setup 生成的 manifest 里注入 `longPathAware` 的规则。
//!
//! 单独成文件是因为构建脚本本身写不了单测（`cargo test` 不编译 build script 里的函数），
//! 而这段逻辑只是字符串处理，抽出来才能由 `app/tests/manifest_injection.rs` 守住。
//!
//! 所有判断都按**局部名**（`windowsSettings` 而不是 `<windowsSettings`）：setup 现在与
//! 将来都可能写出带前缀的 `<ws2:windowsSettings>`，拿字面前缀去匹配会漏掉，
//! 于是同一个 application 里被塞进第二个 windowsSettings，manifest 直接非法。

/// 名字字符：XML 名称里可能出现的字符。只用来切出标签名，不做完整 XML 校验。
fn is_name_char(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.' | b':')
}

/// 从 `start`（指向名字首字符）切出标签名，返回（局部名, 名字之后的下标）。
fn tag_name(text: &str, start: usize) -> Option<(&str, usize)> {
    let bytes = text.as_bytes();
    let mut end = start;
    while end < bytes.len() && is_name_char(bytes[end]) {
        end += 1;
    }
    if end == start {
        return None;
    }
    let qualified = &text[start..end];
    // `ws2:windowsSettings` 的局部名是 `windowsSettings`；前缀本身没有语义。
    let local = match qualified.rsplit_once(':') {
        Some((_, local)) => local,
        None => qualified,
    };
    Some((local, end))
}

/// 遍历到的一个同名标签。
struct Tag {
    /// `<` 的下标。
    at: usize,
    closing: bool,
    /// 开始标签以 `/>` 收尾（没有结束标签）。
    self_closing: bool,
}

/// 从名字之后扫到 `>`：中间最后一个非空白字符是 `/` 即为自闭合。
fn is_self_closing(text: &str, mut cursor: usize) -> bool {
    let bytes = text.as_bytes();
    let mut last = 0u8;
    while let Some(byte) = bytes.get(cursor) {
        if *byte == b'>' {
            return last == b'/';
        }
        if !byte.is_ascii_whitespace() {
            last = *byte;
        }
        cursor += 1;
    }
    // 没有 `>`：不是完整标签，不按自闭合处理（后续逻辑会因为找不到 `>` 而放弃）。
    false
}

/// 遍历与 `local` 同名的标签（开始与结束都算）。
fn tags<'a>(text: &'a str, local: &'a str) -> impl Iterator<Item = Tag> + 'a {
    text.match_indices('<').filter_map(move |(at, _)| {
        let bytes = text.as_bytes();
        let mut cursor = at + 1;
        let closing = bytes.get(cursor) == Some(&b'/');
        if closing {
            cursor += 1;
        }
        let (name, after) = tag_name(text, cursor)?;
        if name != local {
            return None;
        }
        // 名字后面必须是空白、`/` 或 `>`：否则 `windowsSettingsExtra` 也会被当成同名字。
        let boundary = matches!(
            bytes.get(after).copied(),
            None | Some(b' ' | b'\t' | b'\r' | b'\n' | b'/' | b'>')
        );
        boundary.then(|| Tag {
            at,
            closing,
            self_closing: !closing && is_self_closing(text, after),
        })
    })
}

/// manifest 里是否已经有这个元素。`<ws2:longPathAware>` 与 `<longPathAware>` 等价。
pub fn has_element(text: &str, local: &str) -> bool {
    tags(text, local).next().is_some()
}

/// 最后一个同名结束标签的位置。嵌套或多段 settings 时以最后一段为准。
fn last_close_tag(text: &str, local: &str) -> Option<usize> {
    tags(text, local)
        .filter(|tag| tag.closing)
        .map(|tag| tag.at)
        .last()
}

/// 最后一个同名自闭合标签的位置。它没有结束标签，子元素只能写进这个标签内部。
fn last_self_closing_tag(text: &str, local: &str) -> Option<usize> {
    tags(text, local)
        .filter(|tag| tag.self_closing)
        .map(|tag| tag.at)
        .last()
}

/// 把 `<…local … />` 展开成 `<…local …>fragment</…local>`，保留原属性与前缀。
fn expand_self_closing(text: &str, at: usize, fragment: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let name_start = at + 1;
    let (_, name_end) = tag_name(text, name_start)?;
    let qualified = &text[name_start..name_end];
    // 定位这个标签自己的 `>`；`last_self_closing_tag` 已经保证它存在且以 `/` 收尾。
    let mut end = name_end;
    while *bytes.get(end)? != b'>' {
        end += 1;
    }
    let open = text[at..end].trim_end().strip_suffix('/')?.trim_end();
    Some(format!(
        "{}{open}>{fragment}</{qualified}>{}",
        &text[..at],
        &text[end + 1..]
    ))
}

fn insert_at(text: &str, at: usize, fragment: &str) -> String {
    let mut out = String::with_capacity(text.len() + fragment.len());
    out.push_str(&text[..at]);
    out.push_str(fragment);
    out.push_str(&text[at..]);
    out
}

/// 把声明插进 manifest：已有 `<windowsSettings>`（不管带不带前缀）就只补子元素，
/// 已有 `</application>` 就补一段 settings，否则在 `</assembly>` 前补完整的 application。
///
/// 返回 `None` 表示连 `</assembly>` 都没有，调用方只告警。
///
/// 插入的元素自带 `xmlns` 而不是复用 `ws2:` 前缀，因此也不需要再声明 `xmlns:ws2`——
/// 声明一个没人用的前缀在部分 manifest 校验器里会被当作无意义命名空间。
pub fn inject_long_path_aware(manifest: &str) -> Option<String> {
    const ELEMENT: &str = r#"<longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware>"#;

    if let Some(at) = last_close_tag(manifest, "windowsSettings") {
        return Some(insert_at(manifest, at, ELEMENT));
    }
    // 自闭合 `<windowsSettings/>` 没有结束标签。再补一整段 settings 会在同一个
    // application 下造出两个同名容器，manifest 直接非法；正确做法是把子元素写进
    // 这个标签内部（展开成 `<windowsSettings>…</windowsSettings>`）。
    if let Some(at) = last_self_closing_tag(manifest, "windowsSettings") {
        return expand_self_closing(manifest, at, ELEMENT);
    }
    if let Some(at) = last_close_tag(manifest, "application") {
        let block = format!("<windowsSettings>{ELEMENT}</windowsSettings>");
        return Some(insert_at(manifest, at, &block));
    }
    let block = format!(
        "<application xmlns=\"urn:schemas-microsoft-com:asm.v3\"><windowsSettings>{ELEMENT}</windowsSettings></application>"
    );
    last_close_tag(manifest, "assembly").map(|at| insert_at(manifest, at, &block))
}

/// 完整处理一段 manifest：已有声明就原样返回，能插就插，连 `</assembly>` 都没有就返回 `None`。
pub fn declare_long_paths_in(manifest: &str) -> Option<String> {
    if has_element(manifest, "longPathAware") {
        return Some(manifest.to_owned());
    }
    inject_long_path_aware(manifest)
}
