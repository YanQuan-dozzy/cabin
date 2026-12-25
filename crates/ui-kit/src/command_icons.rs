//! Win11 命令栏的线条图标，全部用同一个画布坐标系以统一视觉中心。

use cabin_core::view_mode::ViewMode;
use windows_reactor::{
    Border, Canvas, Color, CornerRadius, Ellipse, HorizontalAlignment, Line, Rectangle, Thickness,
    VerticalAlignment, View,
};

use crate::{Tokens, color};

/// 命令栏图标的语义，独立于菜单与 Ribbon 使用的字形表。
#[derive(Clone, Copy, Debug)]
pub enum CommandIcon {
    New,
    Cut,
    Copy,
    Paste,
    Rename,
    Share,
    Delete,
    Sort,
    GridView,
    GroupBy,
    NetworkPlace,
    Undo,
    Wrench,
    MoreOptions,
    NewTab,
    NewWindow,
    FormatDrive,
    Pin,
    /// 回收站「还原」：叠放的项目与回弯箭头。
    Restore,
    Filter,
    /// 「搜索选项」：放大镜加左下角的强调色小齿轮点，与普通筛选区分。
    SearchOptions,
    /// 「关闭搜索」：强调色交叉。
    CloseSearch,
    View,
    Tiles,
    Content,
    NavigationPane,
    Compact,
    ItemCheckboxes,
    FileExtensions,
    HiddenItems,
    More,
    Preview { active: bool },
    Details { active: bool },
    Wallpaper,
    ChevronDown,
}

impl CommandIcon {
    /// 主页的按钮与菜单共用两种布局图标。
    pub fn home_layout(mode: ViewMode) -> Self {
        match mode {
            ViewMode::Content => Self::Content,
            ViewMode::Tiles => Self::Tiles,
            _ => Self::View,
        }
    }
}

