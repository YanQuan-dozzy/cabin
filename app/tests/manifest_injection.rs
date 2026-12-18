//! `app/manifest.rs` 的注入规则单测。
//!
//! 构建脚本的函数不能被 `cargo test` 直接调用，所以逻辑放在 `manifest.rs`，
//! 这里用 `#[path]` 把同一个文件编进测试目标。不碰文件系统、不碰 Windows API。

#[path = "../manifest.rs"]
mod manifest;

const ELEMENT: &str =
    r#"<longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware>"#;

fn injected(source: &str) -> String {
    manifest::inject_long_path_aware(source).expect("有 assembly 就应当插入")
}

/// setup 把 `<windowsSettings>` 写成带前缀的形式时，旧实现 `contains("<windowsSettings")`
/// 认不出来，会再塞一整段 windowsSettings 进 application，manifest 里出现两个同名字元素。
#[test]
fn a_prefixed_windows_settings_only_gets_the_child_element() {
    let source = r#"<assembly xmlns="urn:schemas-microsoft-com:asm.v1">
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <ws2:windowsSettings xmlns:ws2="http://schemas.microsoft.com/SMI/2016/WindowsSettings">
      <ws2:dpiAware>true/pm</ws2:dpiAware>
    </ws2:windowsSettings>
  </application>
</assembly>"#;
    let out = injected(source);

    assert_eq!(
        out.matches("windowsSettings").count(),
        source.matches("windowsSettings").count(),
        "只补子元素，不能再新增一个 windowsSettings 容器：{out}"
    );
    let child = out.find("<longPathAware").expect("应插入 longPathAware");
    let close = out.find("</ws2:windowsSettings>").expect("原结束标签要保留");
    assert!(child < close, "子元素必须在结束标签之前：{out}");
    assert!(out.contains("<ws2:dpiAware>true/pm</ws2:dpiAware>"), "原有内容不能丢");
}

/// 只有 application、没有 windowsSettings 时补一段 settings；子元素自带 `xmlns`，
/// 所以不需要（也不该）再声明没人用的 `xmlns:ws2`。
#[test]
fn a_plain_application_gets_a_settings_block_without_an_unused_prefix() {
    let source = r#"<assembly><application xmlns="urn:schemas-microsoft-com:asm.v3"></application></assembly>"#;
    let out = injected(source);

    assert!(
        out.contains(&format!("<windowsSettings>{ELEMENT}</windowsSettings>")),
        "应插入一整段 settings：{out}"
    );
    assert!(!out.contains("ws2"), "没有前缀使用时不能再声明 xmlns:ws2：{out}");
    assert_eq!(out.matches("<windowsSettings>").count(), 1);
    assert!(
        out.find("<windowsSettings>").expect("有 settings")
            < out.find("</application>").expect("有 application"),
        "settings 要在 application 之内：{out}"
    );
}

/// 连 application 都没有时补完整的 application，仍然挂在 `</assembly>` 之前。
#[test]
fn a_bare_assembly_gets_a_complete_application() {
    let out = injected("<assembly></assembly>");
    assert!(
        out.starts_with("<assembly><application xmlns=\"urn:schemas-microsoft-com:asm.v3\"><windowsSettings>"),
        "应在 assembly 内补完整 application：{out}"
    );
    assert!(out.ends_with("</assembly>"));
    assert!(!out.contains("ws2"));
}

/// 没有 `</assembly>` 就无从插入，调用方只告警。
#[test]
fn a_fragment_without_an_assembly_is_reported_as_unusable() {
    assert!(manifest::inject_long_path_aware("").is_none());
    assert!(manifest::inject_long_path_aware("<assembly>").is_none());
}

/// 多段 `<windowsSettings>` 时以最后一段为准，避免插到别处。
#[test]
fn the_child_goes_into_the_last_settings_block() {
    let source = "<assembly><application><windowsSettings></windowsSettings><windowsSettings></windowsSettings></application></assembly>";
    let out = injected(source);

    assert_eq!(out.matches("<longPathAware").count(), 1);
    let first_close = out.find("</windowsSettings>").expect("第一段结束标签");
    assert!(
        out.find("<longPathAware").expect("应插入") > first_close,
        "必须插在最后一段 settings 里：{out}"
    );
}

