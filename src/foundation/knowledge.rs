//! 多格式目录摄取、隐私脱敏与混合检索引擎：
//! 复用现有文档解析与看图能力，沉淀业务事实、脱敏真实沟通案例、客户记忆与行业风格画像。

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs,
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::Arc,
};

use anyhow::{Context, Result};
use rusqlite::{OptionalExtension, params};
use scraper::Html;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{
    brain::documents,
    storage::{Store, new_id, now},
};

pub type ImageDialogueExtractor = Arc<
    dyn Fn(PathBuf) -> Pin<Box<dyn Future<Output = Result<Vec<ExtractedCase>>> + Send>>
        + Send
        + Sync,
>;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExtractedCase {
    pub scene_tag: String,
    pub customer_text: String,
    pub agent_reply: String,
    pub outcome: String,
    pub tone: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct KnowledgeDocItem {
    pub doc_id: String,
    pub category: String,
    pub title: String,
    pub content: String,
    pub source_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DialogueCaseItem {
    pub case_id: String,
    pub scene_tag: String,
    pub customer_text: String,
    pub agent_reply: String,
    pub outcome: String,
    pub tone: String,
    pub verified_by_human: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StyleProfile {
    pub workspace_id: String,
    pub industry: String,
    pub style_guide: String,
    pub terminology: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IngestReport {
    pub scanned_files: usize,
    pub skipped_unchanged: usize,
    pub ingested_docs: usize,
    pub ingested_cases: usize,
    pub errors: Vec<String>,
}

/// 入库前隐私脱敏：替换手机号、邮箱及长数字账号/单号，避免跨客户隐私泄露
pub fn sanitize_pii(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        // 识别连续数字（如 11 位手机号或 >= 15 位银行卡/证件号）
        if chars[i].is_ascii_digit() {
            let start = i;
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
            }
            let digits: String = chars[start..i].iter().collect();
            let prev_is_digit = start > 0 && chars[start - 1].is_ascii_alphanumeric();
            let next_is_digit = i < chars.len() && chars[i].is_ascii_alphanumeric();
            if !prev_is_digit
                && !next_is_digit
                && digits.len() == 11
                && digits.starts_with('1')
                && digits
                    .chars()
                    .nth(1)
                    .is_some_and(|c| ('3'..='9').contains(&c))
            {
                out.push_str("[手机号]");
            } else if digits.len() >= 15 {
                out.push_str("[敏感编号]");
            } else {
                out.push_str(&digits);
            }
            continue;
        }

        // 识别邮箱地址
        if chars[i] == '@' && !out.is_empty() {
            // 回退查找用户名部分
            let prefix_chars: Vec<char> = out.chars().collect();
            let mut u_start = prefix_chars.len();
            while u_start > 0
                && (prefix_chars[u_start - 1].is_ascii_alphanumeric()
                    || matches!(prefix_chars[u_start - 1], '.' | '_' | '-' | '+'))
            {
                u_start -= 1;
            }
            let mut d_end = i + 1;
            while d_end < chars.len()
                && (chars[d_end].is_ascii_alphanumeric() || matches!(chars[d_end], '.' | '-'))
            {
                d_end += 1;
            }
            let domain: String = chars[i + 1..d_end].iter().collect();
            if u_start < prefix_chars.len() && domain.contains('.') {
                let kept: String = prefix_chars[..u_start].iter().collect();
                out = kept;
                out.push_str("[邮箱]");
                i = d_end;
                continue;
            }
        }

        out.push(chars[i]);
        i += 1;
    }

    out
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn sha256_file(path: &Path) -> Result<String> {
    let bytes = fs::read(path).with_context(|| format!("读取文件失败: {}", path.display()))?;
    Ok(sha256_hex(&bytes))
}

fn sha256_str(text: &str) -> String {
    sha256_hex(text.as_bytes())
}

fn collect_files(root: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    if !root.is_dir() {
        return Ok(());
    }
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let path = entry.path();
        if let Some(name) = path.file_name().and_then(|n| n.to_str())
            && name.starts_with('.')
        {
            continue;
        }
        if path.is_dir() {
            collect_files(&path, out)?;
        } else if path.is_file() {
            out.push(path);
        }
    }
    Ok(())
}

fn infer_category(rel_path: &str) -> &'static str {
    let lower = rel_path.to_lowercase();
    if lower.contains("redline") || lower.contains("红线") || lower.contains("禁忌") {
        "redline"
    } else if lower.contains("rule") || lower.contains("规则") || lower.contains("流程") {
        "rule"
    } else if lower.contains("product") || lower.contains("产品") || lower.contains("报价") {
        "product"
    } else {
        "fact"
    }
}

fn is_case_source(rel_path: &str) -> bool {
    let lower = rel_path.to_lowercase();
    lower.contains("case")
        || lower.contains("案例")
        || lower.contains("话术")
        || lower.contains("聊天")
        || lower.contains("对话")
}

/// 从纯文本聊天导出中切分“客户问句 + 人类回复”案例
pub fn extract_cases_from_dialogue_text(text: &str) -> Vec<ExtractedCase> {
    let mut cases = Vec::new();
    let mut current_customer = Vec::new();
    let mut current_agent = Vec::new();

    let flush = |cust: &mut Vec<String>, agent: &mut Vec<String>, out: &mut Vec<ExtractedCase>| {
        if !cust.is_empty() && !agent.is_empty() {
            out.push(ExtractedCase {
                scene_tag: "历史沟通".into(),
                customer_text: sanitize_pii(&cust.join("\n")),
                agent_reply: sanitize_pii(&agent.join("\n")),
                outcome: String::new(),
                tone: "自然真实".into(),
            });
        }
        cust.clear();
        agent.clear();
    };

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line
            .strip_prefix("客户:")
            .or_else(|| line.strip_prefix("客户："))
            .or_else(|| line.strip_prefix("对方:"))
            .or_else(|| line.strip_prefix("对方："))
        {
            if !current_agent.is_empty() {
                flush(&mut current_customer, &mut current_agent, &mut cases);
            }
            current_customer.push(rest.trim().to_string());
        } else if let Some(rest) = line
            .strip_prefix("我方:")
            .or_else(|| line.strip_prefix("我方："))
            .or_else(|| line.strip_prefix("销售:"))
            .or_else(|| line.strip_prefix("销售："))
            .or_else(|| line.strip_prefix("客服:"))
            .or_else(|| line.strip_prefix("客服："))
        {
            current_agent.push(rest.trim().to_string());
        }
    }
    flush(&mut current_customer, &mut current_agent, &mut cases);
    cases
}

fn cell_text(cell: &Value) -> String {
    match cell {
        Value::String(text) => text.trim().to_string(),
        Value::Number(number) => number.to_string(),
        Value::Bool(value) => value.to_string(),
        Value::Object(map) => match map.get("value") {
            Some(Value::String(text)) => text.trim().to_string(),
            Some(Value::Number(number)) => number.to_string(),
            Some(Value::Bool(value)) => value.to_string(),
            _ => String::new(),
        },
        _ => String::new(),
    }
}

