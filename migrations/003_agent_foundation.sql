-- 共享智能体基座：业务知识库、脱敏沟通案例库、客户长期记忆、行业风格画像与每日用量统计

CREATE TABLE knowledge_docs (
    doc_id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL DEFAULT 'default',
    source_path TEXT NOT NULL,
    content_hash TEXT NOT NULL,
    category TEXT NOT NULL CHECK(category IN ('fact', 'rule', 'redline', 'product')),
    title TEXT NOT NULL,
    content TEXT NOT NULL,
    active INTEGER NOT NULL DEFAULT 1 CHECK(active IN (0, 1)),
    updated_at INTEGER NOT NULL
);
CREATE INDEX idx_knowledge_workspace ON knowledge_docs(workspace_id, active, category);
CREATE UNIQUE INDEX idx_knowledge_source ON knowledge_docs(workspace_id, source_path);

CREATE TABLE dialogue_cases (
    case_id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL DEFAULT 'default',
    source_path TEXT NOT NULL,
    content_hash TEXT NOT NULL,
    scene_tag TEXT NOT NULL,
    customer_text TEXT NOT NULL,
    agent_reply TEXT NOT NULL,
    outcome TEXT NOT NULL DEFAULT '',
    tone TEXT NOT NULL DEFAULT '',
    verified_by_human INTEGER NOT NULL DEFAULT 0 CHECK(verified_by_human IN (0, 1)),
    created_at INTEGER NOT NULL
);
CREATE INDEX idx_cases_workspace ON dialogue_cases(workspace_id, scene_tag, verified_by_human);

CREATE TABLE customer_memories (
    memory_id TEXT PRIMARY KEY,
    platform TEXT NOT NULL,
    account_id TEXT NOT NULL,
    customer_key TEXT NOT NULL,
    fact_type TEXT NOT NULL,
    content TEXT NOT NULL,
    source_ref TEXT NOT NULL DEFAULT '',
    updated_at INTEGER NOT NULL
);
CREATE INDEX idx_customer_memories_key ON customer_memories(platform, account_id, customer_key);

CREATE TABLE style_profiles (
    profile_id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL UNIQUE,
    industry TEXT NOT NULL DEFAULT '',
    style_guide TEXT NOT NULL DEFAULT '',
    terminology_json TEXT NOT NULL DEFAULT '[]' CHECK(json_valid(terminology_json)),
    updated_at INTEGER NOT NULL
);

CREATE TABLE token_usage_daily (
    usage_date TEXT NOT NULL,
    workspace_id TEXT NOT NULL DEFAULT 'default',
    input_tokens INTEGER NOT NULL DEFAULT 0,
    output_tokens INTEGER NOT NULL DEFAULT 0,
    total_tokens INTEGER NOT NULL DEFAULT 0,
    daily_limit INTEGER NOT NULL DEFAULT 20000000,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY(usage_date, workspace_id)
);

-- 全文检索虚拟表（支撑业务知识与历史沟通案例快速召回）
CREATE VIRTUAL TABLE knowledge_docs_fts USING fts5(
    doc_id UNINDEXED,
    title,
    content
);

CREATE VIRTUAL TABLE dialogue_cases_fts USING fts5(
    case_id UNINDEXED,
    scene_tag,
    customer_text,
    agent_reply
);

PRAGMA user_version = 3;
