"""据实（知识库）闸门测试：能写、能查、能拒收。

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
    """一条齐字段的合法断言；用例里只覆盖要测的那个字段。

    引文里带着 «RRF» 这个术语、断言里也带着——真实录入就是这个样子：
    断言用中文写，但术语保留原文写法。共用实词那道闸就靠它。
    """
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


class QuoteMustShareWordWithText(unittest.TestCase):
    """引文与断言至少共用一个实词。

    防的不是措辞差异（断言允许是规范化表述），防的是「随便贴一段真原文糊过去」：
    撤掉「互相包含」之后，若不补这条，任何一段真原文都能给任何一条断言当出处。
    """

    def test_unrelated_quote_is_rejected(self):
        store, path = fresh_db()
        with self.assertRaises(ValueError) as ctx:
            store.add_claim(path, good_claim(
                text="名次的倒数求和更稳，不依赖分数尺度",
                quote="The weather in the valley stayed cold all week."))
        msg = str(ctx.exception)
        self.assertIn("实词", msg)
        self.assertEqual(store.count_claims(path), 0)

    def test_shared_word_is_accepted(self):
        store, path = fresh_db()
        cid = store.add_claim(path, good_claim())  # 引文与断言都带 RRF
        self.assertGreater(cid, 0)
        self.assertEqual(store.count_claims(path), 1)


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


class SubmitterAndChecker(unittest.TestCase):
    """第一版没有鉴权，挡不住有人给自己签「已核对」；能做的只有留痕 + 标记。"""

    def test_missing_submitted_by_is_rejected(self):
        store, path = fresh_db()
        with self.assertRaises(ValueError) as ctx:
            store.add_claim(path, good_claim(submitted_by=""))
        self.assertIn("submitted_by", str(ctx.exception))
        self.assertEqual(store.count_claims(path), 0)

    def test_missing_checked_by_is_rejected(self):
        store, path = fresh_db()
        with self.assertRaises(ValueError) as ctx:
            store.add_claim(path, good_claim(checked_by=""))
        self.assertIn("checked_by", str(ctx.exception))
        self.assertEqual(store.count_claims(path), 0)

    def test_self_check_is_accepted_and_marked(self):
        """提交人 = 核对人：允许写入（第一版只有一个 Bot 在灌数据），但必须留下可见标记。"""
        store, path = fresh_db()
        with self.assertLogs("kb.store", level="INFO") as logs:
            cid = store.add_claim(path, good_claim(submitted_by="琢玉", checked_by="琢玉"))
        row = store.get_claim(path, cid)
        self.assertEqual(row["submitted_by"], "琢玉")
        self.assertEqual(row["checked_by"], "琢玉")
        self.assertTrue(store.is_self_checked(row))
        self.assertTrue(any("自核" in line for line in logs.output), "自核必须留下可见标记")

    def test_normal_check_is_not_marked_self(self):
        store, path = fresh_db()
        cid = store.add_claim(path, good_claim())
        self.assertFalse(store.is_self_checked(store.get_claim(path, cid)))


class StopwordsDoNotBindTextToQuote(unittest.TestCase):
    """虚词交集不算交集。

    没有停用词表时，两段完全不相干的英文只要都出现 the / is 就能互相当出处——
    这道闸在英文上等于没有。所以英文虚词整词剔除、中文虚词在切二元组之前按字剔除。
    """

    def test_only_stopwords_in_common_is_rejected(self):
        store, path = fresh_db()
        with self.assertRaises(ValueError) as ctx:
            store.add_claim(path, good_claim(
                text="The method is worth trying for that reason",
                quote="This is the story of it in the end"))
        msg = str(ctx.exception)
        self.assertIn("实词", msg)
        self.assertEqual(store.count_claims(path), 0)

    def test_one_content_word_in_common_is_accepted(self):
        store, path = fresh_db()
        cid = store.add_claim(path, good_claim(
            text="Our ranking is computed this way",
            quote="Ranking quality is what we care about here."))
        self.assertGreater(cid, 0)
        self.assertEqual(store.count_claims(path), 1)


class TextStoredVerbatim(unittest.TestCase):
    """存储保留原样，归一化只发生在比较时。

    为什么要这条：归一化（压缩空白 + 转小写）本来是给「断言指纹」和「共用实词比较」用的，
    拿它的输出直接当要存的值，等于用比较用的中间量覆盖原始数据——专有名词的写法本身就是信息。
    """

    def test_stored_text_keeps_case(self):
        store, path = fresh_db()
        text = "DeepSeek-R1-Zero 放弃神经奖励模型，因为 reward hacking"
        cid = store.add_claim(path, good_claim(
            text=text, quote="DeepSeek-R1-Zero abandons the neural reward model."))
        row = store.get_claim(path, cid)
        self.assertEqual(row["text"], text, "读回的 text 必须与提交的逐字相同（含大小写）")
        self.assertEqual(row["claim_hash"], store.claim_hash(text),
                         "指纹仍按归一化算，不随存储写法变化")

    def test_normalize_is_still_used_for_comparison(self):
        store, path = fresh_db()
        self.assertEqual(store.normalize_text("RRF   大写"), "rrf 大写", "归一化本身没被削弱")
        self.assertEqual(store.claim_hash("RRF 用名次"), store.claim_hash("rrf 用名次"),
                         "大小写不同的同一断言仍是同一个指纹")
        self.assertTrue(store.shared_tokens("RRF 用名次", "rrf sums ranks"),
                        "共用实词的比较仍是大小写不敏感的")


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
