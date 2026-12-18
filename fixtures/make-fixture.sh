#!/usr/bin/env bash
# 生成视觉基线用的测试素材（确定性：目录、文件名、时间戳全部固定）
#
#   bash fixtures/make-fixture.sh [目标目录]
#
# 默认写到 <仓库>/fixtures/FT-Fixture（仓库已提交同一份合成素材）。
# 图片素材全部由 make-fixture-images.py 合成，不依赖系统壁纸或其它外部图片。

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
FX="${1:-$ROOT/fixtures/FT-Fixture}"

mkdir -p "$FX/01-常规/子文件夹" "$FX/02-命名边界" "$FX/03-图标矩阵" "$FX/04-缩略图" "$FX/08-空目录"

# ---- 图片素材：全部由脚本合成（仓库里也已提交同样的合成图） ----
if command -v python3 >/dev/null 2>&1; then
  python3 "$ROOT/fixtures/make-fixture-images.py" "$FX" >/dev/null
else
  echo "!! 缺少 python3：保留仓库里已提交的合成图片素材，未重新生成"
fi

# ---- 01 常规：混合类型，供“详细信息视图”参考 ----------------
cd "$FX/01-常规"
printf '项目计划\n\n1. 调研\n2. 方案\n3. 实现\n'                 > "项目计划.md"
printf '会议纪要 2024-03-15\n参与人：张三、李四\n'                 > "会议纪要.txt"
printf '{"name":"cabin","version":"0.1.0","strict":true}\n'       > "配置.json"
printf '2024-03-15 09:00:01 INFO  started\n'                      > "运行日志.log"
printf 'readme\n'                                                  > "README.txt"
printf 'fn main(){}\n'                                             > "示例.rs"
printf '<html><body>demo</body></html>\n'                          > "index.html"
printf 'a,b,c\n1,2,3\n'                                            > "数据.csv"
printf 'plain\n'                                                   > "无标题文档"
printf 'batch\n'                                                   > "脚本.bat"
printf 'sub\n'                                                     > "子文件夹/子项.txt"

# ---- 02 命名边界：截断、空格、点开头、自然排序 ---------------
cd "$FX/02-命名边界"
printf 'x' > "这是一个非常非常长的文件名用来测试列宽截断与省略号显示的行为-v2-最终版-真的最终-20240315.txt"
printf 'x' > "带 空格 的 文件.txt"
printf 'x' > ".gitignore"
printf 'x' > "无扩展名文件"
printf 'x' > "多重.扩展名.tar.gz.txt"
printf 'x' > "emoji-测试.txt"
printf 'x' > "~\$临时文件.docx"
printf 'x' > "UPPER.TXT"
printf 'x' > "upper.txt"
printf 'x' > "file1.txt"    # 自然排序必须是 1 < 2 < 10 < 20
printf 'x' > "file2.txt"
printf 'x' > "file10.txt"
printf 'x' > "file20.txt"
printf 'x' > "备份 (1).zip"

# ---- 03 图标矩阵：每个扩展名一个空文件 ----------------------
cd "$FX/03-图标矩阵"
for e in txt md json xml html css js ts rs py c h cpp cs java go php sql log csv \
         bat ps1 sh exe dll sys zip rar 7z iso pdf doc docx xls xlsx ppt pptx \
         png jpg gif svg mp3 mp4 avi mkv ttf ico; do
  : > "sample.$e"
done

# ---- 04 缩略图：合成图片（见上方生成步骤），验证缩略图与“图片工具”上下文页签 ----

# ---- 05 归档格式：真实压缩包，验证双击进包、包内浏览与「全部提取」 ----
# 只放当前环境能可靠生成的格式：ZIP 与 TAR.GZ。7z / cpio / xar / uu / nupkg 需要额外
# 编码工具，且 uu 在 libarchive 里是过滤器而不是容器，这里不生成，也不手搓二进制；
# 缺的格式按需在实机补。
mkdir -p "$FX/05-归档格式"
cd "$FX/05-归档格式"
if command -v python3 >/dev/null 2>&1; then
  # 固定条目时间与顺序，任何机器重新生成都应得到同样的字节。
  python3 - <<'PY'
import gzip, io, tarfile, zipfile

stamp = 1710464400  # 2024-03-15 09:00:00 UTC
files = [
    ("包内文件.txt", "归档样本：包内文件\n".encode()),
    ("包内子目录/说明.txt", "归档样本：子目录内的文件\n".encode()),
]
with zipfile.ZipFile("样例.zip", "w", zipfile.ZIP_DEFLATED) as archive:
    for name, data in files:
        info = zipfile.ZipInfo(name, date_time=(2024, 3, 15, 9, 0, 0))
        info.compress_type = zipfile.ZIP_DEFLATED
        info.external_attr = 0o644 << 16
        archive.writestr(info, data)
with open("样例.tar.gz", "wb") as raw:
    with gzip.GzipFile(filename="", mode="wb", fileobj=raw, mtime=stamp) as gz:
        with tarfile.open(fileobj=gz, mode="w", format=tarfile.USTAR_FORMAT) as archive:
            for name, data in files:
                info = tarfile.TarInfo(name)
                info.size = len(data)
                info.mtime = stamp
                info.mode = 0o644
                archive.addfile(info, io.BytesIO(data))
PY
else
  echo "!! 缺少 python3：05-归档格式 保留仓库里已提交的 样例.zip / 样例.tar.gz，未重新生成"
fi

# ---- 固定时间戳：否则“修改日期”列宽和排序每次都不一样 --------
find "$FX" -exec touch -d "2024-03-15 09:00:00" {} +

echo "fixture -> $FX"
echo "  01-常规      $(ls "$FX/01-常规" | wc -l) 项"
echo "  02-命名边界  $(ls "$FX/02-命名边界" | wc -l) 项"
echo "  03-图标矩阵  $(ls "$FX/03-图标矩阵" | wc -l) 项"
echo "  04-缩略图    $(ls "$FX/04-缩略图" | wc -l) 项"
echo "  05-归档格式  $(ls "$FX/05-归档格式" | wc -l) 项（7z / cpio / xar / uu / nupkg 待补）"
