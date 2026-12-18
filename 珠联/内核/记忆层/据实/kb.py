#!/usr/bin/env python
"""据实的命令行入口包装：让别的 Bot 在任何工作目录下都能直接调用。

    python <项目路径>\\kb.py add -

为什么不装包：装包要装进某个 Python 环境、还要跟着升级；一条路径就能跑的东西不做安装步骤。
这里只做两件事：把项目目录放进 sys.path，把输出改成 UTF-8（中文在 GBK 控制台会乱码）。
"""
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

for _stream in (sys.stdout, sys.stderr):
    try:
        _stream.reconfigure(encoding="utf-8")
    except (AttributeError, OSError):   # 不是可重配的流就算了，不该因此跑不起来
        pass

from kb.cli import main  # noqa: E402 —— 必须在 sys.path 设好之后导入

if __name__ == "__main__":
    sys.exit(main())
