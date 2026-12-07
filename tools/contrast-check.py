# -*- coding: utf-8 -*-
"""检查璧合两套主题的语法高亮对比度，并核对色值真的在 src/main.rs 里。

为什么要核对源码：2026-12-07 出过一次事故——审核报了一组「浅色主题」的色值
（#faf7f2 / #3e4c5e / #6b645c），在 main.rs 里一个都不存在，却据此判了「全部合格」。
数字算得再整齐，色值不是代码里那一份就是假的。所以这里先查源码，找到才算数。

用法：python tools\\contrast-check.py [main.rs 路径]
判据：13 号等宽正文按 WCAG AA 4.5:1 卡；低于 4.5 的逐条列出来并返回非零。
"""
import io
import os
import sys

AA = 4.5

# 代码里写的是 from_rgb(0x1e, 0x1f, 0x22) 这种形式；这里按同样格式去源码里找。
LIGHT_BG = "f7f4ef"
DARK_BG = "1a1d23"
LIGHT = [
    ("正文", "1e1f22"),
    ("关键字", "8b2ac9"),
    ("字符串", "227a33"),
    ("数字", "b35000"),
    ("注释", "666c74"),
]
DARK = [
    ("正文", "dcdfe4"),
    ("关键字", "c792ea"),
    ("字符串", "98c379"),
    ("数字", "d19a66"),
    ("注释", "7f8a99"),
]


def rgb(h):
    h = h.lstrip("#")
    return tuple(int(h[i:i + 2], 16) / 255.0 for i in (0, 2, 4))


def lin(c):
    return c / 12.92 if c <= 0.03928 else ((c + 0.055) / 1.055) ** 2.4


def lum(h):
    r, g, b = rgb(h)
    return 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)


def ratio(a, b):
    la, lb = lum(a), lum(b)
    hi, lo = max(la, lb), min(la, lb)
    return (hi + 0.05) / (lo + 0.05)


def as_from_rgb(hexcode):
    """把 1e1f22 变成源码里可能出现的两种写法，用来查源码。

    浅色那套写成十六进制 `from_rgb(0x1e, 0x1f, 0x22)`，
    深色那套写成十进制 `from_rgb(220, 223, 228)`——两种都认，才查得全。
    """
    r, g, b = (int(hexcode[i:i + 2], 16) for i in (0, 2, 4))
    return "%s|%s" % (
        "from_rgb(0x%s, 0x%s, 0x%s)" % (hexcode[0:2], hexcode[2:4], hexcode[4:6]),
        "from_rgb(%d, %d, %d)" % (r, g, b),
    )


def main():
    here = os.path.dirname(os.path.abspath(__file__))
    default_src = os.path.join(here, "..", "src", "main.rs")
    src_path = sys.argv[1] if len(sys.argv) > 1 else default_src
    src = io.open(src_path, encoding="utf-8").read()

    bad = []
    print("源码：%s" % os.path.abspath(src_path))
    for name, bg, items in (("深色", DARK_BG, DARK), ("浅色", LIGHT_BG, LIGHT)):
        print("\n== %s 一套（底 #%s）==" % (name, bg))
        for role, c in items:
            exists = any(p in src for p in as_from_rgb(c).split("|"))
            r = ratio(c, bg)
            ok = r >= AA
            mark = "合格" if ok else "不合格"
            found = "（源码里有）" if exists else "（源码里找不到）"
            print("  %-4s #%s  对比度 %5.2f:1  %s  %s" % (role, c, r, mark, found))
            if not ok:
                bad.append("%s %s 对比度 %.2f 低于 %.1f" % (name, role, r, AA))
            if not exists:
                bad.append("%s %s 的色值 #%s 不在源码里" % (name, role, c))

    if bad:
        print("\n不通过：")
        for b in bad:
            print("  - " + b)
        return 1
    print("\n全部合格：可读文本都在 %.1f:1 以上，且色值都能在源码里找到。" % AA)
    return 0


if __name__ == "__main__":
    sys.exit(main())
