//! 后台 MTA 内的 Windows 包读取器。只读当前包中的部件，不启动 Office 或加载外部关系。

use std::path::Path;
use std::ptr;

use windows::core::{Interface, HSTRING, PCWSTR, Result, w};
use windows::Win32::Data::Xml::XmlLite::{
    CreateXmlReader, DtdProcessing_Prohibit, IXmlReader, XmlNodeType, XmlNodeType_CDATA,
    XmlNodeType_Element, XmlNodeType_EndElement, XmlNodeType_Text, XmlNodeType_Whitespace,
    XmlReaderProperty_DtdProcessing, XmlReaderProperty_MaxElementDepth,
};
use windows::Win32::Foundation::{E_ABORT, E_INVALIDARG, S_FALSE};
use windows::Win32::Storage::Packaging::Opc::{
    IOpcFactory, IOpcPart, IOpcPartSet, OpcFactory, OPC_READ_DEFAULT, OPC_STREAM_IO_READ,
    OPC_URI_TARGET_MODE_INTERNAL,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
    STATFLAG_NONAME, STATSTG,
};

// 工作簿可能包含大量图片。只为需要读取的 XML 部件计算展开后的总大小。
const MAX_XML_BYTES: u64 = 48 * 1024 * 1024;

pub(super) fn with_mta<T>(read: impl FnOnce() -> Result<T>) -> Result<T> {
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            // SAFETY: 仅在本线程成功初始化后创建，所有 OPC 和 XmlLite 对象都在回调内释放。
            unsafe { CoUninitialize() };
        }
    }
    // SAFETY: 与 PDF 预览一样，后台工作线程不创建 Shell 项或 UI 对象。
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok()?;
    let _apartment = Apartment;
    read()
}

pub(super) struct Package<'a> {
    factory: IOpcFactory,
    parts: IOpcPartSet,
    remaining: u64,
    cancelled: &'a dyn Fn() -> bool,
}

impl<'a> Package<'a> {
    pub(super) fn open(path: &Path, cancelled: &'a dyn Fn() -> bool) -> Result<Self> {
        let path = HSTRING::from(path.as_os_str());
        // SAFETY: MTA 已初始化；输入是校验过的本地文件，工厂按只读模式打开。
        unsafe {
            let factory: IOpcFactory = CoCreateInstance(&OpcFactory, None, CLSCTX_INPROC_SERVER)?;
            let stream = factory.CreateStreamOnFile(&path, OPC_STREAM_IO_READ, ptr::null(), 0)?;
            let package = factory.ReadPackageFromStream(&stream, OPC_READ_DEFAULT)?;
            Ok(Self {
                factory,
                parts: package.GetPartSet()?,
                remaining: MAX_XML_BYTES,
                cancelled,
            })
        }
    }

    pub(super) fn part(&self, name: PCWSTR) -> Result<Option<IOpcPart>> {
        // SAFETY: 名称来自程序内的 NUL 结尾常量，部件由本包持有。
        unsafe {
            let uri = self.factory.CreatePartUri(name)?;
            if !self.parts.PartExists(&uri)?.as_bool() {
                return Ok(None);
            }
            self.parts.GetPart(&uri).map(Some)
        }
    }

    pub(super) fn related(&self, source: &IOpcPart, id: &str) -> Result<IOpcPart> {
        // 工作表和幻灯片重排后，文件名的序号不再代表显示顺序。只跟随包内关系。
        // SAFETY: 所有 URI 和关系均由同一线程的 OPC 接口返回，id 仅用于包内查询。
        unsafe {
            let rel = source.GetRelationshipSet()?.GetRelationship(&HSTRING::from(id))?;
            if rel.GetTargetMode()? != OPC_URI_TARGET_MODE_INTERNAL {
                return Err(E_INVALIDARG.into());
            }
            let target = rel.GetSourceUri()?.CombinePartUri(&rel.GetTargetUri()?)?;
            self.parts.GetPart(&target)
        }
    }

