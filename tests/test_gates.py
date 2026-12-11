"""据实（知识库）第一批闸门测试：能写、能查、能拒收。

先写、先红、再实现（小满 2026-12-11 的要求）。跑法：
    python -m unittest discover -s tests -v
"""
from __future__ import annotations

import importlib
import os
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))


def fresh_db():
    """每个用例一份独立的临时库，避免相互污染。"""
    from kb import store  # 延迟导入：实现之前这里会报 ImportError，正是「先红」
    path = os.path.join(tempfile.mkdtemp(prefix="kb-test-"), "kb.db")
    store.init_db(path)
    return store, path


def good_claim(**over):
    """一条齐字段的合法断言；用例里只覆盖要测的那个字段。"""
    base = {
        "text": "RRF 用名次的倒数求和，不依赖分数尺度",
        "ref_id": "arXiv:2601.01234",
        "locator": "§3.2",
        "quote": "Reciprocal Rank Fusion sums the reciprocal of each ranking position.",
        "collected_at": "2026-01-08",
        "check_state": "unchecked",
    }
    base.update(over)
    return base


class MissingReference(unittest.TestCase):
    def test_no_ref_id_is_rejected_and_row_count_unchanged(self):
        store, path = fresh_db()
        before = store.count_claims(path)
        with self.assertRaises(ValueError) as ctx:
            store.add_claim(path, good_claim(ref_id=""))
        self.assertIn("ref_id", str(ctx.exception))
        self.assertEqual(store.count_claims(path), before, "被拒的写入不许留下任何行")


class QuoteTooLong(unittest.TestCase):
    def test_quote_over_400_is_rejected_and_reports_overflow(self):
        store, path = fresh_db()
        before = store.count_claims(path)
        with self.assertRaises(ValueError) as ctx:
            store.add_claim(path, good_claim(quote="x" * 412))
        msg = str(ctx.exception)
        self.assertIn("412", msg, "要报出实际长度")
        self.assertIn("超出 12", msg, "要报出超出多少字符，提交方才知道拆哪里")
        self.assertIn("quote", msg)
        self.assertEqual(store.count_claims(path), before)


class OneQuoteTwoConclusions(unittest.TestCase):
    def test_same_quote_different_assertion_is_rejected(self):
        store, path = fresh_db()
        first = store.add_claim(path, good_claim())
        self.assertGreater(first, 0)
        with self.assertRaises(ValueError) as ctx:
            store.add_claim(path, good_claim(text="RRF 是微软研究院提出的（另一条断言）"))
        self.assertIn("引文", str(ctx.exception))
        self.assertEqual(store.count_claims(path), 1)


class CheckStateNeedsTrace(unittest.TestCase):
    def test_claimed_check_without_trace_is_rejected(self):
        store, path = fresh_db()
        with self.assertRaises(ValueError) as ctx:
            store.add_claim(path, good_claim(check_state="cross_checked"))
        self.assertIn("痕迹", str(ctx.exception))

    def test_claimed_check_with_matching_trace_is_accepted(self):
        store, path = fresh_db()
        q = good_claim()["quote"]
        trace = store.check_state_trace("cross_checked", q, "2026-12-11")
        cid = store.add_claim(path, good_claim(check_state=trace))
        self.assertGreater(cid, 0)

    def test_trace_for_other_quote_is_rejected(self):
        store, path = fresh_db()
        trace = store.check_state_trace("cross_checked", "别的原文", "2026-12-11")
        with self.assertRaises(ValueError):
            store.add_claim(path, good_claim(check_state=trace))


class HappyPath(unittest.TestCase):
    def test_write_then_read_back(self):
        store, path = fresh_db()
        cid = store.add_claim(path, good_claim())
        row = store.get_claim(path, cid)
        self.assertEqual(row["ref_id"], "arXiv:2601.01234")
        self.assertEqual(row["locator"], "§3.2")
        self.assertEqual(row["collected_at"], "2026-01-08")
        self.assertEqual(len(row["claim_hash"]), 16)
        self.assertEqual(row["claim_hash"], store.claim_hash(good_claim()["text"]))


class ApiLayer(unittest.TestCase):
    def test_api_returns_400_instead_of_raising(self):
        from kb import api, store
        path = os.path.join(tempfile.mkdtemp(prefix="kb-api-"), "kb.db")
        store.init_db(path)
        status, body = api.learn(path, good_claim(locator=""))
        self.assertEqual(status, 400)
        self.assertIn("locator", body["error"])
        self.assertEqual(store.count_claims(path), 0)


if __name__ == "__main__":
    unittest.main()