/// 用主题颜色绘制命令图标。原生线条与形状不经过 XAML 路径字符串转换。
pub fn command_icon(kind: CommandIcon, enabled: bool, tokens: &Tokens) -> View {
    let size = match kind {
        CommandIcon::ChevronDown => tokens.command_chevron_size,
        _ => tokens.command_icon_box,
    };
    let body = color(if enabled {
        tokens.palette.text_secondary
    } else {
        tokens.palette.text_disabled
    });
    let accent = if enabled && !tokens.high_contrast {
        color(tokens.palette.focus)
    } else {
        body
    };
    let frame = IconFrame {
        scale: size / 20.0,
        stroke: tokens.hairline_width * 1.35,
    };
    let line = |from, to| frame.line(from, to, body);
    let mark = |from, to| frame.line(from, to, accent);

    let shapes = match kind {
        CommandIcon::New => vec![
            frame.ring([1.5, 1.5], 17.0, body),
            mark([5.6, 10.0], [14.4, 10.0]),
            mark([10.0, 5.6], [10.0, 14.4]),
        ],
        CommandIcon::Cut => vec![
            frame.ring([2.5, 12.5], 5.0, body),
            frame.ring([12.5, 12.5], 5.0, body),
            line([6.8, 13.6], [15.5, 2.6]),
            line([13.2, 13.6], [4.5, 2.6]),
            frame.dot([10.0, 9.6], 2.3, accent),
        ],
        CommandIcon::Copy => vec![
            line([7.0, 5.0], [7.0, 2.6]),
            line([7.0, 2.6], [16.9, 2.6]),
            line([16.9, 2.6], [16.9, 13.6]),
            line([16.9, 13.6], [14.5, 13.6]),
            frame.outline([2.5, 6.0, 10.8, 11.8], 1.5, accent),
        ],
        CommandIcon::Paste => vec![
            line([7.0, 4.5], [4.1, 4.5]),
            line([4.1, 4.5], [4.1, 17.5]),
            line([4.1, 17.5], [15.9, 17.5]),
            line([15.9, 17.5], [15.9, 4.5]),
            line([15.9, 4.5], [13.0, 4.5]),
            frame.outline([7.0, 2.0, 6.0, 4.5], 1.0, accent),
            line([7.2, 10.4], [12.8, 10.4]),
            line([7.2, 13.6], [11.6, 13.6]),
        ],
        CommandIcon::Rename => vec![
            frame.outline([1.5, 4.5, 17.0, 11.0], 2.0, body),
            line([4.5, 12.7], [7.3, 7.1]),
            line([7.3, 7.1], [10.1, 12.7]),
            line([5.5, 10.9], [9.1, 10.9]),
            mark([13.9, 7.0], [13.9, 13.0]),
            mark([12.4, 7.0], [15.4, 7.0]),
            mark([12.4, 13.0], [15.4, 13.0]),
        ],
        CommandIcon::Share => vec![
            line([6.2, 6.4], [2.9, 6.4]),
            line([2.9, 6.4], [2.9, 16.8]),
            line([2.9, 16.8], [16.6, 16.8]),
            line([16.6, 16.8], [16.6, 12.5]),
            mark([7.0, 12.4], [10.2, 7.1]),
            mark([10.2, 7.1], [17.7, 7.1]),
            mark([14.0, 3.4], [17.7, 7.1]),
            mark([17.7, 7.1], [14.0, 10.8]),
        ],
        CommandIcon::Delete => vec![
            line([3.6, 5.0], [16.4, 5.0]),
            line([8.0, 2.5], [12.0, 2.5]),
            line([5.1, 7.3], [6.0, 17.5]),
            line([6.0, 17.5], [14.0, 17.5]),
            line([14.0, 17.5], [14.9, 7.3]),
            line([8.5, 8.6], [8.5, 14.3]),
            line([11.5, 8.6], [11.5, 14.3]),
        ],
        CommandIcon::Sort => vec![
            line([5.8, 3.7], [5.8, 16.3]),
            line([2.5, 7.0], [5.8, 3.7]),
            line([5.8, 3.7], [9.1, 7.0]),
            mark([14.2, 3.7], [14.2, 16.3]),
            mark([10.9, 13.0], [14.2, 16.3]),
            mark([14.2, 16.3], [17.5, 13.0]),
        ],
        CommandIcon::GridView => vec![
            frame.outline([1.5, 1.5, 6.5, 6.5], 2.0, body),
            frame.outline([12.0, 1.5, 6.5, 6.5], 2.0, body),
            frame.outline([1.5, 12.0, 6.5, 6.5], 2.0, body),
            frame.outline([12.0, 12.0, 6.5, 6.5], 2.0, body),
        ],
        CommandIcon::GroupBy => {
            let mut parts = Vec::new();
            for y in [2.0, 12.0] {
                parts.extend(frame.lines(&[
                    [5.0, y], [2.8, y], [2.0, y + 1.0], [2.0, y + 5.0], [2.8, y + 6.0], [5.0, y + 6.0],
                ], accent));
                parts.push(line([7.0, y + 1.0], [18.5, y + 1.0]));
                parts.push(line([7.0, y + 5.0], [18.5, y + 5.0]));
            }
            parts
        }
        CommandIcon::NetworkPlace => vec![
            frame.outline([1.0, 1.0, 14.0, 10.0], 2.0, body),
            line([17.5, 4.0], [17.5, 12.0]), line([17.5, 12.0], [16.5, 13.0]),
            line([16.5, 13.0], [5.0, 13.0]), line([10.0, 13.0], [10.0, 15.0]),
            line([0.5, 17.0], [7.0, 17.0]), line([13.0, 17.0], [19.5, 17.0]),
            frame.outline([6.5, 15.0, 7.0, 4.5], 1.5, accent),
        ],
        CommandIcon::Undo => {
            let mut parts = frame.lines(&[
                [3.0, 7.0], [9.0, 2.0], [11.5, 1.0], [14.5, 1.0], [17.0, 2.5],
                [18.0, 5.0], [18.0, 7.5], [17.0, 9.5], [5.5, 19.0],
            ], accent);
            parts.extend(frame.lines(&[[3.0, 1.0], [3.0, 7.0], [9.0, 7.0]], accent));
            parts
        }
        CommandIcon::Wrench => frame.lines(&[
            [18.0, 3.5], [14.5, 7.0], [12.5, 6.5], [12.0, 4.5], [15.5, 1.0],
            [12.0, 1.0], [9.5, 2.5], [8.5, 5.0], [8.5, 8.0], [1.0, 15.5],
            [1.0, 18.0], [2.0, 19.0], [4.5, 19.0], [12.0, 11.5], [15.0, 11.5],
            [17.5, 10.0], [19.0, 7.5], [19.0, 4.5], [18.0, 3.5],
        ], body),
        CommandIcon::NewTab => {
            let mut parts = vec![
                frame.outline([4.0, 1.5, 14.5, 14.5], 2.5, body),
                mark([8.0, 12.0], [14.5, 5.5]), mark([9.0, 5.5], [14.5, 5.5]),
                mark([14.5, 5.5], [14.5, 11.0]),
            ];
            parts.extend(frame.lines(&[
                [4.0, 4.0], [2.5, 4.0], [1.5, 5.0], [1.5, 17.0], [3.0, 18.5],
                [15.0, 18.5], [16.0, 17.5], [16.0, 16.0],
            ], body));
            parts
        }
        CommandIcon::NewWindow | CommandIcon::MoreOptions => {
            let mut parts = frame.lines(&[
                [9.0, 2.0], [4.0, 2.0], [2.0, 4.0], [2.0, 16.0], [4.0, 18.0],
                [16.0, 18.0], [18.0, 16.0], [18.0, 11.0],
            ], body);
            parts.extend(frame.lines(&[[12.0, 2.0], [18.0, 2.0], [18.0, 8.0]], accent));
            if matches!(kind, CommandIcon::MoreOptions) {
                parts.push(mark([11.5, 8.5], [18.0, 2.0]));
                parts.extend(frame.lines(&[[2.0, 10.0], [8.0, 10.0], [10.0, 12.0], [10.0, 18.0]], body));
            } else {
                parts.push(mark([9.0, 11.0], [18.0, 2.0]));
            }
            parts
        }
        CommandIcon::FormatDrive => {
            let mut parts = vec![
                frame.outline([0.5, 10.0, 19.0, 7.5], 2.0, body),
                frame.dot([15.5, 13.8], 1.7, body),
                frame.ring([6.0, 3.0], 9.0, accent),
                mark([6.0, 3.5], [10.0, 3.5]),
            ];
            parts.extend(frame.lines(&[[7.5, 0.5], [4.5, 3.5], [7.5, 6.5]], accent));
            parts
        }
        CommandIcon::Pin => {
            let mut parts = frame.lines(&[
                [1.8, 9.5], [8.0, 7.0], [10.5, 1.3], [12.0, 1.0], [19.0, 8.0],
                [18.7, 9.5], [13.0, 12.0], [10.5, 18.2], [1.8, 9.5],
            ], accent);
            parts.push(line([0.5, 19.5], [6.0, 14.0]));
            parts
        }
        CommandIcon::Restore => vec![
            line([6.0, 1.5], [14.0, 1.5]),
            line([14.0, 1.5], [16.0, 3.5]),
            line([16.0, 3.5], [16.0, 14.0]),
            line([16.0, 14.0], [14.0, 16.0]),
            line([14.0, 16.0], [4.0, 16.0]),
            line([18.5, 5.0], [18.5, 16.5]),
            line([18.5, 16.5], [16.5, 18.5]),
            line([16.5, 18.5], [7.0, 18.5]),
            mark([5.0, 3.0], [1.8, 6.0]),
            mark([1.8, 6.0], [5.0, 9.0]),
            mark([2.0, 6.0], [10.0, 6.0]),
            mark([10.0, 6.0], [12.0, 8.0]),
            mark([12.0, 8.0], [12.0, 11.0]),
            mark([12.0, 11.0], [10.0, 13.0]),
            mark([10.0, 13.0], [4.0, 13.0]),
        ],
        CommandIcon::Filter => frame.lines(&[
            [1.0, 2.5], [19.0, 2.5], [12.0, 10.5], [12.0, 18.0],
            [8.0, 16.0], [8.0, 10.5], [1.0, 2.5],
        ], body),
        CommandIcon::SearchOptions => vec![
            frame.ring([4.5, 3.0], 10.0, body),
            line([12.4, 10.9], [17.2, 15.7]),
            frame.ring([2.2, 13.6], 4.4, accent),
        ],
        CommandIcon::CloseSearch => vec![
            mark([4.6, 4.6], [15.4, 15.4]),
            mark([15.4, 4.6], [4.6, 15.4]),
        ],
        CommandIcon::View => vec![
            line([1.0, 4.3], [19.0, 4.3]),
            line([1.0, 8.1], [19.0, 8.1]),
            line([1.0, 11.9], [19.0, 11.9]),
            line([1.0, 15.7], [19.0, 15.7]),
        ],
        CommandIcon::Tiles => vec![
            frame.outline([0.5, 2.5, 7.5, 6.0], 2.0, body),
            frame.outline([0.5, 11.5, 7.5, 6.0], 2.0, body),
            line([10.5, 4.5], [19.5, 4.5]),
            line([10.5, 13.5], [19.5, 13.5]),
        ],
        CommandIcon::Content => vec![
            frame.outline([1.0, 1.0, 6.0, 5.0], 1.8, body),
            frame.outline([1.0, 7.5, 6.0, 5.0], 1.8, body),
            frame.outline([1.0, 14.0, 6.0, 5.0], 1.8, body),
            line([9.5, 3.0], [18.5, 3.0]),
            line([9.5, 9.5], [17.0, 9.5]),
            line([9.5, 16.0], [18.5, 16.0]),
        ],
        CommandIcon::NavigationPane => vec![
            frame.outline([0.5, 2.5, 19.0, 15.0], 3.0, body),
            frame.outline([0.5, 2.5, 7.5, 15.0], 2.0, accent),
        ],
        CommandIcon::Compact => vec![
            mark([4.5, 0.5], [4.5, 7.5]),
            mark([1.0, 4.0], [4.5, 7.5]),
            mark([4.5, 7.5], [8.0, 4.0]),
            mark([4.5, 19.5], [4.5, 12.5]),
            mark([1.0, 16.0], [4.5, 12.5]),
            mark([4.5, 12.5], [8.0, 16.0]),
            line([11.0, 4.0], [19.5, 4.0]),
            line([11.0, 8.0], [19.5, 8.0]),
            line([11.0, 12.0], [19.5, 12.0]),
            line([11.0, 16.0], [19.5, 16.0]),
        ],
        CommandIcon::ItemCheckboxes => {
            let tick = color(tokens.palette.menu_background);
            vec![
                frame.outline([0.5, 1.0, 10.0, 7.0], 2.0, body),
                frame.fill([1.0, 5.0, 9.0, 4.0], tick),
                frame.outline([0.5, 4.0, 18.0, 14.0], 2.0, body),
                frame.fill([7.5, 8.0, 12.5, 12.0], tick),
                frame.fill([8.5, 9.0, 11.0, 10.5], accent),
                frame.line([10.5, 14.0], [13.0, 16.5], tick),
                frame.line([13.0, 16.5], [17.5, 11.5], tick),
            ]
        }
        CommandIcon::FileExtensions => {
            let mut page = frame.lines(&[
                [3.5, 1.0], [11.5, 1.0], [17.0, 6.5], [17.0, 19.0],
                [3.5, 19.0], [3.5, 1.0],
            ], body);
            page.extend([
                line([11.5, 1.0], [11.5, 6.5]),
                line([11.5, 6.5], [17.0, 6.5]),
                mark([6.0, 8.5], [9.0, 8.5]),
                mark([7.5, 8.5], [7.5, 16.5]),
                mark([6.0, 16.5], [9.0, 16.5]),
            ]);
            page
        }
        CommandIcon::HiddenItems => {
            let mut eye = frame.lines(&[
                [0.5, 10.5], [2.0, 7.0], [5.5, 4.5], [10.0, 3.5],
                [14.5, 4.5], [18.0, 7.0], [19.5, 10.5],
            ], body);
            eye.push(frame.ring([6.0, 7.0], 8.0, body));
            eye
        }
        CommandIcon::More => vec![
            frame.dot([4.8, 10.0], 2.3, body),
            frame.dot([10.0, 10.0], 2.3, body),
            frame.dot([15.2, 10.0], 2.3, body),
        ],
        CommandIcon::Preview { active } => {
            let mut panes = vec![
                frame.outline([1.5, 4.0, 17.0, 12.0], 1.8, body),
                mark([12.1, 4.5], [12.1, 15.5]),
            ];
            if active {
                let fill = if enabled && !tokens.high_contrast {
                    color(tokens.palette.row_selected)
                } else {
                    body
                };
                panes.push(frame.fill([13.2, 5.5, 3.9, 9.0], fill));
            }
            panes
        }
        CommandIcon::Details { active } => {
            let detail_ink = if active { accent } else { body };
            vec![
                frame.outline([1.5, 4.0, 17.0, 12.0], 1.8, body),
                frame.line([12.0, 4.5], [12.0, 15.5], detail_ink),
                mark([13.6, 7.5], [16.8, 7.5]),
                mark([13.6, 10.0], [16.8, 10.0]),
                mark([13.6, 12.5], [16.8, 12.5]),
            ]
        }
        CommandIcon::Wallpaper => vec![
            frame.outline([1.5, 2.5, 17.0, 12.0], 2.0, body),
            line([7.0, 17.5], [13.0, 17.5]),
            mark([4.5, 11.5], [8.0, 7.5]),
            mark([8.0, 7.5], [11.0, 10.5]),
            mark([11.0, 10.5], [13.0, 8.5]),
            mark([13.0, 8.5], [15.5, 11.5]),
            frame.dot([13.8, 6.1], 1.8, accent),
        ],
        CommandIcon::ChevronDown => vec![
            line([3.0, 7.2], [10.0, 14.2]),
            line([10.0, 14.2], [17.0, 7.2]),
        ],
    };
    Canvas::new()
        .width(size)
        .height(size)
        .horizontal_alignment(HorizontalAlignment::Center)
        .vertical_alignment(VerticalAlignment::Center)
        .children(shapes)
        .into()
}

