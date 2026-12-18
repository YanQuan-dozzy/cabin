//! Win10 功能区图标。较大的按钮使用有填色的图形，小按钮沿用相同配色。

use windows_reactor::{
    Border, Canvas, Color, Ellipse, FontIcon, HorizontalAlignment, Line, Thickness,
    VerticalAlignment, View,
};

use crate::{IconRef, Rgba, Tokens, color, glyph};

/// 分组按钮需要区分的图标含义。
#[derive(Clone, Copy, Debug)]
pub enum RibbonIcon {
    Symbol(IconRef),
    Folder,
    FolderTree,
    Computer,
    Calendar,
    History,
    Save,
    Close,
    MoveTo,
    CopyTo,
    Email,
    Archive,
    Disc,
    Print,
    Fax,
    Person,
    RemoveAccess,
    Security,
    SelectAll,
    SelectNone,
    InvertSelection,
    /// 音乐工具的「添加到播放列表」：三条列表线加一个加号。
    Playlist,
    /// 应用程序工具的「以管理员身份运行」：盾牌。
    Shield,
    /// 应用程序工具的「兼容性疑难解答」：扳手。
    Troubleshoot,
}

/// 使用同一画布在大、小功能区按钮内绘制图标。
pub fn ribbon_icon(icon: RibbonIcon, enabled: bool, edge: f64, tokens: &Tokens) -> View {
    let palette = tokens.palette;
    let outline = if enabled {
        palette.text_secondary
    } else {
        palette.text_disabled
    };
    let pigment = match icon {
        RibbonIcon::Folder
        | RibbonIcon::FolderTree
        | RibbonIcon::MoveTo
        | RibbonIcon::CopyTo
        | RibbonIcon::Archive
        | RibbonIcon::Symbol(IconRef::Open | IconRef::Folder | IconRef::New) => palette.folder_icon,
        RibbonIcon::Close | RibbonIcon::Symbol(IconRef::Delete | IconRef::Hide)
            if tokens.scheme.is_dark() => {
            Rgba::rgb(0xF1, 0x92, 0x86)
        }
        RibbonIcon::Close | RibbonIcon::Symbol(IconRef::Delete | IconRef::Hide) => {
            Rgba::rgb(0xAA, 0x41, 0x3A)
        }
        _ => palette.focus,
    };
    let (pigment, tint) = if tokens.high_contrast {
        (outline, Rgba::argb(0, 0, 0, 0))
    } else {
        let wash = if enabled {
            pigment
        } else {
            mix(pigment, palette.ribbon, 35)
        };
        (wash, mix(wash, palette.ribbon, 25))
    };
    let frame = Artwork {
        scale: edge / 20.0,
        stroke: tokens.hairline_width * edge / 20.0,
        outline: color(outline),
        pigment: color(pigment),
        tint: color(tint),
        paper: color(palette.ribbon),
    };
    let line = |from, to| frame.line(from, to, frame.outline);
    let mark = |from, to| frame.line(from, to, frame.pigment);

    let children = match icon {
        RibbonIcon::Folder | RibbonIcon::MoveTo | RibbonIcon::CopyTo => {
            let mut folder = vec![
                frame.panel([2.0, 3.8, 7.0, 5.0]),
                frame.panel([2.0, 6.5, 16.0, 10.5]),
            ];
            if matches!(icon, RibbonIcon::MoveTo | RibbonIcon::CopyTo) {
                folder.extend([
                    line([5.5, 11.8], [14.4, 11.8]),
                    line([12.0, 9.3], [14.4, 11.8]),
                    line([14.4, 11.8], [12.0, 14.3]),
                ]);
                if matches!(icon, RibbonIcon::CopyTo) {
                    folder.push(line([7.7, 9.3], [7.7, 14.3]));
                }
            }
            folder
        }
        RibbonIcon::FolderTree => vec![
            frame.panel([2.0, 2.8, 5.2, 4.0]),
            frame.panel([2.0, 5.3, 11.0, 7.3]),
            frame.panel([7.0, 8.3, 5.2, 3.9]),
            frame.panel([7.0, 10.5, 11.0, 7.0]),
        ],
        RibbonIcon::Computer => vec![
            frame.panel([2.0, 3.0, 16.0, 10.7]),
            line([10.0, 13.7], [10.0, 17.0]),
            line([6.5, 17.0], [13.5, 17.0]),
        ],
        RibbonIcon::Calendar => vec![
            frame.rect([2.5, 4.0, 15.0, 13.4], frame.paper),
            frame.rect([2.5, 4.0, 15.0, 4.2], frame.tint),
            line([6.5, 2.4], [6.5, 6.4]),
            line([13.5, 2.4], [13.5, 6.4]),
            line([5.4, 11.3], [14.6, 11.3]),
            line([5.4, 14.4], [12.1, 14.4]),
        ],
        RibbonIcon::History => vec![
            frame.disc([4.1, 4.1, 13.1], frame.tint),
            line([10.6, 7.1], [10.6, 10.8]),
            line([10.6, 10.8], [13.7, 12.3]),
            line([2.9, 2.9], [2.9, 8.0]),
            line([2.9, 8.0], [7.8, 8.0]),
        ],
        RibbonIcon::Save => vec![
            frame.panel([3.1, 2.6, 13.8, 14.8]),
            frame.rect([6.2, 2.6, 7.6, 4.2], frame.paper),
            frame.rect([5.8, 10.0, 8.4, 7.4], frame.paper),
            line([7.7, 12.5], [12.3, 12.5]),
        ],
        RibbonIcon::Close => {
            // 关闭搜索用独立的交叉符号，便于与删除文件区分。
            let arm = |from: [f64; 2], to: [f64; 2]| {
                Line::new()
                    .x1(from[0] * frame.scale)
                    .x2(to[0] * frame.scale)
                    .y1(from[1] * frame.scale)
                    .y2(to[1] * frame.scale)
                    .stroke(frame.pigment)
                    .stroke_thickness(frame.stroke * 2.0)
                    .into()
            };
            vec![arm([4.3, 4.3], [15.7, 15.7]), arm([15.7, 4.3], [4.3, 15.7])]
        }
        RibbonIcon::Email => vec![
            frame.panel([1.7, 4.5, 16.6, 11.0]),
            line([2.1, 5.3], [10.0, 11.6]),
            line([10.0, 11.6], [17.9, 5.3]),
        ],
        RibbonIcon::Archive => vec![
            frame.panel([4.1, 2.0, 11.8, 16.0]),
            line([9.3, 2.5], [9.3, 11.4]),
            line([10.5, 4.0], [12.0, 4.0]),
            line([10.5, 6.4], [12.0, 6.4]),
            line([10.5, 8.8], [12.0, 8.8]),
            frame.panel([7.7, 11.3, 3.2, 3.9]),
        ],
        RibbonIcon::Disc => vec![
            frame.disc([2.0, 2.0, 16.0], frame.tint),
            frame.disc([8.0, 8.0, 4.0], color(palette.ribbon)),
            mark([10.0, 6.0], [10.0, 3.8]),
            mark([13.7, 12.6], [15.5, 14.0]),
        ],
        RibbonIcon::Print | RibbonIcon::Fax => {
            let mut device = vec![
                frame.rect([5.1, 2.3, 9.8, 7.0], frame.paper),
                frame.panel([2.0, 6.8, 16.0, 8.3]),
                frame.rect([5.1, 11.7, 9.8, 6.2], frame.paper),
                line([7.3, 14.3], [12.5, 14.3]),
            ];
            if matches!(icon, RibbonIcon::Fax) {
                device.push(mark([4.0, 9.1], [7.6, 9.1]));
                device.push(mark([9.3, 9.1], [11.0, 9.1]));
            } else {
                device.push(mark([14.0, 9.1], [16.0, 9.1]));
            }
            device
        }
        RibbonIcon::Person | RibbonIcon::RemoveAccess => {
            let mut person = vec![
                frame.disc([5.1, 2.5, 6.4], frame.tint),
                frame.panel([2.7, 10.8, 11.2, 6.6]),
            ];
            if matches!(icon, RibbonIcon::RemoveAccess) {
                person.push(frame.disc([10.8, 9.8, 7.3], frame.paper));
                person.push(mark([12.3, 13.5], [16.6, 13.5]));
            }
            person
        }
        RibbonIcon::Security => vec![
            line([6.5, 8.8], [6.5, 5.0]),
            line([6.5, 5.0], [8.1, 3.2]),
            line([8.1, 3.2], [11.9, 3.2]),
            line([11.9, 3.2], [13.5, 5.0]),
            line([13.5, 5.0], [13.5, 8.8]),
            frame.panel([4.1, 8.7, 11.8, 8.8]),
            mark([10.0, 11.8], [10.0, 14.5]),
        ],
        RibbonIcon::Playlist => vec![
            line([3.0, 5.0], [13.5, 5.0]),
            line([3.0, 9.0], [13.5, 9.0]),
            line([3.0, 13.0], [9.0, 13.0]),
            mark([15.2, 11.4], [15.2, 17.0]),
            mark([12.4, 14.2], [18.0, 14.2]),
        ],
        RibbonIcon::Shield => {
            // 盾牌：上半平直、下半收成尖底；内画一枚对勾表示提权确认。
            let edge = [
                ([10.0, 2.0], [16.7, 4.4]),
                ([16.7, 4.4], [16.2, 10.4]),
                ([16.2, 10.4], [10.0, 18.0]),
                ([10.0, 18.0], [3.8, 10.4]),
                ([3.8, 10.4], [3.3, 4.4]),
                ([3.3, 4.4], [10.0, 2.0]),
            ];
            let mut shield: Vec<View> = edge.into_iter().map(|(from, to)| frame.line(from, to, frame.pigment)).collect();
            shield.push(frame.disc([5.0, 4.8, 10.0], frame.tint));
            shield.push(mark([6.6, 9.6], [9.1, 12.2]));
            shield.push(mark([9.1, 12.2], [13.4, 7.2]));
            shield
        }
        RibbonIcon::Troubleshoot => {
            // 扳手：斜柄 + 开口扳头，轮廓清楚，不依赖字体码位。
            vec![
                mark([4.2, 15.8], [11.2, 8.8]),
                mark([5.0, 15.0], [12.0, 8.0]),
                frame.disc([10.4, 1.8, 8.4], if enabled { frame.tint } else { frame.paper }),
                frame.rect([15.2, 6.2, 3.2, 3.2], frame.paper),
            ]
        }
        RibbonIcon::SelectAll | RibbonIcon::SelectNone | RibbonIcon::InvertSelection => {
            let squares = [[2.5, 2.5], [11.0, 2.5], [2.5, 11.0], [11.0, 11.0]];
            squares
                .into_iter()
                .enumerate()
                .map(|(index, [x, y])| {
                    let selected = matches!(icon, RibbonIcon::SelectAll)
                        || matches!(icon, RibbonIcon::InvertSelection) && (index == 0 || index == 3);
                    let fill = match (selected, tokens.high_contrast) {
                        (true, true) => frame.outline,
                        (true, false) => frame.tint,
                        (false, _) => frame.paper,
                    };
                    frame.rect([x, y, 6.5, 6.5], fill)
                })
                .collect()
        }
        RibbonIcon::Symbol(IconRef::Copy) => vec![
            frame.panel([7.2, 2.0, 9.3, 12.4]),
            frame.rect([3.5, 5.7, 9.3, 12.4], frame.paper),
            line([5.3, 10.0], [11.0, 10.0]),
            line([5.3, 13.0], [11.0, 13.0]),
        ],
        RibbonIcon::Symbol(IconRef::Paste) => vec![
            frame.panel([4.2, 4.0, 11.6, 13.7]),
            frame.rect([7.2, 2.1, 5.6, 4.1], frame.paper),
            line([6.7, 10.0], [13.3, 10.0]),
            line([6.7, 13.0], [13.3, 13.0]),
        ],
        RibbonIcon::Symbol(IconRef::Properties) => vec![
            frame.panel([4.0, 2.0, 12.0, 16.0]),
            line([7.0, 7.0], [9.2, 9.2]),
            line([9.2, 9.2], [13.0, 5.5]),
            line([7.0, 12.3], [13.0, 12.3]),
            line([7.0, 15.0], [13.0, 15.0]),
        ],
        RibbonIcon::Symbol(IconRef::Delete) => vec![
            frame.panel([3.0, 3.0, 14.0, 14.0]),
            mark([6.0, 6.0], [14.0, 14.0]),
            mark([14.0, 6.0], [6.0, 14.0]),
        ],
        RibbonIcon::Symbol(IconRef::Share) => vec![
            line([6.2, 10.0], [13.2, 5.5]),
            line([6.2, 10.0], [13.2, 14.5]),
            frame.disc([2.6, 7.4, 5.2], frame.tint),
            frame.disc([12.2, 2.3, 5.2], frame.tint),
            frame.disc([12.2, 12.5, 5.2], frame.tint),
        ],
        RibbonIcon::Symbol(symbol) => {
            // 暖色轮廓在浅底上需要加深，才能像有描边的彩色几何图标一样清楚。
            let foreground = if enabled && !tokens.high_contrast {
                mix(pigment, outline, 64)
            } else {
                outline
            };
            // 两种 Segoe 图标字体的步进略有差异，让图标按实际度量占宽，避免裁切末端。
            return Border::new()
                .min_width(edge)
                .min_height(edge)
                .vertical_alignment(VerticalAlignment::Center)
                .content(
                    FontIcon::new()
                        .glyph(glyph(symbol).mdl2.to_string())
                        .font_size(edge * 0.85)
                        .foreground(color(foreground))
                        .horizontal_alignment(HorizontalAlignment::Center)
                        .vertical_alignment(VerticalAlignment::Center),
                )
                .into();
        }
    };
    Canvas::new()
        .width(edge)
        .height(edge)
        .horizontal_alignment(HorizontalAlignment::Center)
        .vertical_alignment(VerticalAlignment::Center)
        .children(children)
        .into()
}