fn extract_plain_text_from_document(path: &Path, ext: &str) -> Result<String> {
    if ext == "html" || ext == "htm" {
        let raw = fs::read(path)?;
        let decoded = documents::text_decode(&raw)?;
        let doc = Html::parse_document(&decoded);
        let text = doc
            .root_element()
            .text()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        return Ok(text);
    }

    if ext == "csv" || ext == "tsv" {
        // 表格资料保留完整列与行位置；超限时显式警告，禁止引用可能缺失的报价。
        let raw = fs::read(path)?;
        let decoded = documents::text_decode(&raw)?;
        let all_rows = if ext == "csv" {
            documents::parse_csv_simple(&decoded)
        } else {
            decoded
                .lines()
                .map(|line| line.split('\t').map(str::to_string).collect())
                .collect()
        };
        let truncated = all_rows.len() > 50001 || all_rows.iter().any(|row| row.len() > 256);
        let mut lines = Vec::new();
        for row in all_rows.iter().take(50001) {
            let mut row_str: Vec<String> = row
                .iter()
                .map(|cell| cell.trim().to_string())
                .take(256)
                .collect();
            while row_str.last().is_some_and(|cell| cell.is_empty()) {
                row_str.pop();
            }
            if row_str.iter().any(|cell| !cell.is_empty()) {
                lines.push(
                    row_str
                        .into_iter()
                        .map(|cell| {
                            if cell.is_empty() {
                                "（空）".to_string()
                            } else {
                                cell
                            }
                        })
                        .collect::<Vec<_>>()
                        .join(" | "),
                );
            }
        }
        if truncated {
            lines.push("[警告：本表格超过解析上限，内容已被截断，禁止引用本文件中未经核实的报价、币种或有效期]".to_string());
        }
        return Ok(lines.join("\n"));
    }

    let val = documents::extract(path, ext, None, None)?;
    if let Some(text) = val.get("text").and_then(Value::as_str) {
        if val.get("truncated").and_then(Value::as_bool) == Some(true) {
            return Ok(format!(
                "{text}\n[警告：文档内容超过解析上限，已截断，禁止引用文中未经核实的报价、币种或有效期]"
            ));
        }
        return Ok(text.to_string());
    }
    if let Some(sheets) = val.get("sheets").and_then(Value::as_array) {
        let mut lines = Vec::new();
        let mut truncated = val
            .get("truncated")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        for sheet in sheets {
            if let Some(name) = sheet.get("name").and_then(Value::as_str) {
                lines.push(format!("[工作表: {name}]"));
            }
            if sheet.get("truncated").and_then(Value::as_bool) == Some(true) {
                truncated = true;
            }
            if let Some(rows) = sheet.get("rows").and_then(Value::as_array) {
                for row in rows {
                    if let Some(cells) = row.as_array() {
                        // 保留列位置：空单元格用（空）占位，避免后面的档位价格/币种/有效期被压到错误列。
                        let mut row_str: Vec<String> = cells.iter().map(cell_text).collect();
                        while row_str.last().is_some_and(|cell| cell.is_empty()) {
                            row_str.pop();
                        }
                        if row_str.iter().any(|cell| !cell.is_empty()) {
                            lines.push(
                                row_str
                                    .into_iter()
                                    .map(|cell| {
                                        if cell.is_empty() {
                                            "（空）".to_string()
                                        } else {
                                            cell
                                        }
                                    })
                                    .collect::<Vec<_>>()
                                    .join(" | "),
                            );
                        }
                    }
                }
            }
        }
        if truncated {
            lines.push(
                "[警告：本工作表超过解析上限，内容已被截断，禁止引用本文件中未经核实的报价、币种或有效期]"
                    .to_string(),
            );
        }
        return Ok(lines.join("\n"));
    }
    Ok(val.to_string())
}

#[derive(Debug, Clone)]
struct WeightedTerm {
    text: String,
    weight: f64,
    strong: bool,
}

const DOMAIN_KEYWORDS: &[&str] = &[
    "报价",
    "报价单",
    "单价",
    "价格",
    "价格表",
    "总价",
    "费用",
    "多少钱",
    "优惠",
    "折扣",
    "型号",
    "产品",
    "产品名称",
    "库存",
    "交期",
    "发货",
    "发货时间",
    "开票",
    "发票",
    "付款",
    "数量",
    "采购",
    "价目表",
    "币种",
    "有效期",
];

const STOP_BIGRAMS: &[&str] = &[
    "什么",
    "怎么",
    "这个",
    "那个",
    "我们",
    "你们",
    "他们",
    "可以",
    "一个",
    "不是",
    "没有",
    "已经",
    "现在",
    "今天",
    "如果",
    "的话",
    "然后",
    "但是",
    "因为",
    "所以",
    "需要",
    "还是",
    "就是",
    "可能",
    "应该",
    "进行",
    "一下",
    "这边",
    "那边",
    "您好",
    "请问",
    "是否",
    "以及",
    "或者",
    "并且",
    "多少",
    "知道",
    "不知",
    "能够",
    "重新",
    "麻烦",
    "谢谢",
    "好的",
    "这样",
    "那样",
    "如何",
    "是不",
    "不是",
    "有没",
    "能不",
    "为什",
    "么样",
    "怎么样",
    "时候",
    "目前",
];

fn is_cjk_search_char(ch: char) -> bool {
    ('\u{4E00}'..='\u{9FFF}').contains(&ch) || ('\u{3400}'..='\u{4DBF}').contains(&ch)
}

fn extract_weighted_terms(raw: &str) -> Vec<WeightedTerm> {
    let mut terms: Vec<WeightedTerm> = Vec::new();
    let mut push = |text: String, weight: f64, strong: bool| {
        if text.is_empty() {
            return;
        }
        if let Some(existing) = terms.iter_mut().find(|item| item.text == text) {
            if weight > existing.weight {
                existing.weight = weight;
            }
            existing.strong = existing.strong || strong;
        } else {
            terms.push(WeightedTerm {
                text,
                weight,
                strong,
            });
        }
    };

    let mut ascii = String::new();
    let mut cjk = String::new();

    let flush_ascii = |buf: &mut String, push: &mut dyn FnMut(String, f64, bool)| {
        if buf.chars().count() >= 2 {
            let weight = if buf.chars().any(|c| c.is_ascii_digit()) {
                6.0
            } else if buf.len() >= 3 {
                2.5
            } else {
                0.8
            };
            push(std::mem::take(buf), weight, weight >= 2.5);
        } else {
            buf.clear();
        }
    };
    let flush_cjk = |buf: &mut String, push: &mut dyn FnMut(String, f64, bool)| {
        let chars: Vec<char> = buf.chars().collect();
        if chars.len() >= 2 && chars.len() <= 12 {
            push(buf.clone(), 1.5, false);
        }
        for window in chars.windows(2) {
            let bigram: String = window.iter().collect();
            if !STOP_BIGRAMS.contains(&bigram.as_str()) {
                let weight = if DOMAIN_KEYWORDS.contains(&bigram.as_str()) {
                    2.8
                } else {
                    1.0
                };
                push(bigram, weight, weight >= 2.0);
            }
        }
        buf.clear();
    };

    for ch in raw.chars().chain(std::iter::once(' ')) {
        if ch.is_ascii_alphanumeric() {
            ascii.push(ch.to_ascii_lowercase());
            if !cjk.is_empty() {
                flush_cjk(&mut cjk, &mut push);
            }
        } else if is_cjk_search_char(ch) {
            if !ascii.is_empty() {
                flush_ascii(&mut ascii, &mut push);
            }
            cjk.push(ch);
        } else {
            if !ascii.is_empty() {
                flush_ascii(&mut ascii, &mut push);
            }
            if !cjk.is_empty() {
                flush_cjk(&mut cjk, &mut push);
            }
        }
    }
    for keyword in DOMAIN_KEYWORDS {
        if raw.contains(keyword) {
            push((*keyword).to_string(), 2.8, true);
        }
    }
    terms.sort_by(|a, b| {
        b.weight
            .partial_cmp(&a.weight)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.text.cmp(&b.text))
    });
    terms.truncate(48);
    terms
}

