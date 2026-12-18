"""命令行入口的闸门测试：在工作目录之外调用，证明别的 Bot 用得上。

要点：cwd 故意放在项目之外（临时目录），只给绝对的启动脚本路径——
如果哪天真要靠「先 cd 到项目」才能跑，这几个用例会先红。

跑法：
    python -m unittest discover -s tests -v
"""
from __future__ import annotations

import json
import os
import sqlite3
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


def other_claim(**over) -> dict:
    """第二条能过闸的断言：与第一条引文不同（同一段引文不许撑两个结论）。"""
    base = good_claim(text="Our ranking is computed this way",
                      quote="Ranking quality is what we care about here.",
                      locator="§4.1")
    base.update(over)
    return base


class CliCase(unittest.TestCase):
    """公共夹具：一份独立库 + 一个项目外的工作目录。"""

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

    def add(self, claim=None) -> int:
        res = self.run_kb("add", "-", stdin=json.dumps(claim or good_claim(), ensure_ascii=False))
        self.assertEqual(res.returncode, 0, res.stderr)
        return json.loads(res.stdout.strip().splitlines()[-1])["id"]

    def write_skill(self, name: str, body: str) -> str:
        """造一个技能文件：目录名就是 skill 名，内容里放 [据实:#id] 标记。"""
        d = os.path.join(self.dir, "skills", name)
        os.makedirs(d, exist_ok=True)
        p = os.path.join(d, "SKILL.md")
        with open(p, "w", encoding="utf-8") as fh:
            fh.write(body)
        return p

    def sql(self, statement: str, params: tuple = ()) -> None:
        conn = sqlite3.connect(self.db)
        try:
            conn.execute(statement, params)
            conn.commit()
        finally:
            conn.close()


class CliOutsideProject(CliCase):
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
        claim_id = self.add()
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
        claim_id = self.add()
        res = self.run_kb("verify", str(claim_id), "--by", "鉴真")
        self.assertEqual(res.returncode, 0, res.stderr)
        row = json.loads(self.run_kb("get", str(claim_id)).stdout.strip().splitlines()[-1])["claim"]
        self.assertTrue(row["check_state"].startswith("cross_checked@"), row["check_state"])
        self.assertTrue(row["check_state"].endswith("#" + quote_hash(row["quote"])),
                        "痕迹里的哈希必须等于这条引文自己的哈希")
        self.assertEqual(row["checked_by"], "鉴真")
        self.assertFalse(row["self_checked"])

    def test_verify_by_submitter_is_marked_self(self):
        claim_id = self.add()
        res = self.run_kb("verify", str(claim_id), "--by", "琢玉")
        self.assertEqual(res.returncode, 0, res.stderr)
        self.assertIn("自核", res.stderr + res.stdout, "自核必须说出来，不许沉默")
        row = json.loads(self.run_kb("get", str(claim_id)).stdout.strip().splitlines()[-1])["claim"]
        self.assertTrue(row["self_checked"])


class EmbeddingHealth(CliCase):
    """向量的健康计数：上检索之前必须能一眼查出「有几条 active 但没向量」。"""

    def test_health_counts_active_rows_without_embedding(self):
        self.add()
        self.add(other_claim())
        res = self.run_kb("health")
        self.assertEqual(res.returncode, 0, res.stderr)
        payload = json.loads(res.stdout.strip().splitlines()[-1])
        self.assertEqual(payload["active_total"], 2)
        self.assertEqual(payload["active_without_embedding"], 2)

    def test_health_does_not_count_archived_rows(self):
        a = self.add()
        self.sql("UPDATE claims SET status = 'archived' WHERE id = ?", (a,))
        payload = json.loads(self.run_kb("health").stdout.strip().splitlines()[-1])
        self.assertEqual(payload["active_total"], 0)
        self.assertEqual(payload["active_without_embedding"], 0)


