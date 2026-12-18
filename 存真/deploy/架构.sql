-- 存真 · 记忆库结构（schema v3）
-- 用法：python -c "import sqlite3;sqlite3.connect(r'..\data\memory.db').executescript(open('架构.sql',encoding='utf-8').read())"
-- 或者直接用「一键部署.ps1」，它会调用本文件建库。

CREATE TABLE IF NOT EXISTS facts (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  ts TEXT, session TEXT, turn INTEGER,
  topic TEXT DEFAULT '', subject TEXT DEFAULT '', predicate TEXT DEFAULT '',
  object TEXT DEFAULT '', kind TEXT DEFAULT 'fact',
  confidence REAL DEFAULT 0.8, importance REAL DEFAULT 0.5,
  source TEXT DEFAULT '', status TEXT DEFAULT 'active',
  supersedes INTEGER DEFAULT 0, superseded_at TEXT, text TEXT, embedding BLOB,
  reps INTEGER DEFAULT 0, last_seen TEXT, scenario TEXT DEFAULT '',
  evidence TEXT DEFAULT '', verified INTEGER DEFAULT 1, hedged INTEGER DEFAULT 0
);

CREATE TABLE IF NOT EXISTS l3 (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  ts TEXT, session TEXT, turn INTEGER, role TEXT, content TEXT, embedding BLOB
);

CREATE TABLE IF NOT EXISTS l1 (
  id INTEGER PRIMARY KEY CHECK (id = 1),
  summary TEXT NOT NULL DEFAULT '',
  updated TEXT
);

CREATE TABLE IF NOT EXISTS meta (k TEXT PRIMARY KEY, v TEXT);

CREATE INDEX IF NOT EXISTS idx_facts_status ON facts(status);
CREATE INDEX IF NOT EXISTS idx_facts_ts ON facts(ts desc);
CREATE INDEX IF NOT EXISTS idx_l3_session ON l3(session);

-- 不变量：同一个槽（主语+谓语）永远只允许一条 active。
CREATE UNIQUE INDEX IF NOT EXISTS ux_facts_active_slot
ON facts(lower(trim(subject)), lower(trim(predicate)))
WHERE status = 'active' AND trim(subject) <> '' AND trim(predicate) <> '';

INSERT OR REPLACE INTO meta(k, v) VALUES ('schema_version', '3');
INSERT OR IGNORE INTO l1(id, summary, updated) VALUES (1, '', datetime('now'));
