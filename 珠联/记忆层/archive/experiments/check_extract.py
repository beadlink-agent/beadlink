"""一把自查清单的探针：六种记坏各设一个陷阱，看抽取器有没有被拦住。"""
import json
import os
import sys

here = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(os.path.dirname(here), "dbmt"))

import config  # noqa: E402
import prompts  # noqa: E402
from agent import _parse_facts  # noqa: E402
from clients import OllamaClient, OpenAICompatClient  # noqa: E402

DIALOGUE = """用户：晚上好呀，今天辛苦了。
助手：晚上好，不辛苦。
用户：RustCraft 的服我放到 /home/xiaoao/rustcraft-local/ 了，端口用 34076，别用 34077。
助手：好，34076。
用户：预算从每月 8000 改成 15000。
助手：改成 15000 了。
用户：周会必须两人到齐才开，而且绝对不能改到周一。
助手：明白。"""

CHECKS = {
    "细节·路径": ["rustcraft-local"],
    "细节·端口": ["34076"],
    "新旧·旧值": ["8000"],
    "反义·必须": ["必须"],
    "反义·否定": ["不能"],
}


def main():
    model = sys.argv[1] if len(sys.argv) > 1 else "lfm3"
    if model.startswith("ollama:"):
        client = OllamaClient(model.split(":", 1)[1])
    elif model.startswith("deepseek"):
        from clients import DeepSeekClient
        client = DeepSeekClient(model.split(":", 1)[1] if ":" in model else "deepseek-chat")
    else:
        client = OpenAICompatClient(model, base=config.FORWARD_BASE, key=config.FORWARD_KEY)
    r = client.chat([{"role": "user", "content": prompts.render(prompts.EXTRACT_TRIPLES, text=DIALOGUE, context="")}],
                    json_mode=True, num_predict=600)
    facts = _parse_facts(r["text"])
    blob = " ".join(str(f.get("text") or "") + " " + str(f.get("object") or "") for f in facts)
    print("条数:", len(facts))
    if not facts or os.environ.get("DBMT_PROBE_RAW"):
        print("--- raw ---")
        print((r.get("text") or "")[:1200])
        print("--- end ---")
    for f in facts:
        print("  -", f.get("text"))
    print("\n自查:")
    for name, keys in CHECKS.items():
        print(f"  {name}: {'OK' if all(k in blob for k in keys) else 'MISS'}")
    print(f"  记太多·寒暄: {'LEAK' if ('晚上好' in blob or '辛苦' in blob) else 'OK'}")


if __name__ == "__main__":
    main()