struct IconFrame {
    scale: f64,
    stroke: f64,
}

impl IconFrame {
    fn lines(&self, points: &[[f64; 2]], ink: Color) -> Vec<View> {
        points.windows(2).map(|pair| self.line(pair[0], pair[1], ink)).collect()
    }

    fn line(&self, [x1, y1]: [f64; 2], [x2, y2]: [f64; 2], ink: Color) -> View {
        Line::new()
            .x1(x1 * self.scale)
            .y1(y1 * self.scale)
            .x2(x2 * self.scale)
            .y2(y2 * self.scale)
            .stroke(ink)
            .stroke_thickness(self.stroke)
            .into()
    }

    fn outline(&self, [x, y, width, height]: [f64; 4], radius: f64, ink: Color) -> View {
        Border::new()
            .canvas_left(x * self.scale)
            .canvas_top(y * self.scale)
            .width(width * self.scale)
            .height(height * self.scale)
            .border_brush(ink)
            .border_thickness(Thickness::uniform(self.stroke))
            .corner_radius(CornerRadius::uniform(radius * self.scale))
            .into()
    }

    fn fill(&self, [x, y, width, height]: [f64; 4], ink: Color) -> View {
        Rectangle::new()
            .canvas_left(x * self.scale)
            .canvas_top(y * self.scale)
            .width(width * self.scale)
            .height(height * self.scale)
            .fill(ink)
            .into()
    }

    fn ring(&self, [x, y]: [f64; 2], diameter: f64, ink: Color) -> View {
        Ellipse::new()
            .canvas_left(x * self.scale)
            .canvas_top(y * self.scale)
            .width(diameter * self.scale)
            .height(diameter * self.scale)
            .stroke(ink)
            .stroke_thickness(self.stroke)
            .into()
    }

    fn dot(&self, [x, y]: [f64; 2], diameter: f64, ink: Color) -> View {
        Ellipse::new()
            .canvas_left((x - diameter / 2.0) * self.scale)
            .canvas_top((y - diameter / 2.0) * self.scale)
            .width(diameter * self.scale)
            .height(diameter * self.scale)
            .fill(ink)
            .into()
    }
}
