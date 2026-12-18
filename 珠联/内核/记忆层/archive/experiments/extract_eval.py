"""Does the local 1.5B extraction hold up against the free-lane cloud model?

Same dialogue, same prompt, two extractors: qwen2.5:1.5b (Ollama, CPU) vs
kilo-auto/free. We compare how many facts come back and whether the expected
ones are present.
"""
import json
import os
import sys
import time

here = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, here)

import config  # noqa: E402
import prompts  # noqa: E402
from agent import _parse_facts  # noqa: E402
from clients import OllamaClient, OpenAICompatClient  # noqa: E402

DIALOGUE = """用户：我们把 Orion 的预算定下来了，每月 12000 元。
助手：好的，预算按每月 12000 元记录。
用户：数据库最后用 PostgreSQL 16，部署在阿里云上海。
助手：已记录：PostgreSQL 16，阿里云上海。
用户：后端还是 FastAPI，前端 Vue 3，缓存 Redis 7。
助手：前后端和缓存都记下了。
用户：以后回答我先给结论再给依据，别绕。
助手：明白，之后先结论后依据。
用户：每周三 10 点开周会，代码评审必须两人通过。
助手：周会周三 10:00，评审需两人通过。"""

EXPECT = ["12000", "PostgreSQL", "阿里云", "FastAPI", "Vue", "Redis", "周三", "两人"]


def run(name, client):
    t0 = time.time()
    r = client.chat([{"role": "user", "content": prompts.render(prompts.EXTRACT_TRIPLES, text=DIALOGUE)}],
                    json_mode=True, num_predict=420)
    facts = _parse_facts(r["text"])
    joined = " ".join((f.get("text") or "") + (f.get("object") or "") for f in facts)
    found = [e for e in EXPECT if e in joined]
    print(json.dumps({
        "model": name, "latency": round(time.time() - t0, 1), "n_facts": len(facts),
        "found": len(found), "expected": len(EXPECT),
        "missing": [e for e in EXPECT if e not in found],
        "kinds": sorted({f.get("kind") for f in facts}),
        "sample": [f.get("text") for f in facts[:6]],
    }, ensure_ascii=False, indent=2), flush=True)


def main():
    print("prompt:", len(prompts.render(prompts.EXTRACT_TRIPLES, text=DIALOGUE)), "chars", flush=True)
    run("qwen2.5:1.5b (local CPU)", OllamaClient("qwen2.5:1.5b"))
    run("kilo-auto/free (cloud)",
        OpenAICompatClient("kilo-auto/free", base=config.FORWARD_BASE, key=config.FORWARD_KEY))


if __name__ == "__main__":
    main()
