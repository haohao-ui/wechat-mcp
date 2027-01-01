-- 知识授权与来源目录跟踪：按来源目录保存文档贡献，聚合到 knowledge_docs；授权随文件来源持久化。

CREATE TABLE knowledge_sources (
    workspace_id TEXT NOT NULL,
    source_root TEXT NOT NULL,
    source_path TEXT NOT NULL,
    content_hash TEXT NOT NULL,
    category TEXT NOT NULL CHECK(category IN ('fact', 'rule', 'redline', 'product')),
    title TEXT NOT NULL,
    content TEXT NOT NULL,
    audience TEXT NOT NULL DEFAULT '',
    updated_at INTEGER NOT NULL,
    PRIMARY KEY(workspace_id, source_root, source_path)
);
CREATE INDEX idx_knowledge_sources_path ON knowledge_sources(workspace_id, source_path);

CREATE TABLE knowledge_managed_roots (
    workspace_id TEXT NOT NULL,
    source_root TEXT NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY(workspace_id, source_root)
);

ALTER TABLE dialogue_cases ADD COLUMN source_root TEXT NOT NULL DEFAULT '';
ALTER TABLE dialogue_cases ADD COLUMN audience TEXT NOT NULL DEFAULT '';

PRAGMA user_version = 4;
