"""把小模型当杂活工：读大文件、挑出你要的那几行，别把几百行塞进主对话。

用法：
    python tools\\ask_small.py "只看 ERROR 行" logs\\server.log
    python tools\\ask_small.py "这些日志里有什么异常" logs\\server.log --model qwen-flash

默认 qwen-flash（实测 1.3s，挑行最干净）。key 从 ~/.dsh/dbmt-qwen.key 或
$DASHSCOPE_API_KEY 取，走百炼兼容模式，和记忆那边用同一个 key。
"""
import argparse
import json
import os
import sys
import urllib.request

sys.stdout.reconfigure(encoding="utf-8")

BASE = "https://dashscope.aliyuncs.com/compatible-mode/v1"


def _key():
    k = os.environ.get("DASHSCOPE_API_KEY", "").strip()
    if k:
        return k
    path = os.path.join(os.path.expanduser("~"), ".dsh", "dbmt-qwen.key")
    try:
        with open(path, "r", encoding="utf-8-sig") as f:
            return f.read().strip()
    except OSError:
        return ""


def ask(prompt, model, max_tokens, timeout):
    body = {
        "model": model,
        "messages": [{"role": "user", "content": prompt}],
        "max_tokens": max_tokens,
    }
    req = urllib.request.Request(
        BASE + "/chat/completions",
        data=json.dumps(body).encode("utf-8"),
        headers={"Content-Type": "application/json",
                 "Authorization": "Bearer " + _key()},
    )
    with urllib.request.urlopen(req, timeout=timeout) as r:
        return json.loads(r.read().decode("utf-8"))["choices"][0]["message"]["content"]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("instruction", help="要它做什么")
    ap.add_argument("file", nargs="?", help="要读的文件（不给就读 stdin）")
    ap.add_argument("--model", default="qwen-flash")
    ap.add_argument("--max-tokens", type=int, default=800)
    ap.add_argument("--tail", type=int, default=0, help="只送文件末尾 N 行")
    args = ap.parse_args()

    if args.file:
        with open(args.file, "r", encoding="utf-8", errors="replace") as f:
            text = f.read()
        if args.tail:
            text = "\n".join(text.splitlines()[-args.tail:])
    else:
        text = sys.stdin.read()

    if not _key():
        print("没有百炼 key：设 DASHSCOPE_API_KEY，或写进 ~/.dsh/dbmt-qwen.key")
        return 2
    if not text.strip():
        # 小模型拿到空内容会凭空编出几条「ERROR」，别给它这个机会。
        print("(内容是空的，没问模型)")
        return 0
    # 「内容里没有就说没有」这句不能省：实测空日志会被编出五条不存在的 ERROR。
    prompt = ("只根据下面给出的内容回答；内容里没有的就直说没有，不要补充、不要编造。\n"
              f"任务：{args.instruction}\n---\n{text}")
    print(ask(prompt, args.model, args.max_tokens, 120))
    return 0


if __name__ == "__main__":
    sys.exit(main())
