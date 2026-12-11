"""命令行入口的闸门测试：在工作目录之外调用，证明别的 Bot 用得上。

要点：cwd 故意放在项目之外（临时目录），只给绝对的启动脚本路径——
如果哪天真要靠「先 cd 到项目」才能跑，这几个用例会先红。

跑法：
    python -m unittest discover -s tests -v
"""
from __future__ import annotations

import json
import os
import subprocess
import sys
import tempfile
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
LAUNCHER = os.path.join(ROOT, "kb.py")
sys.path.insert(0, ROOT)

from kb.validate import quote_hash  # noqa: E402 —— 测试要自己算一遍痕迹里的哈希


def good_claim(**over) -> dict:
    base = {
        "text": "RRF 用名次的倒数求和，不依赖分数尺度",
        "ref_id": "arXiv:2601.01234",
        "locator": "§3.2",
        "quote": "RRF (Reciprocal Rank Fusion) sums the reciprocal of each ranking position.",
        "collected_at": "2026-01-08",
        "check_state": "unchecked",
        "submitted_by": "琢玉",
        "checked_by": "鉴真",
    }
    base.update(over)
    return base


class CliOutsideProject(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.mkdtemp(prefix="kb-cli-")
        self.db = os.path.join(self.dir, "kb.db")
        # 故意用另一个目录当工作目录：不 cd 到项目，也不设 PYTHONPATH
        self.elsewhere = tempfile.mkdtemp(prefix="kb-cwd-")

    def run_kb(self, *args, stdin=None, db=None):
        env = dict(os.environ, PYTHONIOENCODING="utf-8")
        cmd = [sys.executable, LAUNCHER, *args, "--db", db or self.db]
        return subprocess.run(cmd, input=stdin, capture_output=True, text=True,
                              encoding="utf-8", cwd=self.elsewhere, env=env)

    def test_add_valid_claim_from_stdin(self):
        res = self.run_kb("add", "-", stdin=json.dumps(good_claim(), ensure_ascii=False))
        self.assertEqual(res.returncode, 0, res.stderr)
        payload = json.loads(res.stdout.strip().splitlines()[-1])
        self.assertTrue(payload["ok"])
        self.assertGreater(payload["id"], 0)

    def test_add_missing_ref_id_exits_nonzero_with_reason(self):
        res = self.run_kb("add", "-", stdin=json.dumps(good_claim(ref_id=""), ensure_ascii=False))
        self.assertNotEqual(res.returncode, 0, "被拒必须给非 0 退出码")
        self.assertIn("ref_id", res.stderr, "错误原文要打到 stderr，不许吞")

    def test_get_reads_back(self):
        added = self.run_kb("add", "-", stdin=json.dumps(good_claim(), ensure_ascii=False))
        claim_id = json.loads(added.stdout.strip().splitlines()[-1])["id"]
        res = self.run_kb("get", str(claim_id))
        self.assertEqual(res.returncode, 0, res.stderr)
        row = json.loads(res.stdout.strip().splitlines()[-1])["claim"]
        self.assertEqual(row["id"], claim_id)
        self.assertEqual(row["ref_id"], "arXiv:2601.01234")
        self.assertEqual(row["submitted_by"], "琢玉")
        self.assertEqual(row["checked_by"], "鉴真")

    def test_get_unknown_id_exits_nonzero(self):
        res = self.run_kb("get", "999")
        self.assertNotEqual(res.returncode, 0)
        self.assertIn("999", res.stderr)

    def test_verify_writes_trace_and_checker(self):
        added = self.run_kb("add", "-", stdin=json.dumps(good_claim(), ensure_ascii=False))
        claim_id = json.loads(added.stdout.strip().splitlines()[-1])["id"]
        res = self.run_kb("verify", str(claim_id), "--by", "鉴真")
        self.assertEqual(res.returncode, 0, res.stderr)
        row = json.loads(self.run_kb("get", str(claim_id)).stdout.strip().splitlines()[-1])["claim"]
        self.assertTrue(row["check_state"].startswith("cross_checked@"), row["check_state"])
        self.assertTrue(row["check_state"].endswith("#" + quote_hash(row["quote"])),
                        "痕迹里的哈希必须等于这条引文自己的哈希")
        self.assertEqual(row["checked_by"], "鉴真")
        self.assertFalse(row["self_checked"])

    def test_verify_by_submitter_is_marked_self(self):
        added = self.run_kb("add", "-", stdin=json.dumps(good_claim(), ensure_ascii=False))
        claim_id = json.loads(added.stdout.strip().splitlines()[-1])["id"]
        res = self.run_kb("verify", str(claim_id), "--by", "琢玉")
        self.assertEqual(res.returncode, 0, res.stderr)
        self.assertIn("自核", res.stderr + res.stdout, "自核必须说出来，不许沉默")
        row = json.loads(self.run_kb("get", str(claim_id)).stdout.strip().splitlines()[-1])["claim"]
        self.assertTrue(row["self_checked"])


if __name__ == "__main__":
    unittest.main()