class SkillRefs(CliCase):
    """skill 与知识的绑定：反查、幂等、以及「知识变了 skill 要重审」。"""

    def test_bind_then_refs_finds_only_that_skill(self):
        a = self.add()
        b = self.add(other_claim())
        pa = self.write_skill("alpha", "第一处 [据实:#%d]\n" % a)
        pb = self.write_skill("beta", "另一处 [据实:#%d]\n" % b)
        self.assertEqual(self.run_kb("bind-skill", pa).returncode, 0)
        self.assertEqual(self.run_kb("bind-skill", pb).returncode, 0)

        res = self.run_kb("refs", str(a))
        self.assertEqual(res.returncode, 0, res.stderr)
        payload = json.loads(res.stdout.strip().splitlines()[-1])
        names = [s["skill_name"] for s in payload["skills"]]
        self.assertEqual(names, ["alpha"], "别的 skill 不该混进来")

        res_b = json.loads(self.run_kb("refs", str(b)).stdout.strip().splitlines()[-1])
        self.assertEqual([s["skill_name"] for s in res_b["skills"]], ["beta"])

    def test_bind_twice_is_idempotent(self):
        a = self.add()
        p = self.write_skill("alpha", "[据实:#%d] 与 [据实:#%d]\n" % (a, a))
        first = self.run_kb("bind-skill", p)
        self.assertEqual(first.returncode, 0, first.stderr)
        self.assertEqual(json.loads(first.stdout.strip().splitlines()[-1])["added"], 1,
                         "同一文件里重复写同一个 id 只登记一条")
        second = self.run_kb("bind-skill", p)
        self.assertEqual(second.returncode, 0, second.stderr)
        again = json.loads(second.stdout.strip().splitlines()[-1])
        self.assertEqual(again["added"], 0)
        self.assertEqual(again["removed"], 0, "文件没变，表也不该变")

        refs = json.loads(self.run_kb("refs", str(a)).stdout.strip().splitlines()[-1])
        self.assertEqual(len(refs["skills"]), 1, "重复执行不许让引用表长行")

    def test_bind_second_run_drops_the_removed_ref(self):
        """文件里删掉一条引用，表里那行必须跟着消失——否则 check-skill 会报一条凭空多出来的引用。"""
        a = self.add()
        b = self.add(other_claim())
        p = self.write_skill("alpha", "[据实:#%d] 与 [据实:#%d]\n" % (a, b))
        self.assertEqual(self.run_kb("bind-skill", p).returncode, 0)
        for cid in (a, b):
            refs = json.loads(self.run_kb("refs", str(cid)).stdout.strip().splitlines()[-1])
            self.assertEqual([s["skill_name"] for s in refs["skills"]], ["alpha"])

        self.write_skill("alpha", "只留这一条 [据实:#%d]\n" % a)
        res = self.run_kb("bind-skill", p)
        self.assertEqual(res.returncode, 0, res.stderr)
        payload = json.loads(res.stdout.strip().splitlines()[-1])
        self.assertEqual(payload["added"], 0)
        self.assertEqual(payload["removed"], 1)

        kept = json.loads(self.run_kb("refs", str(a)).stdout.strip().splitlines()[-1])
        self.assertEqual([s["skill_name"] for s in kept["skills"]], ["alpha"])
        gone = json.loads(self.run_kb("refs", str(b)).stdout.strip().splitlines()[-1])
        self.assertEqual(gone["skills"], [])
        self.assertIn("没有 skill 引用它", self.run_kb("refs", str(b)).stdout)

    def test_bind_empty_file_clears_rows_and_says_so(self):
        a = self.add()
        p = self.write_skill("alpha", "[据实:#%d]\n" % a)
        self.assertEqual(self.run_kb("bind-skill", p).returncode, 0)

        self.write_skill("alpha", "# 这个技能现在不引用任何知识了\n")
        res = self.run_kb("bind-skill", p)
        self.assertEqual(res.returncode, 0, res.stderr)
        payload = json.loads(res.stdout.strip().splitlines()[-1])
        self.assertEqual(payload["removed"], 1)
        self.assertIn("不引用任何知识", res.stdout + res.stderr, "清空了要明说，别静默成功")

        refs = json.loads(self.run_kb("refs", str(a)).stdout.strip().splitlines()[-1])
        self.assertEqual(refs["skills"], [])

    def test_bind_missing_file_is_still_an_error(self):
        res = self.run_kb("bind-skill", os.path.join(self.dir, "nope.md"))
        self.assertNotEqual(res.returncode, 0)
        self.assertIn("找不到", res.stderr)

    def test_check_skill_ok_then_quote_changed_is_pending_review(self):
        a = self.add()
        self.assertEqual(self.run_kb("verify", str(a), "--by", "鉴真").returncode, 0)
        p = self.write_skill("alpha", "[据实:#%d]\n" % a)
        self.assertEqual(self.run_kb("bind-skill", p).returncode, 0)

        ok = self.run_kb("check-skill", "alpha")
        self.assertEqual(ok.returncode, 0, ok.stderr + ok.stdout)
        self.assertIn("正常", ok.stdout)

        # 人为把引文改一个字：痕迹里钉的哈希就对不上了
        self.sql("UPDATE claims SET quote = quote || 'x' WHERE id = ?", (a,))

        bad = self.run_kb("check-skill", "alpha")
        self.assertNotEqual(bad.returncode, 0, "引文被改过必须报非 0")
        self.assertIn("待重审", bad.stdout + bad.stderr)
        self.assertIn("哈希", bad.stdout + bad.stderr)

    def test_refs_on_unreferenced_claim_says_so(self):
        a = self.add()
        res = self.run_kb("refs", str(a))
        self.assertEqual(res.returncode, 0)
        payload = json.loads(res.stdout.strip().splitlines()[-1])
        self.assertEqual(payload["skills"], [])
        self.assertIn("没有 skill 引用它", res.stdout, "空结果要明说，不许返回一个空数组就走")

    def test_check_skill_archived_is_pending_review(self):
        a = self.add()
        self.assertEqual(self.run_kb("verify", str(a), "--by", "鉴真").returncode, 0)
        p = self.write_skill("alpha", "[据实:#%d]\n" % a)
        self.assertEqual(self.run_kb("bind-skill", p).returncode, 0)
        self.sql("UPDATE claims SET status = 'archived' WHERE id = ?", (a,))

        res = self.run_kb("check-skill", "alpha")
        self.assertNotEqual(res.returncode, 0)
        self.assertIn("待重审", res.stdout + res.stderr)
        self.assertIn("作废", res.stdout + res.stderr)


if __name__ == "__main__":
    unittest.main()
