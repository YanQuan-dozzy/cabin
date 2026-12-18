#!/usr/bin/env python3
"""生成 fixtures 用的合成 JPEG 素材（仅依赖 Python 标准库，输出确定）。

用法：
    python3 fixtures/make-fixture-images.py <FT-Fixture 目录>

所有图片都由代码画出（渐变、几何色块），不复用系统壁纸或其它外部图片，
因此可以安全地提交进仓库。画出的尺寸是固定的：测试依赖
`照片-01.jpg` 为 1024×768。
"""

import math
import struct
import sys
from pathlib import Path

# ---------------------------------------------------------------------------
# 最小 baseline JPEG 编码器（4:2:0，标准量化表与 Huffman 表）
# ---------------------------------------------------------------------------

ZIGZAG = [
    0, 1, 8, 16, 9, 2, 3, 10,
    17, 24, 32, 25, 18, 11, 4, 5,
    12, 19, 26, 33, 40, 48, 41, 34,
    27, 20, 13, 6, 7, 14, 21, 28,
    35, 42, 49, 56, 57, 50, 43, 36,
    29, 22, 15, 23, 30, 37, 44, 51,
    58, 59, 52, 45, 38, 31, 39, 46,
    53, 60, 61, 54, 47, 55, 62, 63,
]

QUANT_LUMA = [
    16, 11, 10, 16, 24, 40, 51, 61,
    12, 12, 14, 19, 26, 58, 60, 55,
    14, 13, 16, 24, 40, 57, 69, 56,
    14, 17, 22, 29, 51, 87, 80, 62,
    18, 22, 37, 56, 68, 109, 103, 77,
    24, 35, 55, 64, 81, 104, 113, 92,
    49, 64, 78, 87, 103, 121, 120, 101,
    72, 92, 95, 98, 112, 100, 103, 99,
]

QUANT_CHROMA = [
    17, 18, 24, 47, 99, 99, 99, 99,
    18, 21, 26, 66, 99, 99, 99, 99,
    24, 26, 56, 99, 99, 99, 99, 99,
    47, 66, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99, 99, 99, 99, 99,
]

DC_LUMA_BITS = [0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0]
DC_LUMA_VALS = list(range(12))
AC_LUMA_BITS = [0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1, 125]
AC_LUMA_VALS = [
    0x01, 0x02, 0x03, 0x00, 0x04, 0x11, 0x05, 0x12,
    0x21, 0x31, 0x41, 0x06, 0x13, 0x51, 0x61, 0x07,
    0x22, 0x71, 0x14, 0x32, 0x81, 0x91, 0xA1, 0x08,
    0x23, 0x42, 0xB1, 0xC1, 0x15, 0x52, 0xD1, 0xF0,
    0x24, 0x33, 0x62, 0x72, 0x82, 0x09, 0x0A, 0x16,
    0x17, 0x18, 0x19, 0x1A, 0x25, 0x26, 0x27, 0x28,
    0x29, 0x2A, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39,
    0x3A, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49,
    0x4A, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59,
    0x5A, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69,
    0x6A, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79,
    0x7A, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89,
    0x8A, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98,
    0x99, 0x9A, 0xA2, 0xA3, 0xA4, 0xA5, 0xA6, 0xA7,
    0xA8, 0xA9, 0xAA, 0xB2, 0xB3, 0xB4, 0xB5, 0xB6,
    0xB7, 0xB8, 0xB9, 0xBA, 0xC2, 0xC3, 0xC4, 0xC5,
    0xC6, 0xC7, 0xC8, 0xC9, 0xCA, 0xD2, 0xD3, 0xD4,
    0xD5, 0xD6, 0xD7, 0xD8, 0xD9, 0xDA, 0xE1, 0xE2,
    0xE3, 0xE4, 0xE5, 0xE6, 0xE7, 0xE8, 0xE9, 0xEA,
    0xF1, 0xF2, 0xF3, 0xF4, 0xF5, 0xF6, 0xF7, 0xF8,
    0xF9, 0xFA,
]
DC_CHROMA_BITS = [0, 3, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0]
DC_CHROMA_VALS = list(range(12))
AC_CHROMA_BITS = [0, 2, 1, 2, 4, 4, 3, 4, 7, 5, 4, 4, 0, 1, 2, 119]
AC_CHROMA_VALS = [
    0x00, 0x01, 0x02, 0x03, 0x11, 0x04, 0x05, 0x21,
    0x31, 0x06, 0x12, 0x41, 0x51, 0x07, 0x61, 0x71,
    0x13, 0x22, 0x32, 0x81, 0x08, 0x14, 0x42, 0x91,
    0xA1, 0xB1, 0xC1, 0x09, 0x23, 0x33, 0x52, 0xF0,
    0x15, 0x62, 0x72, 0xD1, 0x0A, 0x16, 0x24, 0x34,
    0xE1, 0x25, 0xF1, 0x17, 0x18, 0x19, 0x1A, 0x26,
    0x27, 0x28, 0x29, 0x2A, 0x35, 0x36, 0x37, 0x38,
    0x39, 0x3A, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48,
    0x49, 0x4A, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58,
    0x59, 0x5A, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68,
    0x69, 0x6A, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78,
    0x79, 0x7A, 0x82, 0x83, 0x84, 0x85, 0x86, 0x87,
    0x88, 0x89, 0x8A, 0x92, 0x93, 0x94, 0x95, 0x96,
    0x97, 0x98, 0x99, 0x9A, 0xA2, 0xA3, 0xA4, 0xA5,
    0xA6, 0xA7, 0xA8, 0xA9, 0xAA, 0xB2, 0xB3, 0xB4,
    0xB5, 0xB6, 0xB7, 0xB8, 0xB9, 0xBA, 0xC2, 0xC3,
    0xC4, 0xC5, 0xC6, 0xC7, 0xC8, 0xC9, 0xCA, 0xD2,
    0xD3, 0xD4, 0xD5, 0xD6, 0xD7, 0xD8, 0xD9, 0xDA,
    0xE2, 0xE3, 0xE4, 0xE5, 0xE6, 0xE7, 0xE8, 0xE9,
    0xEA, 0xF2, 0xF3, 0xF4, 0xF5, 0xF6, 0xF7, 0xF8,
    0xF9, 0xFA,
]


