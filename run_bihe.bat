@echo off
rem 启动璧合。项目根目录写真正的路径：以前写的是 projects\bihe，
rem 目录搬家后这里就成了死路径，文件栏空着、会话也存不下来。
set ROOT=C:\Users\xiaoa\DeepSeek Bot\projects\products\bihe-desktop
cd /d "%~dp0"
start "" "%~dp0bin\bihe.exe" "%ROOT%"