    pub(super) fn xml(&mut self, part: &IOpcPart) -> Result<Xml<'a>> {
        if (self.cancelled)() {
            return Err(E_ABORT.into());
        }
        // SAFETY: 不请求 STATSTG 文件名。按 IXmlReader 的 IID 接收一个拥有引用的接口，
        // SetInput 保留流。禁止 DTD，文档不能通过实体解析引入额外内容。
        unsafe {
            let stream = part.GetContentStream()?;
            let mut stat = STATSTG::default();
            stream.Stat(&mut stat, STATFLAG_NONAME)?;
            self.remaining = self.remaining.checked_sub(stat.cbSize).ok_or(E_INVALIDARG)?;
            let mut raw = ptr::null_mut();
            CreateXmlReader(&IXmlReader::IID, &mut raw, None)?;
            let reader = IXmlReader::from_raw(raw);
            reader.SetProperty(XmlReaderProperty_DtdProcessing.0 as u32, Some(DtdProcessing_Prohibit.0 as isize))?;
            reader.SetProperty(XmlReaderProperty_MaxElementDepth.0 as u32, Some(128))?;
            reader.SetInput(&stream)?;
            Ok(Xml { reader, pending_end: None, cancelled: self.cancelled })
        }
    }
}

pub(super) enum Node {
    Start(String),
    End(String),
    Text(String),
}

pub(super) struct Xml<'a> {
    reader: IXmlReader,
    pending_end: Option<String>,
    cancelled: &'a dyn Fn() -> bool,
}

impl Xml<'_> {
    pub(super) fn next(&mut self) -> Result<Option<Node>> {
        // XmlLite 对 <c/> 不再返回结束节点；补齐后空单元格不会吃掉后面的内容。
        if let Some(name) = self.pending_end.take() {
            return Ok(Some(Node::End(name)));
        }
        loop {
            if (self.cancelled)() {
                return Err(E_ABORT.into());
            }
            let mut kind = XmlNodeType::default();
            // SAFETY: Read 只写局部节点类型；S_FALSE 表示流结束。
            let hr = unsafe { self.reader.Read(Some(&mut kind)) };
            hr.ok()?;
            if hr == S_FALSE {
                return Ok(None);
            }
            if kind == XmlNodeType_Element {
                let name = self.string(true)?;
                // SAFETY: 当前节点是开始标签，读取属性之前查询空元素标志。
                if unsafe { self.reader.IsEmptyElement() }.as_bool() {
                    self.pending_end = Some(name.clone());
                }
                return Ok(Some(Node::Start(name)));
            }
            if kind == XmlNodeType_EndElement {
                return self.string(true).map(Node::End).map(Some);
            }
            if [XmlNodeType_Text, XmlNodeType_CDATA, XmlNodeType_Whitespace].contains(&kind) {
                return self.string(false).map(Node::Text).map(Some);
            }
        }
    }

    pub(super) fn attribute(&self, name: PCWSTR) -> Result<Option<String>> {
        self.attribute_ns(name, PCWSTR::null())
    }

    pub(super) fn relationship_id(&self) -> Result<String> {
        // 幻灯片同时有数值 id 和带关系命名空间的 r:id。前缀可变，必须按 URI 匹配。
        for ns in [
            w!("http://schemas.openxmlformats.org/officeDocument/2006/relationships"),
            w!("http://purl.oclc.org/ooxml/officeDocument/relationships"),
        ] {
            if let Some(id) = self.attribute_ns(w!("id"), ns)? {
                return Ok(id);
            }
        }
        Err(E_INVALIDARG.into())
    }

    fn attribute_ns(&self, name: PCWSTR, ns: PCWSTR) -> Result<Option<String>> {
        // SAFETY: 参数是宽字符串常量或空命名空间，取值后回到开始标签。
        unsafe {
            let hr = self.reader.MoveToAttributeByName(name, ns);
            hr.ok()?;
            if hr == S_FALSE {
                return Ok(None);
            }
            let value = self.string(false)?;
            self.reader.MoveToElement()?;
            Ok(Some(value))
        }
    }

    fn string(&self, local_name: bool) -> Result<String> {
        let mut ptr = PCWSTR::null();
        let mut len = 0;
        // SAFETY: 仅在移动读取器前访问 XmlLite 返回的 len 个 UTF-16 单元，并立即复制。
        unsafe {
            if local_name {
                self.reader.GetLocalName(&mut ptr, Some(&mut len))?;
            } else {
                self.reader.GetValue(&mut ptr, Some(&mut len))?;
            }
            if len == 0 {
                return Ok(String::new());
            }
            Ok(String::from_utf16_lossy(std::slice::from_raw_parts(ptr.0, len as usize)))
        }
    }
}