/// 局部名比较：前缀、换行、空白都不影响「已经有这个元素」的判断，
/// 但更长或更短的名字不能被误认。
#[test]
fn presence_is_decided_by_local_name() {
    assert!(manifest::has_element(
        "<ws2:longPathAware>true</ws2:longPathAware>",
        "longPathAware"
    ));
    assert!(manifest::has_element(
        "<longPathAware\n  xmlns=\"http://schemas.microsoft.com/SMI/2016/WindowsSettings\">true</longPathAware>",
        "longPathAware"
    ));
    assert!(!manifest::has_element(
        "<longPathAwareness>true</longPathAwareness>",
        "longPathAware"
    ));
    assert!(!manifest::has_element("<!-- longPathAware -->", "longPathAware"));
    assert!(!manifest::has_element("<assembly></assembly>", "longPathAware"));
}

/// 自闭合 `<ws2:windowsSettings/>` 没有结束标签。旧实现只认 `</…>`，会再补一整段
/// settings，同一个 application 下出现两个同名容器，manifest 直接非法。
#[test]
fn a_self_closing_settings_tag_gets_the_child_inside_it() {
    let source = r#"<assembly>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <ws2:windowsSettings xmlns:ws2="http://schemas.microsoft.com/SMI/2016/WindowsSettings" />
  </application>
</assembly>"#;
    let out = injected(source);

    assert_eq!(
        out.matches("<ws2:windowsSettings").count(),
        1,
        "不能新增第二个 windowsSettings 容器：{out}"
    );
    assert_eq!(
        out.matches("</ws2:windowsSettings>").count(),
        1,
        "自闭合标签要展开成成对标签：{out}"
    );
    assert!(!out.contains("/>"), "不应留下自闭合形式：{out}");
    let child = out.find("<longPathAware").expect("应插入 longPathAware");
    let close = out.find("</ws2:windowsSettings>").expect("应有结束标签");
    assert!(child < close, "子元素必须在展开后的容器内部：{out}");
    assert!(
        out.contains(r#"xmlns:ws2="http://schemas.microsoft.com/SMI/2016/WindowsSettings""#),
        "原有属性不能丢：{out}"
    );
}

/// 无前缀、`/` 前有空白时同样按自闭合处理，仍然不能造出第二个容器。
#[test]
fn a_bare_self_closing_settings_tag_is_expanded_too() {
    let source = r#"<assembly><application><windowsSettings /></application></assembly>"#;
    let out = injected(source);

    assert_eq!(out.matches("<windowsSettings").count(), 1, "只能有一个容器：{out}");
    assert_eq!(out.matches("</windowsSettings>").count(), 1, "必须补上结束标签：{out}");
    assert!(out.contains(&format!("<windowsSettings>{ELEMENT}</windowsSettings>")), "{out}");
}

/// 已经有结束标签时照旧只补子元素，自闭合分支不能抢先命中。
#[test]
fn an_existing_pair_still_wins_over_the_self_closing_branch() {
    let source = "<assembly><application><windowsSettings></windowsSettings><ws2:windowsSettings/></application></assembly>";
    let out = injected(source);

    assert!(
        out.contains("<windowsSettings><longPathAware"),
        "子元素写进带结束标签的那一段：{out}"
    );
    assert!(
        out.contains("<ws2:windowsSettings/>"),
        "其它段原样保留：{out}"
    );
}

/// 已经有声明就原样返回，不重复注入。
#[test]
fn a_manifest_that_already_declares_it_is_left_alone() {
    let source = format!("<assembly><application><windowsSettings>{ELEMENT}</windowsSettings></application></assembly>");
    assert_eq!(manifest::declare_long_paths_in(&source).as_deref(), Some(source.as_str()));
}