fn extract_search_terms(raw: &str) -> Vec<String> {
    let mut terms: Vec<String> = extract_weighted_terms(raw)
        .into_iter()
        .map(|term| term.text)
        .collect();
    if terms.is_empty() && !raw.trim().is_empty() {
        terms.push(raw.trim().to_string());
    }
    terms
}

fn build_fts_query(raw: &str) -> String {
    let weighted = extract_weighted_terms(raw);
    let mut selected: Vec<String> = weighted
        .iter()
        .filter(|term| term.weight >= 2.0)
        .map(|term| term.text.replace('"', ""))
        .collect();
    if selected.is_empty() {
        selected = weighted
            .iter()
            .take(8)
            .map(|term| term.text.replace('"', ""))
            .collect();
    }
    selected
        .into_iter()
        .take(12)
        .map(|term| format!("\"{term}\""))
        .collect::<Vec<_>>()
        .join(" OR ")
}

/// 单个文件/文件夹的授权（对应宿主 agent-workspaces 配置里的 library.grants）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FileGrant {
    #[serde(default)]
    pub private: bool,
    #[serde(default)]
    pub contacts: Vec<String>,
}

impl FileGrant {
    pub fn local_only(&self) -> bool {
        !self.private && self.contacts.is_empty()
    }

    pub fn permits(&self, identifiers: &[String], group: bool) -> bool {
        if self.private && !group {
            return true;
        }
        self.contacts
            .iter()
            .any(|contact| identifiers.iter().any(|id| id == contact))
    }
}

/// audience 为空字符串表示不携带授权信息的旧数据/显式 CLI 导入；
/// 否则是 FileGrant 的 JSON，必须按当前联系人稳定 ID 校验后才允许进入模型。
fn audience_permits(raw: &str, identifiers: &[String], group: bool) -> bool {
    if raw.trim().is_empty() {
        return true;
    }
    serde_json::from_str::<FileGrant>(raw)
        .map(|grant| grant.permits(identifiers, group))
        .unwrap_or(false)
}

fn root_key(root: &Path) -> String {
    root.to_string_lossy().replace('\\', "/")
}

fn relative_key(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
        .trim_start_matches("./")
        .to_string()
}

#[derive(Clone)]
struct IngestAuth {
    root_index: usize,
    grants: BTreeMap<String, FileGrant>,
}

impl IngestAuth {
    /// 查找文件或最近上级文件夹的授权；与宿主 library::Policy::grant 的继承语义一致。
    fn grant_for(&self, rel: &str) -> Option<FileGrant> {
        let id = format!("{}/{}", self.root_index, rel);
        let mut current = id.as_str();
        loop {
            if let Some(grant) = self.grants.get(current) {
                return Some(grant.clone());
            }
            match current.rfind('/') {
                Some(pos) => current = &current[..pos],
                None => return None,
            }
        }
    }
}

