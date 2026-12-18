# QQ 接入桥是怎么接的

## 摘要

- 这条线已拆成 4 步，按声明顺序：桥建成：tools\qq_bridge.py + tools\start-qq.ps1，走 OneBot11 → 上报口 127.0.0.1:8898 转发到云端 /api/chat → 2026-11-08 通过 /say 自检 → 后续收窄：qqbot_bridge.py --mode neurons 只连本机 8890 存真，不碰 DS Bot 会话。
- 顺序依据：#115、#116、#300、#118、#119、#299、#1029（顺序取自 spec 的 sequence，不按时间推）。

## 沿革（按声明顺序）

1. 桥建成：tools\qq_bridge.py + tools\start-qq.ps1，走 OneBot11（#115、#116、#300）
2. 上报口 127.0.0.1:8898 转发到云端 /api/chat（#118）
3. 2026-11-08 通过 /say 自检（#119、#299）
4. 后续收窄：qqbot_bridge.py --mode neurons 只连本机 8890 存真，不碰 DS Bot 会话（#1029）

## 事实

- [#115] QQ 接入数字生命的桥已建成（来源：user）
- [#116] QQ 接入桥包含 tools\qq_bridge.py 和 tools\start-qq.ps1 两个组件（来源：user）
- [#118] QQ 接入桥的上报口为 127.0.0.1:8898 转发至云端 /api/chat（来源：user）
- [#119] QQ 接入桥已通过 /say 自检（来源：user）
- [#299] QQ 接入桥于 2026-11-08 通过 /say 自检（来源：user）
- [#300] QQ 接入桥使用 OneBot11 协议版本（来源：user）
- [#1029] QQ 桥（tools\qqbot_bridge.py，--mode neurons）只连本机 8890 存真服务，不碰 DS Bot 会话（来源：user）

## 这条被谁更新过

- #118 的旧版本 #298（已归档）：QQ 接入桥的上报地址是 127.0.0.1:8898
- #299 的旧版本 #120（已归档）：QQ 接入桥自检通过时间为 2026-11-08
- #300 的旧版本 #117（已归档）：QQ 接入桥采用 OneBot11 协议

## 相关页

- [QQ-通道](QQ-通道.md)

## 最后更新时间

2026-11-23 18:56:04
