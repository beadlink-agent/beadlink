"""据实（知识库）的写入接口层。

第一版只要一件事：**拒收时返回 400 而不是抛栈**。
校验仍然是 `validate_claim()`——这里不复制任何规则，只负责把错误翻成 HTTP 语义。
（HTTP 服务包装器在 server.py；这里保持纯函数，测试不启端口也能验两道闸。）
"""
from __future__ import annotations

from . import store


def learn(path: str, body: dict) -> tuple[int, dict]:
    """返回 (status, payload)：201 建好 / 400 被拒。被拒时库里行数不变。"""
    try:
        claim_id = store.add_claim(path, body)
    except ValueError as exc:
        return 400, {"ok": False, "error": str(exc)}
    return 201, {"ok": True, "id": claim_id}


def get(path: str, claim_id: int) -> tuple[int, dict]:
    row = store.get_claim(path, claim_id)
    if row is None:
        return 404, {"ok": False, "error": f"没有 id={claim_id} 这条断言"}
    return 200, {"ok": True, "claim": row}