/// 所有曾被托管同步记录过的 workspace（用于移除挂载/禁用工作区后的清理）。
pub async fn managed_workspace_ids(store: &Arc<Store>) -> Result<Vec<String>> {
    store
        .run(|conn| {
            let mut stmt = conn.prepare(
                "SELECT DISTINCT workspace_id FROM knowledge_managed_roots ORDER BY workspace_id",
            )?;
            let rows = stmt
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
}

/// 目录知识摄取器
pub struct KnowledgeIngestor {
    store: Arc<Store>,
    workspace_id: String,
    image_extractor: Option<ImageDialogueExtractor>,
}

impl KnowledgeIngestor {
    pub fn new(store: Arc<Store>, workspace_id: impl Into<String>) -> Self {
        Self {
            store,
            workspace_id: workspace_id.into(),
            image_extractor: None,
        }
    }

    pub fn with_image_extractor(mut self, extractor: ImageDialogueExtractor) -> Self {
        self.image_extractor = Some(extractor);
        self
    }

    /// 增量扫描目录并将业务文档、微信导出记录与聊天截图入库（显式 CLI 导入，不携带好友授权）。
    pub async fn ingest_directory(&self, root: &Path) -> Result<IngestReport> {
        self.ingest_directory_inner(root, None).await
    }

    /// 按宿主工作区授权扫描知识库目录：仅入库已授权文件，并把授权随来源文件持久化。
    pub async fn ingest_directory_authorized(
        &self,
        root: &Path,
        root_index: usize,
        grants: &BTreeMap<String, FileGrant>,
    ) -> Result<IngestReport> {
        let auth = IngestAuth {
            root_index,
            grants: grants.clone(),
        };
        let report = self.ingest_directory_inner(root, Some(&auth)).await?;
        self.mark_managed_root(root).await?;
        Ok(report)
    }

    /// 清理已经从配置中移除/撤下挂载的托管知识库目录。
    pub async fn prune_unmanaged_roots(&self, active_roots: &[PathBuf]) -> Result<()> {
        let active: Vec<String> = active_roots.iter().map(|path| root_key(path)).collect();
        let ws = self.workspace_id.clone();
        let managed: Vec<String> = self
            .store
            .run(move |conn| {
                let mut stmt = conn.prepare(
                    "SELECT source_root FROM knowledge_managed_roots WHERE workspace_id=?1",
                )?;
                let rows = stmt
                    .query_map(params![ws], |row| row.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                Ok(rows)
            })
            .await?;
        for root in managed {
            if !active.contains(&root) {
                self.remove_root_sources(&root).await?;
                self.unmark_managed_root(&root).await?;
            }
        }
        Ok(())
    }

    async fn ingest_directory_inner(
        &self,
        root: &Path,
        auth: Option<&IngestAuth>,
    ) -> Result<IngestReport> {
        let root_k = root_key(root);
        let mut files = Vec::new();
        if let Err(error) = collect_files(root, &mut files) {
            // 扫描异常时暂停引用该目录的旧资料，避免继续使用可能过期的报价。
            let _ = self.remove_root_sources(&root_k).await;
            return Err(error);
        }
        files.sort();

        let (existing_sources, existing_cases) = self.load_existing_hashes(&root_k).await?;
        let mut report = IngestReport {
            scanned_files: files.len(),
            skipped_unchanged: 0,
            ingested_docs: 0,
            ingested_cases: 0,
            errors: Vec::new(),
        };
        let mut keep_sources: HashSet<String> = HashSet::new();
        let mut keep_cases: HashSet<String> = HashSet::new();
        let mut seen_rels: HashSet<String> = HashSet::new();

        for path in files {
            let rel = relative_key(root, &path);
            seen_rels.insert(rel.clone());
            let ext = path
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_lowercase();

            let file_hash = match sha256_file(&path) {
                Ok(h) => h,
                Err(e) => {
                    report.errors.push(format!("{rel}: {e:#}"));
                    continue;
                }
            };

            // 托管模式：未授权（仅本机/无授权）的文件不入库，并在后续清理历史贡献。
            let audience = match auth {
                Some(auth) => match auth.grant_for(&rel) {
                    Some(grant) if !grant.local_only() => serde_json::to_string(&grant)?,
                    _ => continue,
                },
                None => String::new(),
            };

            if existing_sources.get(&rel).map(String::as_str) == Some(file_hash.as_str()) {
                report.skipped_unchanged += 1;
                keep_sources.insert(rel);
                continue;
            }
            if existing_cases.get(&rel).map(String::as_str) == Some(file_hash.as_str()) {
                report.skipped_unchanged += 1;
                keep_cases.insert(rel);
                continue;
            }

            if matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp") {
                let Some(extractor) = &self.image_extractor else {
                    report
                        .errors
                        .push(format!("{rel}: 未配置聊天截图识别器，已跳过"));
                    continue;
                };
                match extractor(path.clone()).await {
                    Ok(cases) => {
                        let inserted = self
                            .replace_cases(&root_k, &rel, &file_hash, cases, &audience)
                            .await?;
                        report.ingested_cases += inserted;
                        keep_cases.insert(rel);
                    }
                    Err(e) => report.errors.push(format!("{rel}: {e:#}")),
                }
                continue;
            }

            if matches!(
                ext.as_str(),
                "txt" | "md" | "csv" | "json" | "docx" | "xlsx" | "xls" | "html" | "htm"
            ) {
                match extract_plain_text_from_document(&path, &ext) {
                    Ok(text) if !text.trim().is_empty() => {
                        let cases = extract_cases_from_dialogue_text(&text);
                        if !cases.is_empty() && is_case_source(&rel) {
                            let inserted = self
                                .replace_cases(&root_k, &rel, &file_hash, cases, &audience)
                                .await?;
                            report.ingested_cases += inserted;
                            keep_cases.insert(rel);
                        } else {
                            let title = path
                                .file_stem()
                                .and_then(|s| s.to_str())
                                .unwrap_or("未命名文档")
                                .to_string();
                            let category = infer_category(&rel).to_string();
                            let clean = sanitize_pii(&text);
                            self.upsert_source(
                                &root_k, &rel, &file_hash, &category, &title, &clean, &audience,
                            )
                            .await?;
                            report.ingested_docs += 1;
                            keep_sources.insert(rel);
                        }
                    }
                    // 空文档：不保留旧贡献，避免继续引用过期价格。
                    Ok(_) => {}
                    Err(e) => report.errors.push(format!("{rel}: {e:#}")),
                }
            }
        }

        // 成功扫描后清理：已删除、撤权、解析失败或改类型的文件不再可检索。
        let stale_sources: Vec<String> = existing_sources
            .keys()
            .filter(|rel| !keep_sources.contains(*rel))
            .cloned()
            .collect();
        for rel in stale_sources {
            self.remove_source(&root_k, &rel).await?;
        }
        let stale_cases: Vec<String> = existing_cases
            .keys()
            .filter(|rel| !keep_cases.contains(*rel))
            .cloned()
            .collect();
        for rel in stale_cases {
            self.remove_cases(&root_k, &rel).await?;
        }

        // 托管模式：清理旧版全量扫描留下、但现在未授权/已不属于托管来源的同名文档行。
        if auth.is_some() {
            for rel in &seen_rels {
                if !keep_sources.contains(rel) && !keep_cases.contains(rel) {
                    self.remove_legacy_doc_if_unbacked(rel).await?;
                }
            }
        }

        Ok(report)
    }

    async fn load_existing_hashes(
        &self,
        root: &str,
    ) -> Result<(HashMap<String, String>, HashMap<String, String>)> {
        let ws = self.workspace_id.clone();
        let root = root.to_string();
        self.store
            .run(move |conn| {
                let mut sources = HashMap::new();
                let mut cases = HashMap::new();
                let mut stmt1 = conn.prepare(
                    "SELECT source_path, content_hash FROM knowledge_sources
                     WHERE workspace_id=?1 AND source_root=?2",
                )?;
                for row in stmt1.query_map(params![ws, root], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })? {
                    let (p, h) = row?;
                    sources.insert(p, h);
                }
                let mut stmt2 = conn.prepare(
                    "SELECT source_path, content_hash FROM dialogue_cases
                     WHERE workspace_id=?1 AND source_root=?2",
                )?;
                for row in stmt2.query_map(params![ws, root], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })? {
                    let (p, h) = row?;
                    cases.insert(p, h);
                }
                Ok((sources, cases))
            })
            .await
    }

    async fn upsert_source(
        &self,
        root: &str,
        rel: &str,
        content_hash: &str,
        category: &str,
        title: &str,
        content: &str,
        audience: &str,
    ) -> Result<()> {
        let ws = self.workspace_id.clone();
        let root = root.to_string();
        let rel = rel.to_string();
        let content_hash = content_hash.to_string();
        let category = category.to_string();
        let title = title.to_string();
        let content = content.to_string();
        let audience = audience.to_string();
        self.store
            .run(move |conn| {
                let tx = conn.transaction()?;
                tx.execute(
                    "INSERT INTO knowledge_sources(workspace_id, source_root, source_path, content_hash, category, title, content, audience, updated_at)
                     VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                     ON CONFLICT(workspace_id, source_root, source_path) DO UPDATE SET
                       content_hash=excluded.content_hash,
                       category=excluded.category,
                       title=excluded.title,
                       content=excluded.content,
                       audience=excluded.audience,
                       updated_at=excluded.updated_at",
                    params![ws, root, rel, content_hash, category, title, content, audience, now()],
                )?;
                rebuild_doc(&tx, &ws, &rel)?;
                tx.commit()?;
                Ok(())
            })
            .await
    }

    async fn remove_source(&self, root: &str, rel: &str) -> Result<()> {
        let ws = self.workspace_id.clone();
        let root = root.to_string();
        let rel = rel.to_string();
        self.store
            .run(move |conn| {
                let tx = conn.transaction()?;
                tx.execute(
                    "DELETE FROM knowledge_sources WHERE workspace_id=?1 AND source_root=?2 AND source_path=?3",
                    params![ws, root, rel],
                )?;
                rebuild_doc(&tx, &ws, &rel)?;
                tx.commit()?;
                Ok(())
            })
            .await
    }

    async fn remove_legacy_doc_if_unbacked(&self, rel: &str) -> Result<()> {
        let ws = self.workspace_id.clone();
        let rel = rel.to_string();
        self.store
            .run(move |conn| {
                let tx = conn.transaction()?;
                let backed: i64 = tx.query_row(
                    "SELECT count(*) FROM knowledge_sources WHERE workspace_id=?1 AND source_path=?2",
                    params![ws, rel],
                    |r| r.get(0),
                )?;
                if backed == 0 {
                    if let Some(doc_id) = tx
                        .query_row(
                            "SELECT doc_id FROM knowledge_docs WHERE workspace_id=?1 AND source_path=?2",
                            params![ws, rel],
                            |r| r.get::<_, String>(0),
                        )
                        .optional()?
                    {
                        tx.execute(
                            "DELETE FROM knowledge_docs_fts WHERE doc_id=?1",
                            params![doc_id],
                        )?;
                        tx.execute(
                            "DELETE FROM knowledge_docs WHERE doc_id=?1",
                            params![doc_id],
                        )?;
                    }
                }
                tx.commit()?;
                Ok(())
            })
            .await
    }

    async fn remove_root_sources(&self, root: &str) -> Result<()> {
        let ws = self.workspace_id.clone();
        let root = root.to_string();
        self.store
            .run(move |conn| {
                let tx = conn.transaction()?;
                let mut rels: BTreeSet<String> = BTreeSet::new();
                {
                    let mut stmt = tx.prepare(
                        "SELECT source_path FROM knowledge_sources WHERE workspace_id=?1 AND source_root=?2",
                    )?;
                    for row in stmt.query_map(params![ws, root], |r| r.get::<_, String>(0))? {
                        rels.insert(row?);
                    }
                }
                {
                    let mut stmt = tx.prepare(
                        "SELECT case_id, source_path FROM dialogue_cases WHERE workspace_id=?1 AND source_root=?2",
                    )?;
                    let rows = stmt
                        .query_map(params![ws, root], |r| {
                            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                        })?
                        .collect::<rusqlite::Result<Vec<_>>>()?;
                    for (case_id, rel) in rows {
                        tx.execute(
                            "DELETE FROM dialogue_cases_fts WHERE case_id=?1",
                            params![case_id],
                        )?;
                        rels.insert(rel);
                    }
                }
                tx.execute(
                    "DELETE FROM knowledge_sources WHERE workspace_id=?1 AND source_root=?2",
                    params![ws, root],
                )?;
                tx.execute(
                    "DELETE FROM dialogue_cases WHERE workspace_id=?1 AND source_root=?2",
                    params![ws, root],
                )?;
                for rel in rels {
                    rebuild_doc(&tx, &ws, &rel)?;
                }
                tx.commit()?;
                Ok(())
            })
            .await
    }

    async fn mark_managed_root(&self, root: &Path) -> Result<()> {
        let ws = self.workspace_id.clone();
        let root = root_key(root);
        self.store
            .run(move |conn| {
                conn.execute(
                    "INSERT INTO knowledge_managed_roots(workspace_id, source_root, updated_at)
                     VALUES(?1, ?2, ?3)
                     ON CONFLICT(workspace_id, source_root) DO UPDATE SET updated_at=excluded.updated_at",
                    params![ws, root, now()],
                )?;
                Ok(())
            })
            .await
    }

    async fn unmark_managed_root(&self, root: &str) -> Result<()> {
        let ws = self.workspace_id.clone();
        let root = root.to_string();
        self.store
            .run(move |conn| {
                conn.execute(
                    "DELETE FROM knowledge_managed_roots WHERE workspace_id=?1 AND source_root=?2",
                    params![ws, root],
                )?;
                Ok(())
            })
            .await
    }

    async fn replace_cases(
        &self,
        root: &str,
        rel: &str,
        content_hash: &str,
        cases: Vec<ExtractedCase>,
        audience: &str,
    ) -> Result<usize> {
        let ws = self.workspace_id.clone();
        let root = root.to_string();
        let rel = rel.to_string();
        let content_hash = content_hash.to_string();
        let audience = audience.to_string();
        self.store
            .run(move |conn| {
                let tx = conn.transaction()?;
                let mut old_ids = Vec::new();
                {
                    let mut stmt = tx.prepare(
                        "SELECT case_id FROM dialogue_cases WHERE workspace_id=?1 AND source_root=?2 AND source_path=?3",
                    )?;
                    for row in
                        stmt.query_map(params![ws, root, rel], |r| r.get::<_, String>(0))?
                    {
                        old_ids.push(row?);
                    }
                }
                for old_id in old_ids {
                    tx.execute(
                        "DELETE FROM dialogue_cases_fts WHERE case_id=?1",
                        params![old_id],
                    )?;
                }
                tx.execute(
                    "DELETE FROM dialogue_cases WHERE workspace_id=?1 AND source_root=?2 AND source_path=?3",
                    params![ws, root, rel],
                )?;

                let ts = now();
                let count = cases.len();
                for item in cases {
                    let case_id = new_id();
                    let cust = sanitize_pii(&item.customer_text);
                    let rep = sanitize_pii(&item.agent_reply);
                    tx.execute(
                        "INSERT INTO dialogue_cases(case_id, workspace_id, source_path, content_hash, scene_tag, customer_text, agent_reply, outcome, tone, verified_by_human, created_at, source_root, audience)
                         VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0, ?10, ?11, ?12)",
                        params![
                            case_id,
                            ws,
                            rel,
                            content_hash,
                            item.scene_tag,
                            cust,
                            rep,
                            item.outcome,
                            item.tone,
                            ts,
                            root,
                            audience
                        ],
                    )?;
                    tx.execute(
                        "INSERT INTO dialogue_cases_fts(case_id, scene_tag, customer_text, agent_reply) VALUES(?1, ?2, ?3, ?4)",
                        params![case_id, item.scene_tag, cust, rep],
                    )?;
                }
                tx.commit()?;
                Ok(count)
            })
            .await
    }

    async fn remove_cases(&self, root: &str, rel: &str) -> Result<()> {
        let ws = self.workspace_id.clone();
        let root = root.to_string();
        let rel = rel.to_string();
        self.store
            .run(move |conn| {
                let tx = conn.transaction()?;
                let mut ids = Vec::new();
                {
                    let mut stmt = tx.prepare(
                        "SELECT case_id FROM dialogue_cases WHERE workspace_id=?1 AND source_root=?2 AND source_path=?3",
                    )?;
                    for row in
                        stmt.query_map(params![ws, root, rel], |r| r.get::<_, String>(0))?
                    {
                        ids.push(row?);
                    }
                }
                for id in ids {
                    tx.execute(
                        "DELETE FROM dialogue_cases_fts WHERE case_id=?1",
                        params![id],
                    )?;
                }
                tx.execute(
                    "DELETE FROM dialogue_cases WHERE workspace_id=?1 AND source_root=?2 AND source_path=?3",
                    params![ws, root, rel],
                )?;
                tx.commit()?;
                Ok(())
            })
            .await
    }
}