def _build_huffman(bits, vals):
    codes = {}
    code = 0
    index = 0
    for length in range(1, 17):
        for _ in range(bits[length - 1]):
            codes[vals[index]] = (code, length)
            code += 1
            index += 1
        code <<= 1
    return codes


DC_LUMA = _build_huffman(DC_LUMA_BITS, DC_LUMA_VALS)
AC_LUMA = _build_huffman(AC_LUMA_BITS, AC_LUMA_VALS)
DC_CHROMA = _build_huffman(DC_CHROMA_BITS, DC_CHROMA_VALS)
AC_CHROMA = _build_huffman(AC_CHROMA_BITS, AC_CHROMA_VALS)

_COS = [[math.cos((2 * x + 1) * u * math.pi / 16.0) for x in range(8)] for u in range(8)]
_DCT = [[(_COS[u][x] * (math.sqrt(1.0 / 8.0) if u == 0 else 0.5)) for x in range(8)] for u in range(8)]


def _scaled_quant(base, quality):
    if quality >= 50:
        scale = 200 - 2 * quality
    else:
        scale = 5000 // quality
    return [max(1, min(255, (v * scale + 50) // 100)) for v in base]


class _BitWriter:
    def __init__(self):
        self.data = bytearray()
        self.buf = 0
        self.count = 0

    def write(self, value, length):
        for shift in range(length - 1, -1, -1):
            self.buf = (self.buf << 1) | ((value >> shift) & 1)
            self.count += 1
            if self.count == 8:
                self.data.append(self.buf)
                if self.buf == 0xFF:
                    self.data.append(0x00)
                self.buf = 0
                self.count = 0

    def flush(self):
        if self.count:
            self.buf <<= 8 - self.count
            self.data.append(self.buf)
            if self.buf == 0xFF:
                self.data.append(0x00)
            self.buf = 0
            self.count = 0
        return self.data


def _fdct(block):
    tmp = [0.0] * 64
    for y in range(8):
        b = y * 8
        r0, r1, r2, r3, r4, r5, r6, r7 = block[b:b + 8]
        for u in range(8):
            c = _DCT[u]
            tmp[b + u] = (
                c[0] * r0 + c[1] * r1 + c[2] * r2 + c[3] * r3
                + c[4] * r4 + c[5] * r5 + c[6] * r6 + c[7] * r7
            )
    out = [0.0] * 64
    for x in range(8):
        t0 = tmp[x]
        t1 = tmp[8 + x]
        t2 = tmp[16 + x]
        t3 = tmp[24 + x]
        t4 = tmp[32 + x]
        t5 = tmp[40 + x]
        t6 = tmp[48 + x]
        t7 = tmp[56 + x]
        for v in range(8):
            c = _DCT[v]
            out[v * 8 + x] = (
                c[0] * t0 + c[1] * t1 + c[2] * t2 + c[3] * t3
                + c[4] * t4 + c[5] * t5 + c[6] * t6 + c[7] * t7
            )
    return out


def _write_block(bw, samples, comp, qtable, prev_dc):
    """samples: 64 个以 128 为中心的 Y/Cb/Cr 采样（0 为中心的整数）。"""
    dct = _fdct(samples)
    zz = [0] * 64
    for k, pos in enumerate(ZIGZAG):
        v = dct[pos] / qtable[pos]
        zz[k] = int(v + 0.5) if v >= 0 else -int(-v + 0.5)

    if comp == 0:
        dc_tbl, ac_tbl = DC_LUMA, AC_LUMA
    else:
        dc_tbl, ac_tbl = DC_CHROMA, AC_CHROMA

    diff = zz[0] - prev_dc[comp]
    prev_dc[comp] = zz[0]
    if diff == 0:
        code, length = dc_tbl[0]
        bw.write(code, length)
    else:
        size = abs(diff).bit_length()
        code, length = dc_tbl[size]
        bw.write(code, length)
        bits = diff if diff > 0 else diff + (1 << size) - 1
        bw.write(bits, size)

    run = 0
    for k in range(1, 64):
        value = zz[k]
        if value == 0:
            run += 1
            continue
        while run > 15:
            code, length = ac_tbl[0xF0]
            bw.write(code, length)
            run -= 16
        size = abs(value).bit_length()
        code, length = ac_tbl[(run << 4) | size]
        bw.write(code, length)
        bits = value if value > 0 else value + (1 << size) - 1
        bw.write(bits, size)
        run = 0
    if run:
        code, length = ac_tbl[0x00]
        bw.write(code, length)


def _clamp_center(v):
    if v < -128.0:
        return -128
    if v > 127.0:
        return 127
    return int(round(v))


def encode_jpeg(path, width, height, pixel_fn, quality=84):
    """把 `pixel_fn(x, y) -> (r, g, b)` 编码成 baseline JPEG（4:2:0）。"""
    if width % 16 or height % 16:
        raise ValueError("width/height must be multiples of 16 for 4:2:0")
    ql = _scaled_quant(QUANT_LUMA, quality)
    qc = _scaled_quant(QUANT_CHROMA, quality)
    bw = _BitWriter()
    prev_dc = [0, 0, 0]

    for my in range(0, height, 16):
        for mx in range(0, width, 16):
            # 16×16 的 RGB + 四个 Y 块、Cb/Cr 按 2×2 求平均
            y_samples = [0] * 256
            cb_sum = [0.0] * 64
            cr_sum = [0.0] * 64
            for yy in range(16):
                for xx in range(16):
                    r, g, b = pixel_fn(mx + xx, my + yy)
                    y = 0.299 * r + 0.587 * g + 0.114 * b - 128.0
                    cb = -0.168736 * r - 0.331264 * g + 0.5 * b
                    cr = 0.5 * r - 0.418688 * g - 0.081312 * b
                    idx = yy * 16 + xx
                    y_samples[idx] = _clamp_center(y)
                    cidx = (yy >> 1) * 8 + (xx >> 1)
                    cb_sum[cidx] += cb
                    cr_sum[cidx] += cr
            cb_samples = [_clamp_center(v / 4.0) for v in cb_sum]
            cr_samples = [_clamp_center(v / 4.0) for v in cr_sum]

            for by in (0, 8):
                for bx in (0, 8):
                    blk = []
                    for row in range(8):
                        start = (by + row) * 16 + bx
                        blk.extend(y_samples[start:start + 8])
                    _write_block(bw, blk, 0, ql, prev_dc)
            _write_block(bw, cb_samples, 1, qc, prev_dc)
            _write_block(bw, cr_samples, 2, qc, prev_dc)

    def seg(marker, payload):
        return bytes([0xFF, marker]) + struct.pack(">H", len(payload) + 2) + payload

    out = bytearray(b"\xff\xd8")
    out += seg(0xE0, b"JFIF\x00\x01\x01\x00\x00\x01\x00\x01\x00\x00")
    out += seg(0xDB, bytes([0x00]) + bytes(ql[ZIGZAG[k]] for k in range(64)))
    out += seg(0xDB, bytes([0x01]) + bytes(qc[ZIGZAG[k]] for k in range(64)))
    out += seg(
        0xC0,
        bytes([8]) + struct.pack(">HH", height, width)
        + bytes([3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]),
    )

    def dht(tc, th, bits, vals):
        return bytes([(tc << 4) | th]) + bytes(bits) + bytes(vals)

    out += seg(0xC4, dht(0, 0, DC_LUMA_BITS, DC_LUMA_VALS))
    out += seg(0xC4, dht(1, 0, AC_LUMA_BITS, AC_LUMA_VALS))
    out += seg(0xC4, dht(0, 1, DC_CHROMA_BITS, DC_CHROMA_VALS))
    out += seg(0xC4, dht(1, 1, AC_CHROMA_BITS, AC_CHROMA_VALS))
    out += seg(0xDA, bytes([3, 1, 0x00, 2, 0x11, 3, 0x11, 0, 63, 0]))
    out += bw.flush()
    out += b"\xff\xd9"
    Path(path).write_bytes(bytes(out))


# ---------------------------------------------------------------------------
# 合成画面
# ---------------------------------------------------------------------------

def _mix(a, b, t):
    return (
        int(a[0] + (b[0] - a[0]) * t),
        int(a[1] + (b[1] - a[1]) * t),
        int(a[2] + (b[2] - a[2]) * t),
    )


def _blend(base, color, alpha):
    return (
        int(base[0] + (color[0] - base[0]) * alpha),
        int(base[1] + (color[1] - base[1]) * alpha),
        int(base[2] + (color[2] - base[2]) * alpha),
    )


def _cover_annual(w, h):
    ink, navy, accent, paper = (22, 35, 63), (29, 78, 107), (245, 158, 11), (248, 250, 252)

    def px(x, y):
        c = _mix((18, 35, 63), (33, 80, 105), y / h)
        # 卡片投影 + 卡片本体
        if 76 <= x <= 416 and 116 <= y <= 536:
            return (10, 22, 40)
        if 70 <= x <= 410 and 110 <= y <= 530:
            c = paper
            if 100 <= x <= 190 and 150 <= y <= 162:
                return accent
            if 100 <= x <= 372 and 200 <= y <= 212:
                return ink
            if 100 <= x <= 320 and 224 <= y <= 234:
                return (100, 116, 139)
            if 100 <= x <= 280 and 244 <= y <= 254:
                return (148, 163, 184)
            # 底部四根柱形
            for i, (bx, top, color) in enumerate(
                [(104, 430, (59, 130, 246)), (166, 390, (16, 185, 129)),
                 (228, 410, (245, 158, 11)), (290, 356, (139, 92, 246))]
            ):
                if bx <= x <= bx + 42 and top <= y <= 492:
                    return color
            if 100 <= x <= 372 and 492 <= y <= 494:
                return (203, 213, 225)
            return c
        # 外圈细线装饰
        if 26 <= x <= 454 and (28 <= y <= 29 or 610 <= y <= 611):
            return (56, 189, 248)
        return c

    return px


def _cover_product(w, h):
    def px(x, y):
        bg = (238, 242, 247)
        if x < 184:
            if 24 <= x <= 144 and 54 <= y <= 62:
                return (226, 232, 240)
            for i in range(8):
                top = 96 + i * 38
                if 24 <= x <= 148 and top <= y <= top + 10:
                    return (59, 130, 246) if i == 0 else (100, 116, 139)
            return (15, 23, 42)
        if y < 60:
            if 678 <= x <= 758 and 16 <= y <= 42:
                return (37, 99, 235)
            if 186 <= x <= 640 and 26 <= y <= 34:
                return (203, 213, 225)
            return (255, 255, 255)
        if y < 62:
            return (203, 213, 225)
        # 内容区三张卡片
        if 212 <= x <= 430 and 92 <= y <= 236:
            return (255, 255, 255) if not (232 <= x <= 404 and 176 <= y <= 212) else (219, 234, 254)
        if 456 <= x <= 754 and 92 <= y <= 236:
            return (255, 255, 255) if not (476 <= x <= 734 and 160 <= y <= 212) else (209, 250, 229)
        if 212 <= x <= 754 and 262 <= y <= 476:
            if 212 <= x <= 754 and (262 <= y <= 263 or 475 <= y <= 476):
                return (203, 213, 225)
            bars = [
                (246, 360, (59, 130, 246)), (326, 320, (16, 185, 129)),
                (406, 392, (245, 158, 11)), (486, 300, (139, 92, 246)),
                (566, 344, (14, 165, 233)), (646, 280, (244, 63, 94)),
            ]
            for bx, top, color in bars:
                if bx <= x <= bx + 46 and top <= y <= 446:
                    return color
            if 246 <= x <= 716 and 446 <= y <= 448:
                return (203, 213, 225)
            return (255, 255, 255)
        return bg

    return px


def _cover_whiteboard(w, h):
    notes = [
        (60, 70, 190, 190, (253, 230, 138)), (220, 90, 350, 210, (251, 207, 232)),
        (390, 60, 520, 180, (191, 219, 254)), (120, 270, 250, 390, (187, 247, 208)),
        (400, 260, 530, 380, (254, 215, 170)),
    ]

    def px(x, y):
        c = (251, 251, 247)
        if x % 40 == 0 or y % 40 == 0:
            c = (238, 240, 236)
        for x0, y0, x1, y1, color in notes:
            if x0 <= x <= x1 and y0 <= y <= y1:
                # 便签内的“字迹”横条
                if x0 + 18 <= x <= x1 - 18 and (y - y0) in (28, 46, 64) and (y - y0) % 2 == 0:
                    return _blend(color, (51, 65, 85), 0.55)
                if x0 + 18 <= x <= x1 - 48 and (y - y0) in (28, 46, 64):
                    return _blend(color, (51, 65, 85), 0.55)
                return _blend(color, color, 0.0)
        return c

    return px


def _cover_poster(w, h):
    def px(x, y):
        t = y / h
        c = _mix((30, 27, 75), (194, 65, 12), t * 2) if t < 0.5 else _mix((194, 65, 12), (251, 146, 60), (t - 0.5) * 2)
        # 太阳
        d2 = (x - 240) ** 2 + (y - 400) ** 2
        if d2 < 92 ** 2:
            c = (255, 247, 237)
        elif d2 < 112 ** 2:
            c = (253, 230, 138)
        # 远山 / 近山
        far = 588 - abs(x - 150) * 0.42
        near = 626 - abs(x - 340) * 0.36
        if y > near:
            c = (17, 24, 39)
        elif y > far:
            c = (31, 41, 55)
        # 上半部的星点（散列避免排成斜线）
        if y < 210 and (((x // 4) * 73856093) ^ ((y // 4) * 19349663)) % 97 == 0:
            c = (226, 232, 240)
        return c

    return px


def _photo_mountains(w, h):
    def px(x, y):
        if y < 500:
            if y < 200:
                c = _mix((14, 165, 233), (125, 211, 252), y / 200)
            elif y < 400:
                c = _mix((125, 211, 252), (253, 230, 138), (y - 200) / 200)
            else:
                c = _mix((253, 230, 138), (251, 146, 60), (y - 400) / 100)
            if (x - 760) ** 2 + (y - 220) ** 2 < 64 ** 2:
                c = (255, 251, 235)
            far = 430 - 78 * max(0.0, 1.0 - abs(x - 320) / 360.0)
            near = 474 - 108 * max(0.0, 1.0 - abs(x - 710) / 360.0)
            if y > far:
                c = (71, 85, 105)
            if y > near:
                c = (30, 41, 59)
            return c
        # 湖面与太阳倒影
        c = _mix((3, 105, 161), (8, 47, 73), (y - 500) / (h - 500))
        if 716 <= x <= 804 and y > 500 and (y // 9) % 2 == 0:
            c = _mix((125, 211, 252), (224, 242, 254), (x - 716) / 88)
        if y >= h - 26:
            c = (22, 101, 52)
        return c

    return px


def _photo_teal(w, h):
    circles = [(130, 170, 100, (240, 253, 250)), (280, 300, 130, (125, 211, 252)),
               (150, 470, 90, (244, 114, 182)), (300, 520, 70, (253, 224, 71))]

    def px(x, y):
        c = _mix((15, 118, 110), (29, 78, 216), (x / w + y / h) / 2)
        for cx, cy, r, col in circles:
            if (x - cx) ** 2 + (y - cy) ** 2 < r * r:
                c = _blend(c, col, 0.42)
        return c

    return px


def _photo_geometry(w, h):
    palette = [(59, 130, 246), (16, 185, 129), (245, 158, 11),
               (239, 68, 68), (139, 92, 246), (14, 165, 233),
               (236, 72, 153), (34, 197, 94)]

    def px(x, y):
        tile = 64
        cx, cy = x // tile, y // tile
        fx, fy = x % tile, y % tile
        idx = (cx * 3 + cy * 5 + (cx * cy)) % len(palette)
        col = palette[idx]
        other = palette[(idx + 3) % len(palette)]
        # 棋盘式填充
        if (cx + cy) % 2 == 0:
            if 12 <= fx <= tile - 12 and 12 <= fy <= tile - 12:
                return col
            return (248, 250, 252)
        if (fx - 32) ** 2 + (fy - 32) ** 2 <= 22 ** 2:
            return col
        if 8 <= fx <= tile - 8 and 8 <= fy <= tile - 8:
            return other
        return (241, 245, 249)

    return px


def _photo_city(w, h):
    buildings = [
        (0, 82, 196, (17, 24, 39)), (82, 150, 268, (24, 32, 48)),
        (150, 220, 168, (15, 23, 42)), (220, 308, 300, (30, 41, 59)),
        (308, 380, 220, (17, 24, 39)), (380, 462, 336, (23, 32, 50)),
        (462, 540, 190, (15, 23, 42)), (540, 640, 252, (26, 36, 56)),
    ]

    def px(x, y):
        c = _mix((15, 23, 42), (76, 29, 149), y / h)
        if (x - 520) ** 2 + (y - 92) ** 2 < 36 ** 2:
            c = (248, 250, 252)
        if y >= 440:
            return (2, 6, 23)
        for x0, x1, top, col in buildings:
            if x0 <= x < x1 and y >= top:
                if top + 10 <= y < 436:
                    gx = (x - x0) // 12
                    gy = (y - top) // 16
                    if (x - x0) % 12 in (3, 4, 5, 6) and (y - top) % 16 in (5, 6, 7, 8):
                        if (gx * 7 + gy * 11 + x0) % 4 != 0:
                            return (250, 204, 21)
                return col
        return c

    return px


def _photo_blobs(w, h):
    blobs = [(110, 140, 118, (96, 165, 250)), (330, 220, 128, (244, 114, 182)),
             (170, 380, 96, (52, 211, 153)), (320, 500, 110, (251, 191, 36)),
             (90, 560, 70, (167, 139, 250))]

    def px(x, y):
        c = _mix((240, 249, 255), (252, 231, 243), y / h)
        for cx, cy, r, col in blobs:
            if (x - cx) ** 2 + (y - cy) ** 2 < r * r:
                c = _blend(c, col, 0.45)
        return c

    return px


def _photo_waves(w, h):
    palette = [(14, 165, 233), (34, 197, 94), (245, 158, 11),
               (239, 68, 68), (139, 92, 246)]

    def px(x, y):
        wave = (y * y) // 240
        idx = ((x + wave) // 54) % len(palette)
        base = palette[idx]
        shade = 0.82 + 0.18 * (((x + y) // 8) % 2)
        r, g, b = base
        return (int(r * shade), int(g * shade), int(b * shade))

    return px


FIXTURE_IMAGES = [
    ("01-常规", "年度报告封面.jpg", 480, 640, _cover_annual),
    ("01-常规", "产品截图.jpg", 800, 512, _cover_product),
    ("01-常规", "会议白板.jpg", 640, 480, _cover_whiteboard),
    ("01-常规", "海报竖版.jpg", 480, 720, _cover_poster),
    ("04-缩略图", "照片-01.jpg", 1024, 768, _photo_mountains),
    ("04-缩略图", "照片-02.jpg", 384, 576, _photo_teal),
    ("04-缩略图", "照片-03.jpg", 512, 512, _photo_geometry),
    ("04-缩略图", "照片-04.jpg", 640, 448, _photo_city),
    ("04-缩略图", "照片-05.jpg", 448, 640, _photo_blobs),
    ("04-缩略图", "照片-06.jpg", 576, 384, _photo_waves),
]


def main():
    root = Path(sys.argv[1] if len(sys.argv) > 1 else "fixtures/FT-Fixture")
    for folder, name, width, height, draw in FIXTURE_IMAGES:
        out_dir = root / folder
        out_dir.mkdir(parents=True, exist_ok=True)
        target = out_dir / name
        painter = draw(width, height)
        encode_jpeg(target, width, height, lambda x, y, p=painter: p(x, y))
        print(f"{target}  {width}x{height}  {target.stat().st_size} bytes")


if __name__ == "__main__":
    main()
