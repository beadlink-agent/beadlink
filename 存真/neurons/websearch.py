"""Bing RSS web search — no API key, works from mainland-China networks.

DuckDuckGo / Google are unreachable from the cloud VPS (Errno 101), and
Baidu / Sogou return captcha or JS shells. Bing, however, exposes a plain
RSS feed at /search?format=rss which parses cleanly with stdlib only.

Public surface:
    search(query, limit)         -> list[{title, url, snippet}]
    context_block(query, limit)  -> (text_block, meta)
    should_search(text)          -> bool
"""

from __future__ import annotations

import html
import re
import urllib.parse
import urllib.request

UA = ("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 "
      "(KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36")
BING = "https://cn.bing.com/search?format=rss&q={q}"
TIMEOUT = 8

_ITEM = re.compile(r"<item>(.*?)</item>", re.S | re.I)
_TAG = re.compile(r"<(\w+)>(.*?)</\1>", re.S | re.I)

# 只在这些“时效性”词出现时才联网，避免每句话都多花 1 秒
TRIGGERS = (
    "新闻", "最新", "今天", "今日", "现在", "近期", "最近", "本周", "昨天",
    "价格", "股价", "汇率", "天气", "比分", "发布", "发布会", "更新", "版本",
    "政策", "涨停", "票房", "疫情", "赛程", "搜一下", "查一下", "网上说",
)


def _clean(raw: str) -> str:
    return html.unescape(re.sub(r"<[^>]+>", "", raw or "")).strip()


def _field(block: str, name: str) -> str:
    m = re.search(rf"<{name}>(.*?)</{name}>", block, re.S | re.I)
    return _clean(m.group(1)) if m else ""


def search(query: str, limit: int = 5) -> list[dict]:
    url = BING.format(q=urllib.parse.quote(query))
    req = urllib.request.Request(url, headers={
        "User-Agent": UA,
        "Accept-Language": "zh-CN,zh;q=0.9",
        "Accept": "application/rss+xml,application/xml,text/xml;q=0.9,*/*;q=0.8",
    })
    with urllib.request.urlopen(req, timeout=TIMEOUT) as resp:
        xml = resp.read().decode("utf-8", "replace")
    out: list[dict] = []
    for block in _ITEM.findall(xml)[: max(1, limit)]:
        title = _field(block, "title")
        link = _field(block, "link")
        desc = _field(block, "description")
        if title and link:
            out.append({"title": title, "url": link, "snippet": desc[:200]})
    return out


def should_search(text: str) -> bool:
    t = (text or "").strip()
    if not t:
        return False
    return any(word in t for word in TRIGGERS)


def context_block(query: str, limit: int = 5) -> tuple[str, dict]:
    """返回可拼进 system prompt 的联网片段，以及诊断信息。"""
    try:
        items = search(query, limit)
    except Exception as exc:  # noqa: BLE001 - 联网失败不该让聊天崩掉
        return "", {"ok": False, "error": type(exc).__name__, "items": 0}
    if not items:
        return "", {"ok": True, "items": 0}
    lines = ["【联网检索结果】（Bing 公开搜索结果，可能不完整；只作参考，别照抄，用自己的话讲）："]
    for i, it in enumerate(items, 1):
        snippet = it["snippet"] or "（无摘要）"
        lines.append(f"{i}. {it['title']}｜{snippet}｜{it['url']}")
    return "\n".join(lines), {"ok": True, "items": len(items)}