/// 根据同一相对路径下所有来源目录的贡献重建聚合文档行（knowledge_docs 保留原相对路径兼容旧查询）。
fn rebuild_doc(tx: &rusqlite::Transaction<'_>, ws: &str, rel: &str) -> Result<()> {
    let mut rows: Vec<(String, String, String)> = Vec::new();
    {
        let mut stmt = tx.prepare(
            "SELECT category, title, content FROM knowledge_sources
             WHERE workspace_id=?1 AND source_path=?2 ORDER BY source_root",
        )?;
        let mapped = stmt.query_map(params![ws, rel], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        for row in mapped {
            rows.push(row?);
        }
    }
    let existing: Option<String> = tx
        .query_row(
            "SELECT doc_id FROM knowledge_docs WHERE workspace_id=?1 AND source_path=?2",
            params![ws, rel],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(doc_id) = &existing {
        tx.execute(
            "DELETE FROM knowledge_docs_fts WHERE doc_id=?1",
            params![doc_id],
        )?;
    }
    if rows.is_empty() {
        if let Some(doc_id) = existing {
            tx.execute(
                "DELETE FROM knowledge_docs WHERE doc_id=?1",
                params![doc_id],
            )?;
        }
        return Ok(());
    }
    let doc_id = existing.unwrap_or_else(new_id);
    let category = rows[0].0.clone();
    let title = rows[0].1.clone();
    let content = rows
        .iter()
        .map(|row| row.2.as_str())
        .collect::<Vec<_>>()
        .join("\n\n");
    let content_hash = sha256_str(&content);
    tx.execute(
        "INSERT INTO knowledge_docs(doc_id, workspace_id, source_path, content_hash, category, title, content, active, updated_at)
         VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, 1, ?8)
         ON CONFLICT(workspace_id, source_path) DO UPDATE SET
           content_hash=excluded.content_hash,
           category=excluded.category,
           title=excluded.title,
           content=excluded.content,
           active=1,
           updated_at=excluded.updated_at",
        params![doc_id, ws, rel, content_hash, category, title, content, now()],
    )?;
    tx.execute(
        "INSERT INTO knowledge_docs_fts(doc_id, title, content) VALUES(?1, ?2, ?3)",
        params![doc_id, title, content],
    )?;
    Ok(())
}

/// 解析当前联系人可用于授权的标识：面板显示的会话名 + 稳定好友 ID（历史库/客户表）。
/// 找不到稳定 ID 时至少保留会话名，匹配不上授权时按无权限处理（fail-closed）。
pub async fn resolve_contact_identifiers(
    store: &Arc<Store>,
    platform: &str,
    account_id: &str,
    recipient: &str,
    state_dir: Option<&Path>,
) -> Vec<String> {
    let mut ids: BTreeSet<String> = BTreeSet::new();
    let name = recipient.trim();
    if name.is_empty() {
        return Vec::new();
    }
    ids.insert(name.to_string());
    let plat = platform.to_string();
    let acct = account_id.to_string();
    let who = name.to_string();
    if let Ok(found) = store
        .run(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT customer_id FROM customers
                 WHERE platform=?1 AND account_id=?2
                   AND (display_name=?3 OR customer_id=?3 OR recipient=?3)",
            )?;
            let rows = stmt
                .query_map(params![plat, acct, who], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    {
        ids.extend(found);
    }
    if let Some(state) = state_dir {
        let db = state.join("history").join("history.sqlite3");
        if db.is_file() {
            let current_account = fs::read_to_string(state.join("current-account.json"))
                .ok()
                .and_then(|text| serde_json::from_str::<Value>(&text).ok())
                .and_then(|value| {
                    value
                        .get("account_id")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                });
            if let Ok(conn) = rusqlite::Connection::open_with_flags(
                &db,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
                    | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX
                    | rusqlite::OpenFlags::SQLITE_OPEN_URI,
            ) {
                let mut found: Vec<String> = Vec::new();
                let collect = |conn: &rusqlite::Connection,
                               found: &mut Vec<String>|
                 -> Result<()> {
                    if let Some(account) = &current_account {
                        let mut stmt = conn.prepare(
                            "SELECT contact_id FROM contacts
                             WHERE merged_into IS NULL AND account_id=?1 AND (display_name=?2 OR contact_id=?2)
                             UNION
                             SELECT n.contact_id FROM contact_names n
                             WHERE n.account_id=?1 AND (n.raw_name=?2 OR n.name_key=?2)",
                        )?;
                        let rows = stmt
                            .query_map(params![account, name], |r| r.get::<_, String>(0))?
                            .collect::<rusqlite::Result<Vec<_>>>()?;
                        found.extend(rows);
                    } else {
                        let mut stmt = conn.prepare(
                            "SELECT contact_id FROM contacts
                             WHERE merged_into IS NULL AND (display_name=?1 OR contact_id=?1)
                             UNION
                             SELECT contact_id FROM contact_names WHERE raw_name=?1 OR name_key=?1",
                        )?;
                        let rows = stmt
                            .query_map(params![name], |r| r.get::<_, String>(0))?
                            .collect::<rusqlite::Result<Vec<_>>>()?;
                        found.extend(rows);
                    }
                    Ok(())
                };
                if collect(&conn, &mut found).is_ok() {
                    ids.extend(found);
                }
            }
        }
    }
    ids.into_iter().collect()
}

/// 检索业务事实与红线规则（红线优先排序）
/// 说明：知识库可能包含报价表、产品资料等多格式文档；这里对工作区文档做分词加权打分，
/// 兼顾型号/数字（LX842、500 个）与中文关键词（报价、单价、有效期），避免中文长句整段匹配失败。
pub async fn search_knowledge(
    store: &Arc<Store>,
    workspace_id: &str,
    query_text: &str,
    limit: usize,
) -> Result<Vec<KnowledgeDocItem>> {
    search_knowledge_scoped(store, workspace_id, query_text, limit, None).await
}

/// 面向模型/销售助手的授权检索：只有当前联系人被授权的来源片段才会进入模型上下文。
pub async fn search_knowledge_for_contact(
    store: &Arc<Store>,
    workspace_id: &str,
    platform: &str,
    account_id: &str,
    recipient: &str,
    state_dir: Option<&Path>,
    query_text: &str,
    limit: usize,
) -> Result<Vec<KnowledgeDocItem>> {
    let identifiers =
        resolve_contact_identifiers(store, platform, account_id, recipient, state_dir).await;
    if identifiers.is_empty() {
        return Ok(Vec::new());
    }
    search_knowledge_scoped(store, workspace_id, query_text, limit, Some(&identifiers)).await
}

async fn search_knowledge_scoped(
    store: &Arc<Store>,
    workspace_id: &str,
    query_text: &str,
    limit: usize,
    contact_ids: Option<&[String]>,
) -> Result<Vec<KnowledgeDocItem>> {
    let ws = workspace_id.to_string();
    let terms = extract_weighted_terms(query_text);
    let limit = limit.clamp(1, 20);
    let contact_ids = contact_ids.map(|ids| ids.to_vec());

    store
        .run(move |conn| {
            if terms.is_empty() {
                return Ok(Vec::new());
            }
            let mut stmt = conn.prepare(
                "SELECT doc_id, category, title, content, source_path
                 FROM knowledge_docs
                 WHERE workspace_id = ?1 AND active = 1
                 ORDER BY updated_at DESC
                 LIMIT 1000",
            )?;
            let mut source_stmt = conn.prepare(
                "SELECT content, audience FROM knowledge_sources
                 WHERE workspace_id=?1 AND source_path=?2 ORDER BY source_root",
            )?;
            let mut scored: Vec<(f64, KnowledgeDocItem)> = Vec::new();
            for row in stmt.query_map(params![&ws], |r| {
                Ok(KnowledgeDocItem {
                    doc_id: r.get(0)?,
                    category: r.get(1)?,
                    title: r.get(2)?,
                    content: r.get(3)?,
                    source_path: r.get(4)?,
                })
            })? {
                let mut doc = row?;
                if let Some(ids) = &contact_ids {
                    let mut has_sources = false;
                    let mut allowed: Vec<String> = Vec::new();
                    for source_row in source_stmt
                        .query_map(params![&ws, &doc.source_path], |r| {
                            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                        })?
                    {
                        let (content, audience) = source_row?;
                        has_sources = true;
                        if audience_permits(&audience, ids, false) {
                            allowed.push(content);
                        }
                    }
                    if has_sources {
                        if allowed.is_empty() {
                            continue;
                        }
                        doc.content = allowed.join("\n\n");
                    }
                }
                let title_lower = doc.title.to_lowercase();
                let content_lower = doc.content.to_lowercase();
                let mut score = 0.0;
                let mut matched_terms = 0usize;
                for term in &terms {
                    let needle = term.text.to_lowercase();
                    let in_title = title_lower.contains(&needle);
                    let in_content = content_lower.contains(&needle);
                    if in_title || in_content {
                        matched_terms += 1;
                        score += term.weight * if in_title { 3.0 } else { 1.0 };
                    }
                }
                if matched_terms == 0 {
                    continue;
                }
                score += match doc.category.as_str() {
                    "redline" => 0.6,
                    "rule" => 0.4,
                    "fact" => 0.3,
                    _ => 0.0,
                };
                scored.push((score, doc));
            }
            scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
            Ok(scored.into_iter().take(limit).map(|(_, doc)| doc).collect())
        })
        .await
}

/// 检索脱敏历史沟通案例（人工确认样本优先）
pub async fn search_dialogue_cases(
    store: &Arc<Store>,
    workspace_id: &str,
    query_text: &str,
    limit: usize,
) -> Result<Vec<DialogueCaseItem>> {
    search_dialogue_cases_scoped(store, workspace_id, query_text, limit, None).await
}

/// 面向模型的授权案例检索：只返回未携带授权限制或当前联系人被授权的案例。
pub async fn search_dialogue_cases_for_contact(
    store: &Arc<Store>,
    workspace_id: &str,
    platform: &str,
    account_id: &str,
    recipient: &str,
    state_dir: Option<&Path>,
    query_text: &str,
    limit: usize,
) -> Result<Vec<DialogueCaseItem>> {
    let identifiers =
        resolve_contact_identifiers(store, platform, account_id, recipient, state_dir).await;
    if identifiers.is_empty() {
        return Ok(Vec::new());
    }
    search_dialogue_cases_scoped(store, workspace_id, query_text, limit, Some(&identifiers)).await
}

async fn search_dialogue_cases_scoped(
    store: &Arc<Store>,
    workspace_id: &str,
    query_text: &str,
    limit: usize,
    contact_ids: Option<&[String]>,
) -> Result<Vec<DialogueCaseItem>> {
    let ws = workspace_id.to_string();
    let terms = extract_search_terms(query_text);
    let fts_q = build_fts_query(query_text);
    let limit = limit.clamp(1, 10);
    let fetch_limit = (limit * 4) as i64;
    let contact_ids = contact_ids.map(|ids| ids.to_vec());

    store
        .run(move |conn| {
            let mut items: Vec<DialogueCaseItem> = Vec::new();
            let allowed = |audience: &str| -> bool {
                match &contact_ids {
                    Some(ids) => audience_permits(audience, ids, true),
                    None => true,
                }
            };
            if !fts_q.is_empty() {
                let mut stmt = conn.prepare(
                    "SELECT c.case_id, c.scene_tag, c.customer_text, c.agent_reply, c.outcome, c.tone, c.verified_by_human, c.audience
                     FROM dialogue_cases_fts f
                     JOIN dialogue_cases c ON c.case_id = f.case_id
                     WHERE c.workspace_id = ?1 AND c.published = 1 AND dialogue_cases_fts MATCH ?2
                     ORDER BY c.verified_by_human DESC, bm25(dialogue_cases_fts)
                     LIMIT ?3",
                )?;
                for row in stmt.query_map(params![&ws, fts_q, fetch_limit], |r| {
                    Ok((
                        DialogueCaseItem {
                            case_id: r.get(0)?,
                            scene_tag: r.get(1)?,
                            customer_text: r.get(2)?,
                            agent_reply: r.get(3)?,
                            outcome: r.get(4)?,
                            tone: r.get(5)?,
                            verified_by_human: r.get::<_, i64>(6)? != 0,
                        },
                        r.get::<_, String>(7)?,
                    ))
                })? {
                    let (item, audience) = row?;
                    if allowed(&audience) {
                        items.push(item);
                        if items.len() >= limit {
                            break;
                        }
                    }
                }
            }
            if items.is_empty() && !terms.is_empty() {
                let mut stmt = conn.prepare(
                    "SELECT case_id, scene_tag, customer_text, agent_reply, outcome, tone, verified_by_human, audience
                     FROM dialogue_cases
                     WHERE workspace_id = ?1 AND published = 1
                     ORDER BY verified_by_human DESC, created_at DESC
                     LIMIT 400",
                )?;
                for row in stmt.query_map(params![&ws], |r| {
                    Ok((
                        DialogueCaseItem {
                            case_id: r.get(0)?,
                            scene_tag: r.get(1)?,
                            customer_text: r.get(2)?,
                            agent_reply: r.get(3)?,
                            outcome: r.get(4)?,
                            tone: r.get(5)?,
                            verified_by_human: r.get::<_, i64>(6)? != 0,
                        },
                        r.get::<_, String>(7)?,
                    ))
                })? {
                    let (item, audience) = row?;
                    if !allowed(&audience) {
                        continue;
                    }
                    let scene_lower = item.scene_tag.to_lowercase();
                    let customer_lower = item.customer_text.to_lowercase();
                    let reply_lower = item.agent_reply.to_lowercase();
                    if terms.iter().any(|t| {
                        let needle = t.to_lowercase();
                        scene_lower.contains(&needle)
                            || customer_lower.contains(&needle)
                            || reply_lower.contains(&needle)
                    }) {
                        items.push(item);
                        if items.len() >= limit {
                            break;
                        }
                    }
                }
            }
            Ok(items)
        })
        .await
}

/// 写入并记录销售人员采纳或微调后的真实回复（在线反馈闭环）
pub async fn record_human_feedback_case(
    store: &Arc<Store>,
    workspace_id: &str,
    scene_tag: &str,
    customer_text: &str,
    final_reply: &str,
    tone: &str,
) -> Result<String> {
    record_feedback_case(
        store,
        workspace_id,
        scene_tag,
        customer_text,
        final_reply,
        tone,
        None,
        true,
        "human_accepted",
    )
    .await
}

/// 仅填充到输入框不等于人工确认发送：记录为待确认草稿，并限定到当前联系人范围。
pub async fn record_pending_fill_case(
    store: &Arc<Store>,
    workspace_id: &str,
    scene_tag: &str,
    customer_text: &str,
    draft: &str,
    recipient: &str,
) -> Result<String> {
    let audience = if recipient.trim().is_empty() {
        None
    } else {
        Some(serde_json::to_string(&FileGrant {
            private: false,
            contacts: vec![recipient.trim().to_string()],
        })?)
    };
    record_feedback_case(
        store,
        workspace_id,
        scene_tag,
        customer_text,
        draft,
        "已填入待确认",
        audience.as_deref(),
        false,
        "filled_pending_confirmation",
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn record_feedback_case(
    store: &Arc<Store>,
    workspace_id: &str,
    scene_tag: &str,
    customer_text: &str,
    final_reply: &str,
    tone: &str,
    audience: Option<&str>,
    verified_by_human: bool,
    outcome: &str,
) -> Result<String> {
    let ws = workspace_id.to_string();
    let scene_tag = scene_tag.to_string();
    let customer_text = sanitize_pii(customer_text);
    let final_reply = sanitize_pii(final_reply);
    let tone = tone.to_string();
    let outcome = outcome.to_string();
    let audience = audience.unwrap_or_default().to_string();
    let content_hash = sha256_str(&format!("{customer_text}->{final_reply}"));
    let case_id = new_id();
    let source_path = format!("feedback://{case_id}");
    let cid = case_id.clone();

    store
        .run(move |conn| {
            let tx = conn.transaction()?;
            tx.execute(
                "INSERT INTO dialogue_cases(case_id, workspace_id, source_path, content_hash, scene_tag, customer_text, agent_reply, outcome, tone, verified_by_human, created_at, source_root, audience, published)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, '', ?12, ?13)",
                params![
                    cid,
                    ws,
                    source_path,
                    content_hash,
                    scene_tag,
                    customer_text,
                    final_reply,
                    outcome,
                    tone,
                    if verified_by_human { 1 } else { 0 },
                    now(),
                    audience,
                    if verified_by_human { 1 } else { 0 }
                ],
            )?;
            // 只有真实确认/发布的案例才进入全文索引；待确认草稿不进入检索缓存。
            if verified_by_human {
                tx.execute(
                    "INSERT INTO dialogue_cases_fts(case_id, scene_tag, customer_text, agent_reply) VALUES(?1, ?2, ?3, ?4)",
                    params![cid, scene_tag, customer_text, final_reply],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
        .await?;
    Ok(case_id)
}

pub async fn upsert_style_profile(store: &Arc<Store>, profile: &StyleProfile) -> Result<()> {
    let profile = profile.clone();
    let term_json = serde_json::to_string(&profile.terminology)?;
    store
        .run(move |conn| {
            conn.execute(
                "INSERT INTO style_profiles(profile_id, workspace_id, industry, style_guide, terminology_json, updated_at)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(workspace_id) DO UPDATE SET
                   industry=excluded.industry,
                   style_guide=excluded.style_guide,
                   terminology_json=excluded.terminology_json,
                   updated_at=excluded.updated_at",
                params![
                    new_id(),
                    profile.workspace_id,
                    profile.industry,
                    profile.style_guide,
                    term_json,
                    now()
                ],
            )?;
            Ok(())
        })
        .await
}

pub async fn get_style_profile(
    store: &Arc<Store>,
    workspace_id: &str,
) -> Result<Option<StyleProfile>> {
    let ws = workspace_id.to_string();
    store
        .run(move |conn| {
            conn.query_row(
                "SELECT workspace_id, industry, style_guide, terminology_json FROM style_profiles WHERE workspace_id=?1",
                params![ws],
                |r| {
                    let terms_str: String = r.get(3)?;
                    let terminology = serde_json::from_str(&terms_str).unwrap_or_default();
                    Ok(StyleProfile {
                        workspace_id: r.get(0)?,
                        industry: r.get(1)?,
                        style_guide: r.get(2)?,
                        terminology,
                    })
                },
            )
            .optional()
            .map_err(Into::into)
        })
        .await
}

pub async fn upsert_customer_memory(
    store: &Arc<Store>,
    platform: &str,
    account_id: &str,
    customer_key: &str,
    fact_type: &str,
    content: &str,
) -> Result<String> {
    let memory_id = new_id();
    let mid = memory_id.clone();
    let platform = platform.to_string();
    let account_id = account_id.to_string();
    let customer_key = customer_key.to_string();
    let fact_type = fact_type.to_string();
    let content = sanitize_pii(content);
    store
        .run(move |conn| {
            conn.execute(
                "INSERT INTO customer_memories(memory_id, platform, account_id, customer_key, fact_type, content, source_ref, updated_at)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, '', ?7)",
                params![mid, platform, account_id, customer_key, fact_type, content, now()],
            )?;
            Ok(())
        })
        .await?;
    Ok(memory_id)
}

pub async fn list_customer_memories(
    store: &Arc<Store>,
    platform: &str,
    account_id: &str,
    customer_key: &str,
) -> Result<Vec<Value>> {
    let platform = platform.to_string();
    let account_id = account_id.to_string();
    let customer_key = customer_key.to_string();
    store
        .run(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT memory_id, fact_type, content, updated_at
                 FROM customer_memories
                 WHERE platform=?1 AND account_id=?2 AND customer_key=?3
                 ORDER BY updated_at DESC LIMIT 20",
            )?;
            let mut out = Vec::new();
            for row in stmt.query_map(params![platform, account_id, customer_key], |r| {
                Ok(json!({
                    "memory_id": r.get::<_, String>(0)?,
                    "fact_type": r.get::<_, String>(1)?,
                    "content": r.get::<_, String>(2)?,
                    "updated_at": r.get::<_, i64>(3)?,
                }))
            })? {
                out.push(row?);
            }
            Ok(out)
        })
        .await
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DailyTokenUsage {
    pub usage_date: String,
    pub workspace_id: String,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub total_tokens: i64,
    pub daily_limit: i64,
}

/// 累加指定日期的 Token 消耗
pub async fn record_token_usage(
    store: &Arc<Store>,
    workspace_id: &str,
    usage_date: &str,
    input_tokens: i64,
    output_tokens: i64,
) -> Result<DailyTokenUsage> {
    let ws = workspace_id.to_string();
    let date = usage_date.to_string();
    let delta_in = input_tokens.max(0);
    let delta_out = output_tokens.max(0);
    let delta_total = delta_in + delta_out;

    store
        .run(move |conn| {
            conn.execute(
                "INSERT INTO token_usage_daily(usage_date, workspace_id, input_tokens, output_tokens, total_tokens, daily_limit, updated_at)
                 VALUES(?1, ?2, ?3, ?4, ?5, 20000000, ?6)
                 ON CONFLICT(usage_date, workspace_id) DO UPDATE SET
                   input_tokens = input_tokens + excluded.input_tokens,
                   output_tokens = output_tokens + excluded.output_tokens,
                   total_tokens = total_tokens + excluded.total_tokens,
                   updated_at = excluded.updated_at",
                params![date, ws, delta_in, delta_out, delta_total, now()],
            )?;
            let row = conn.query_row(
                "SELECT usage_date, workspace_id, input_tokens, output_tokens, total_tokens, daily_limit
                 FROM token_usage_daily WHERE usage_date=?1 AND workspace_id=?2",
                params![date, ws],
                |r| {
                    Ok(DailyTokenUsage {
                        usage_date: r.get(0)?,
                        workspace_id: r.get(1)?,
                        input_tokens: r.get(2)?,
                        output_tokens: r.get(3)?,
                        total_tokens: r.get(4)?,
                        daily_limit: r.get(5)?,
                    })
                },
            )?;
            Ok(row)
        })
        .await
}

/// 查询指定日期的 Token 消耗
pub async fn get_daily_token_usage(
    store: &Arc<Store>,
    workspace_id: &str,
    usage_date: &str,
) -> Result<DailyTokenUsage> {
    let ws = workspace_id.to_string();
    let date = usage_date.to_string();
    store
        .run(move |conn| {
            let existing = conn
                .query_row(
                    "SELECT usage_date, workspace_id, input_tokens, output_tokens, total_tokens, daily_limit
                     FROM token_usage_daily WHERE usage_date=?1 AND workspace_id=?2",
                    params![date, ws],
                    |r| {
                        Ok(DailyTokenUsage {
                            usage_date: r.get(0)?,
                            workspace_id: r.get(1)?,
                            input_tokens: r.get(2)?,
                            output_tokens: r.get(3)?,
                            total_tokens: r.get(4)?,
                            daily_limit: r.get(5)?,
                        })
                    },
                )
                .optional()?;
            Ok(existing.unwrap_or(DailyTokenUsage {
                usage_date: date,
                workspace_id: ws,
                input_tokens: 0,
                output_tokens: 0,
                total_tokens: 0,
                daily_limit: 20_000_000,
            }))
        })
        .await
}
