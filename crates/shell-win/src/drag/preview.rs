//! 使用 Shell 文件图标合成透明拖影。拖放仍由 WinUI 的输入管线控制。

use cabin_core::id::EntryId;
use cabin_core::ports::IconBitmap;

use crate::{Job, ShellHost};

const CARD_EDGE: usize = 96;
const ICON_EDGE: usize = 72;
const STACK_OFFSET: usize = 5;
const ICON_WAIT_MS: u64 = 50;

// BGRA，保留资源管理器拖影的浅色半透明底板和蓝色计数牌。
const CARD: [u8; 4] = [253, 242, 227, 192];
const OUTLINE: [u8; 4] = [234, 205, 174, 200];
const BADGE: [u8; 4] = [196, 96, 0, 255];
const WHITE: [u8; 4] = [255; 4];

impl ShellHost {
    /// 按起拖的文件取系统图标，合成单项或多项拖影。
    /// 起拖期间只短暂等 Shell STA，Shell 忙时由调用方退回系统拖影。
    pub fn drag_preview(&self, anchor: &EntryId, count: usize) -> Option<IconBitmap> {
        let icon = self
            .call_with_timeout(ICON_WAIT_MS, |reply| Job::Icon {
                id: anchor.clone(),
                px: ICON_EDGE as u32,
                reply,
            })
            .ok()?;
        let icon = icon.bitmap;
        if icon.width == 0 || icon.height == 0 {
            return None;
        }
        Some(compose(icon, count))
    }
}

fn compose(icon: IconBitmap, count: usize) -> IconBitmap {
    let offset = if count > 1 { STACK_OFFSET } else { 0 };
    let edge = CARD_EDGE + offset;
    let mut pixels = vec![0; edge * edge * 4];
    if count > 1 {
        draw_card(&mut pixels, edge, offset, 0);
    }
    draw_card(&mut pixels, edge, 0, offset);

    let width = icon.width as usize;
    let height = icon.height as usize;
    let longest = width.max(height);
    let draw_width = (width * ICON_EDGE / longest).max(1);
    let draw_height = (height * ICON_EDGE / longest).max(1);
    let left = (CARD_EDGE - draw_width) / 2;
    let top = offset + (CARD_EDGE - draw_height) / 2;
    for y in 0..draw_height {
        for x in 0..draw_width {
            let source = ((y * height / draw_height) * width + x * width / draw_width) * 4;
            let target = ((top + y) * edge + left + x) * 4;
            blend(&mut pixels[target..target + 4], &icon.pixels[source..source + 4]);
        }
    }

    if count > 1 {
        draw_count(&mut pixels, edge, count);
    }
    IconBitmap {
        width: edge as u32,
        height: edge as u32,
        pixels,
    }
}

fn draw_card(pixels: &mut [u8], stride: usize, left: usize, top: usize) {
    for y in 0..CARD_EDGE {
        for x in 0..CARD_EDGE {
            let offset = ((top + y) * stride + left + x) * 4;
            let color = if x == 0 || x == CARD_EDGE - 1 || y == 0 || y == CARD_EDGE - 1 {
                OUTLINE
            } else {
                CARD
            };
            pixels[offset..offset + 4].copy_from_slice(&color);
        }
    }
}

// 计数牌只需要数字，以 3×5 点阵在小尺寸下保留清晰笔画。
const DIGITS: [[u8; 5]; 10] = [
    [0b111, 0b101, 0b101, 0b101, 0b111],
    [0b010, 0b110, 0b010, 0b010, 0b111],
    [0b111, 0b001, 0b111, 0b100, 0b111],
    [0b111, 0b001, 0b111, 0b001, 0b111],
    [0b101, 0b101, 0b111, 0b001, 0b001],
    [0b111, 0b100, 0b111, 0b001, 0b111],
    [0b111, 0b100, 0b111, 0b101, 0b111],
    [0b111, 0b001, 0b010, 0b010, 0b010],
    [0b111, 0b101, 0b111, 0b101, 0b111],
    [0b111, 0b101, 0b111, 0b001, 0b111],
];

fn draw_count(pixels: &mut [u8], stride: usize, count: usize) {
    let label = count.to_string();
    let scale = if label.len() <= 9 { 2 } else { 1 };
    let padding = 4;
    let width = (4 * label.len() - 1) * scale + 2 * padding;
    let height = 5 * scale + 2 * padding;
    let left = (CARD_EDGE - width) / 2;
    let top = (CARD_EDGE - height) / 2 + STACK_OFFSET;
    for y in 0..height {
        for x in 0..width {
            let offset = ((top + y) * stride + left + x) * 4;
            let edge = x == 0 || y == 0 || x == width - 1 || y == height - 1;
            pixels[offset..offset + 4].copy_from_slice(if edge { &WHITE } else { &BADGE });
        }
    }
    for (index, digit) in label.bytes().enumerate() {
        let glyph = DIGITS[(digit - b'0') as usize];
        for y in 0..5 * scale {
            for x in 0..3 * scale {
                if glyph[y / scale] & (1 << (2 - x / scale)) != 0 {
                    let row = top + padding + y;
                    let column = left + padding + 4 * scale * index + x;
                    let offset = (row * stride + column) * 4;
                    pixels[offset..offset + 4].copy_from_slice(&WHITE);
                }
            }
        }
    }
}

fn blend(target: &mut [u8], source: &[u8]) {
    let source_alpha = u32::from(source[3]);
    let target_weight = u32::from(target[3]) * (255 - source_alpha);
    let source_weight = source_alpha * 255;
    let weight = source_weight + target_weight;
    if weight == 0 {
        return;
    }
    for channel in 0..3 {
        let value = u32::from(source[channel]) * source_weight
            + u32::from(target[channel]) * target_weight;
        target[channel] = ((value + weight / 2) / weight) as u8;
    }
    target[3] = ((weight + 127) / 255) as u8;
}
