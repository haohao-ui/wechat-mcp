-- 销售学习：隔离待确认草稿，沉淀真人销售样本、候选习惯、发布版本与导入批次。

ALTER TABLE dialogue_cases ADD COLUMN published INTEGER NOT NULL DEFAULT 1;
-- 旧版“填入即人类确认 / 待确认”记录尚未观察到真实发送，先隔离出案例检索与模型注入。
UPDATE dialogue_cases
   SET published = 0
 WHERE outcome = 'filled_pending_confirmation'
    OR tone = '已填入待确认'
    OR (source_path LIKE 'feedback://%' AND outcome = 'human_accepted' AND verified_by_human = 1 AND tone = '人类确认');
DELETE FROM dialogue_cases_fts WHERE case_id IN (SELECT case_id FROM dialogue_cases WHERE published = 0);

CREATE TABLE learning_state (
    workspace_id TEXT NOT NULL,
    account_id TEXT NOT NULL,
    operator_id TEXT NOT NULL DEFAULT '本人',
    operator_confirmed INTEGER NOT NULL DEFAULT 0 CHECK(operator_confirmed IN (0,1)),
    enabled INTEGER NOT NULL DEFAULT 1 CHECK(enabled IN (0,1)),
    paused INTEGER NOT NULL DEFAULT 0 CHECK(paused IN (0,1)),
    style_enabled INTEGER NOT NULL DEFAULT 1 CHECK(style_enabled IN (0,1)),
    scope_json TEXT NOT NULL DEFAULT '[]' CHECK(json_valid(scope_json)),
    active_profile_version INTEGER NOT NULL DEFAULT 0,
    consent_epoch INTEGER NOT NULL DEFAULT 1,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY(workspace_id, account_id)
);

CREATE TABLE learning_samples (
    sample_id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL,
    account_id TEXT NOT NULL,
    operator_id TEXT NOT NULL,
    source TEXT NOT NULL,
    batch_id TEXT NOT NULL DEFAULT '',
    contact_key TEXT NOT NULL,
    contact_label TEXT NOT NULL DEFAULT '',
    scene TEXT NOT NULL DEFAULT 'general',
    customer_text TEXT NOT NULL,
    sales_text TEXT NOT NULL,
    occurred_at INTEGER NOT NULL,
    workday TEXT NOT NULL DEFAULT '',
    status TEXT NOT NULL DEFAULT 'approved' CHECK(status IN ('pending','approved','rejected','needs_review')),
    source_event TEXT NOT NULL DEFAULT '',
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    UNIQUE(workspace_id, account_id, operator_id, source, source_event)
);
CREATE INDEX idx_learning_samples_scope ON learning_samples(workspace_id, account_id, operator_id, status);

CREATE TABLE learning_drafts (
    draft_id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL,
    account_id TEXT NOT NULL,
    operator_id TEXT NOT NULL,
    contact_key TEXT NOT NULL,
    recipient TEXT NOT NULL,
    customer_text TEXT NOT NULL DEFAULT '',
    suggestions_json TEXT NOT NULL DEFAULT '[]' CHECK(json_valid(suggestions_json)),
    status TEXT NOT NULL DEFAULT 'generated',
    chosen_index INTEGER,
    filled_text TEXT NOT NULL DEFAULT '',
    final_text TEXT NOT NULL DEFAULT '',
    created_at INTEGER NOT NULL,
    filled_at INTEGER,
    observed_at INTEGER,
    updated_at INTEGER NOT NULL
);
CREATE INDEX idx_learning_drafts_scope ON learning_drafts(workspace_id, account_id, operator_id, status);

CREATE TABLE learning_candidates (
    candidate_id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL,
    account_id TEXT NOT NULL,
    operator_id TEXT NOT NULL,
    candidate_key TEXT NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('expression','strategy','terminology')),
    scene TEXT NOT NULL DEFAULT '',
    title TEXT NOT NULL,
    description TEXT NOT NULL,
    rule_json TEXT NOT NULL DEFAULT '{}' CHECK(json_valid(rule_json)),
    status TEXT NOT NULL DEFAULT 'candidate' CHECK(status IN ('candidate','approved','disabled','rejected','needs_review')),
    support INTEGER NOT NULL DEFAULT 0,
    oppose INTEGER NOT NULL DEFAULT 0,
    distinct_friends INTEGER NOT NULL DEFAULT 0,
    active_days INTEGER NOT NULL DEFAULT 0,
    evidence_json TEXT NOT NULL DEFAULT '[]' CHECK(json_valid(evidence_json)),
    risk TEXT NOT NULL DEFAULT '',
    locked INTEGER NOT NULL DEFAULT 0 CHECK(locked IN (0,1)),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    UNIQUE(workspace_id, account_id, operator_id, candidate_key)
);

CREATE TABLE learning_suppressions (
    workspace_id TEXT NOT NULL,
    account_id TEXT NOT NULL,
    operator_id TEXT NOT NULL,
    candidate_key TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY(workspace_id, account_id, operator_id, candidate_key)
);

CREATE TABLE learning_profile_versions (
    workspace_id TEXT NOT NULL,
    account_id TEXT NOT NULL,
    operator_id TEXT NOT NULL,
    version INTEGER NOT NULL,
    summary_json TEXT NOT NULL DEFAULT '{}' CHECK(json_valid(summary_json)),
    created_at INTEGER NOT NULL,
    PRIMARY KEY(workspace_id, account_id, operator_id, version)
);

CREATE TABLE learning_operators (
    workspace_id TEXT NOT NULL,
    account_id TEXT NOT NULL,
    operator_id TEXT NOT NULL,
    operator_confirmed INTEGER NOT NULL DEFAULT 0 CHECK(operator_confirmed IN (0,1)),
    active_version INTEGER NOT NULL DEFAULT 0,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY(workspace_id, account_id, operator_id)
);

CREATE TABLE learning_batches (
    batch_id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL,
    account_id TEXT NOT NULL,
    operator_id TEXT NOT NULL,
    source_name TEXT NOT NULL,
    format TEXT NOT NULL,
    total_rows INTEGER NOT NULL DEFAULT 0,
    imported_samples INTEGER NOT NULL DEFAULT 0,
    skipped_rows INTEGER NOT NULL DEFAULT 0,
    issues_json TEXT NOT NULL DEFAULT '[]' CHECK(json_valid(issues_json)),
    status TEXT NOT NULL DEFAULT 'imported' CHECK(status IN ('imported','undone')),
    created_at INTEGER NOT NULL,
    undone_at INTEGER
);
CREATE INDEX idx_learning_batches_scope ON learning_batches(workspace_id, account_id, operator_id, created_at);

PRAGMA user_version = 5;