fn mix(ink: Rgba, background: Rgba, weight: u16) -> Rgba {
    let channel = |ink: u8, background: u8| {
        ((u16::from(ink) * weight + u16::from(background) * (100 - weight)) / 100) as u8
    };
    Rgba::rgb(
        channel(ink.r, background.r),
        channel(ink.g, background.g),
        channel(ink.b, background.b),
    )
}

struct Artwork {
    scale: f64,
    stroke: f64,
    outline: Color,
    pigment: Color,
    tint: Color,
    paper: Color,
}

impl Artwork {
    fn line(&self, [x1, y1]: [f64; 2], [x2, y2]: [f64; 2], ink: Color) -> View {
        Line::new()
            .x1(x1 * self.scale)
            .x2(x2 * self.scale)
            .y1(y1 * self.scale)
            .y2(y2 * self.scale)
            .stroke(ink)
            .stroke_thickness(self.stroke)
            .into()
    }

    fn rect(&self, [x, y, width, height]: [f64; 4], fill: Color) -> View {
        Border::new()
            .canvas_left(x * self.scale)
            .canvas_top(y * self.scale)
            .width(width * self.scale)
            .height(height * self.scale)
            .background(fill)
            .border_brush(self.outline)
            .border_thickness(Thickness::uniform(self.stroke))
            .into()
    }

    fn panel(&self, rect: [f64; 4]) -> View {
        self.rect(rect, self.tint)
    }

    fn disc(&self, [x, y, diameter]: [f64; 3], fill: Color) -> View {
        Ellipse::new()
            .canvas_left(x * self.scale)
            .canvas_top(y * self.scale)
            .width(diameter * self.scale)
            .height(diameter * self.scale)
            .fill(fill)
            .stroke(self.outline)
            .stroke_thickness(self.stroke)
            .into()
    }
}
