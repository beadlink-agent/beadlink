# 璧合（Rust 版）

**璧合是一个独立的 IDE 开发工具。** 它自己就能用：看代码、改代码、跑命令、跑检查，不依赖别的程序。

**也可以配套珠联使用。** 珠联是 agent 底座（消息、占用、进度、日志、记忆），璧合是它的前端之一——装上珠联之后，璧合里那句「解释」「注释」「修改」背后就不只是一个模型，而是一个记得住这个项目、能派活给团队、能自己验证的 agent。不装珠联也能用，只是少了这层。

## 现在能做什么

- 左侧文件树（跳过 target、node_modules、__pycache__、隐藏目录）
- 点文件打开，深色界面，语法着色（Rust / Python / PowerShell / JS / Java，自己分词）
- 直接编辑，Ctrl+S 保存，未保存有标记
- 保存后自动跑检查：py_compile / node --check / cargo check / PowerShell 语法解析，结果显示在下面板

## 构建

本机没有 MSVC 链接器，用 MinGW-GNU 工具链：

```
cargo +stable-x86_64-pc-windows-gnu build --release
```

产物 `target\release\bihe.exe`，发布用的副本放 `bin\bihe.exe`（桌面快捷方式指向它，避免 cargo clean 把快捷方式弄坏）。

## 还没做

文件新建/重命名/删除、项目级搜索、AI 解释/注释/修改（流式）、设置、多标签页。

## 和另外两个东西的关系

| 名字 | 是什么 | 在哪 |
|---|---|---|
| **珠联 BeadLink** | agent 底座：消息、占用、进度、日志、记忆 | 独立仓库，见珠联文档 |
| **璧合 Bihe**（本程序） | 独立 IDE，可脱离珠联单用；配上珠联则多一层 agent 能力 | `projects\bihe-rs` |
| 网页版璧合 | 同一套交互的网页形态，用来快速试错 | `projects\bihe` |
