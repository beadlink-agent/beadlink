-- 据实（知识库）第一版表结构：只存「某篇文献说了什么」，每条必须能追回原文。
-- 与存真 facts 的分工见 docs\knowledge-base-design-20261211.md 第二节。

CREATE TABLE IF NOT EXISTS claims (
  id            INTEGER PRIMARY KEY AUTOINCREMENT,
  ts            TEXT,                    -- 系统入库时间（与采集日期不同）
  text          TEXT NOT NULL,           -- 一条断言的规范化表述，给人读与检索
  kind          TEXT DEFAULT 'claim',    -- claim / definition / procedure / number
  embedding     BLOB,                    -- 向量，第一版留空（今天不做检索）
  source        TEXT DEFAULT 'cli',      -- 入库渠道：http / cli / import
  status        TEXT DEFAULT 'active',   -- active / archived
  importance    REAL DEFAULT 0.5,        -- 打分项，第一版固定 0.5

  -- 五个必填：缺一样就不许写
  ref_id        TEXT NOT NULL,           -- 文献标识：DOI / arXiv / 标准号 / 书名+版次 / 文档路径
  locator       TEXT NOT NULL,           -- 定位：页码、§3.2、小节标题、URL 片段
  quote         TEXT NOT NULL,           -- 原文逐字引用，40–400 字符
  collected_at  TEXT NOT NULL,           -- 采集日期 YYYY-MM-DD
  check_state   TEXT NOT NULL,           -- unchecked | cross_checked@日期#原文哈希 | two_sources@日期#原文哈希

  -- 谁提交、谁核对：第一版没有鉴权，挡不住自己给自己签「已核对」，
  -- 所以目标只是「留痕能查」——两者相同时按「自核」记一条日志并标记，
  -- 对外给出来源时要把自核标出来（store.is_self_checked()）。
  submitted_by  TEXT NOT NULL,
  checked_by    TEXT NOT NULL,

  -- 认「断言」不认「引文」：同一段原文若被拆成两个结论，就是拆错
  claim_hash    TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_claims_status ON claims(status);
CREATE INDEX IF NOT EXISTS idx_claims_hash   ON claims(claim_hash);
CREATE INDEX IF NOT EXISTS idx_claims_ref    ON claims(ref_id);
CREATE INDEX IF NOT EXISTS idx_claims_quote  ON claims(quote);

-- skill 与知识的引用关系。为什么单独一张表而不是去扫 skills\ 目录：
-- ① 扫目录只能回答「这个 skill 引了什么」，回答不了「这条知识被谁引用了」——而知识作废时
--    要重审的正是后者；② skill 目录在别人手里随时会变，扫出来的结果是当时那一刻的，
--    存进表里才是可核对的登记；③ 唯一键 (skill_name, claim_id) 让同一文件重复登记幂等。
CREATE TABLE IF NOT EXISTS skill_refs (
  id            INTEGER PRIMARY KEY AUTOINCREMENT,
  skill_name    TEXT NOT NULL,            -- 技能名：skills\<名字>\SKILL.md 取目录名
  claim_id      INTEGER NOT NULL,         -- 指向 claims.id；登记时校验存在，不存在就拒收
  registered_at TEXT NOT NULL,            -- 登记时间，不是引用时间
  UNIQUE (skill_name, claim_id)
);

CREATE INDEX IF NOT EXISTS idx_skill_refs_claim ON skill_refs(claim_id);
