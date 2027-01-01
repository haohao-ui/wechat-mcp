//! Account-local skills. The existing activation root remains the only publish point.
//! A content-addressed companion is written BEFORE a role revision can reference it.
mod basic;
mod connector;
mod mcp;
mod runtime;
mod web;
pub(crate) mod workspace;
use super::brain_profiles::*;
pub(crate) use runtime::{execute, still_allowed};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::path::PathBuf;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct SkillReference {
    path: String,
    body: String,
}

fn default_digest_version() -> u32 {
    1
}

fn is_legacy_digest_version(version: &u32) -> bool {
    *version == 1
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Skill {
    name: String,
    version: String,
    description: String,
    triggers: Vec<String>,
    body: String,
    operation: String,
    digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    license: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    compatibility: Option<String>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    metadata: std::collections::BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    allowed_tools: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    references: Vec<SkillReference>,
    #[serde(
        default = "default_digest_version",
        skip_serializing_if = "is_legacy_digest_version"
    )]
    digest_version: u32,
}
impl Skill {
    fn seal(mut self) -> Result<Self> {
        self.digest.clear();
        self.digest = sha256(&canonical(&self)?);
        Ok(self)
    }
    fn builtin(name: &str, operation: &str, words: &[&str]) -> Self {
        Self {
            name: name.into(),
            version: "1.0.0".into(),
            description: String::new(),
            triggers: words.iter().map(|s| s.to_string()).collect(),
            body: String::new(),
            operation: operation.into(),
            digest: String::new(),
            license: None,
            compatibility: None,
            metadata: std::collections::BTreeMap::new(),
            allowed_tools: None,
            references: Vec::new(),
            digest_version: 1,
        }
        .seal()
        .expect("static skill")
    }

    fn instructions(&self) -> String {
        let mut out = self.body.clone();
        let mut refs = self.references.iter().collect::<Vec<_>>();
        refs.sort_by(|a, b| a.path.cmp(&b.path));
        for reference in refs {
            out.push_str("\n\n## ");
            out.push_str(&reference.path);
            out.push_str("\n\n");
            out.push_str(&reference.body);
        }
        out
    }

    #[cfg(test)]
    fn import(source: &str) -> Result<Self> {
        Self::import_package(source, &[])
    }

    fn import_package(source: &str, references: &[(String, String)]) -> Result<Self> {
        require(
            source.len() <= 32 * 1024 && !source.contains('\0'),
            "skill_format",
        )?;
        let source = source.trim_start_matches('\u{feff}').replace("\r\n", "\n");
        let (meta, body) = source
            .strip_prefix("---\n")
            .and_then(|s| s.split_once("\n---\n"))
            .ok_or(Error("skill_format"))?;
        let mut top: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
        let mut metadata: std::collections::BTreeMap<String, String> =
            std::collections::BTreeMap::new();
        let lines: Vec<&str> = meta.lines().collect();
        let mut i = 0usize;
        let mut in_metadata = false;
        while i < lines.len() {
            let line = lines[i];
            if line.trim().is_empty() || line.trim_start().starts_with('#') {
                i += 1;
                continue;
            }
            let indent = line.chars().take_while(|c| *c == ' ' || *c == '\t').count();
            if indent > 0 {
                require(in_metadata, "skill_frontmatter_invalid")?;
                let (key, raw) = line
                    .trim()
                    .split_once(':')
                    .ok_or(Error("skill_frontmatter_invalid"))?;
                let key = key.trim();
                require(
                    !key.is_empty() && key.len() <= 64 && !key.chars().any(char::is_control),
                    "skill_frontmatter_invalid",
                )?;
                require(!metadata.contains_key(key), "skill_frontmatter_invalid")?;
                let value = parse_scalar(raw, &lines, &mut i)?;
                require(
                    !value.is_empty() && value.len() <= 512,
                    "skill_frontmatter_invalid",
                )?;
                metadata.insert(key.to_string(), value);
                continue;
            }
            in_metadata = false;
            let (key, raw) = line
                .trim()
                .split_once(':')
                .ok_or(Error("skill_frontmatter_invalid"))?;
            let key = key.trim();
            let raw = raw.trim();
            require(
                matches!(
                    key,
                    "name"
                        | "description"
                        | "license"
                        | "compatibility"
                        | "metadata"
                        | "allowed-tools"
                ) && !top.contains_key(key),
                "skill_frontmatter_invalid",
            )?;
            if key == "metadata" {
                require(raw.is_empty(), "skill_frontmatter_invalid")?;
                in_metadata = true;
                i += 1;
                continue;
            }
            let value = parse_scalar(raw, &lines, &mut i)?;
            require(!value.is_empty(), "skill_frontmatter_invalid")?;
            top.insert(key.to_string(), value);
        }
        let name = top.get("name").ok_or(Error("skill_format"))?.as_str();
        let description = top
            .get("description")
            .ok_or(Error("skill_format"))?
            .as_str();
        let version = metadata
            .get("wbot-version")
            .or_else(|| metadata.get("version"))
            .cloned()
            .unwrap_or_else(|| "1.0.0".to_string());
        let triggers: Vec<String> = metadata
            .get("wbot-triggers")
            .map(String::as_str)
            .unwrap_or(name)
            .split([',', '，'])
            .map(|x| x.trim().to_lowercase())
            .collect();
        let body = body.trim().to_string();
        require(
            top.get("license").is_none_or(|v| v.len() <= 128)
                && top.get("compatibility").is_none_or(|v| v.len() <= 512)
                && top.get("allowed-tools").is_none_or(|v| v.len() <= 512)
                && metadata.len() <= 32
                && name.len() <= 64
                && !name.starts_with('-')
                && !name.ends_with('-')
                && !name.contains("--")
                && name
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
                && ![
                    "order-status",
                    "track-shipment",
                    "return-guide",
                    "calculator",
                    "datetime",
                    "human-handoff",
                ]
                .contains(&name)
                && version.len() <= 32
                && version.split('.').count() == 3
                && version.split('.').all(|n| n.parse::<u32>().is_ok())
                && description.len() <= 1024
                && triggers.len() <= 12
                && triggers.iter().all(|s| (2..=48).contains(&s.len()))
                && !body.is_empty()
                && body.len() <= 16 * 1024,
            "skill_format",
        )?;

        let mut refs = Vec::new();
        let mut total = body.len();
        require(references.len() <= 8, "skill_reference_invalid")?;
        for (path, text) in references {
            validate_reference_path(path)?;
            require(
                !text.contains('\0') && !text.trim().is_empty() && text.len() <= 16 * 1024,
                "skill_reference_invalid",
            )?;
            total = total.saturating_add(text.len());
            require(total <= 24 * 1024, "skill_limit_exceeded")?;
            refs.push(SkillReference {
                path: path.clone(),
                body: text.trim().to_string(),
            });
        }
        refs.sort_by(|a, b| a.path.cmp(&b.path));
        require(
            refs.windows(2).all(|w| w[0].path != w[1].path),
            "skill_reference_invalid",
        )?;

        let legacy_metadata = metadata.iter().all(|(k, _)| {
            matches!(
                k.as_str(),
                "wbot-version" | "wbot-triggers" | "version" | "author"
            )
        });
        let has_standard_fields = top.contains_key("license")
            || top.contains_key("compatibility")
            || top.contains_key("allowed-tools")
            || !legacy_metadata
            || !refs.is_empty();
        let digest_version = if has_standard_fields { 2 } else { 1 };
        let stored_metadata = if has_standard_fields {
            metadata
        } else {
            std::collections::BTreeMap::new()
        };
        Self {
            name: name.into(),
            description: description.into(),
            version,
            triggers,
            body,
            operation: "instructions".into(),
            digest: String::new(),
            license: top.get("license").cloned(),
            compatibility: top.get("compatibility").cloned(),
            metadata: stored_metadata,
            allowed_tools: top.get("allowed-tools").cloned(),
            references: refs,
            digest_version,
        }
        .seal()
    }
}

fn parse_scalar(raw: &str, lines: &[&str], index: &mut usize) -> Result<String> {
    let raw = raw.trim();
    if matches!(raw, "|" | "|-" | "|+" | ">" | ">-" | ">+") {
        let folded = raw.starts_with('>');
        let mut block = Vec::new();
        let mut j = *index + 1;
        while j < lines.len() {
            let line = lines[j];
            if line.starts_with(' ') || line.starts_with('\t') || line.trim().is_empty() {
                block.push(line.trim_start_matches([' ', '\t']));
                j += 1;
            } else {
                break;
            }
        }
        *index = j;
        let joined = if folded {
            block.join(" ")
        } else {
            block.join("\n")
        };
        let value = joined.trim().to_string();
        require(!value.is_empty(), "skill_frontmatter_invalid")?;
        return Ok(value);
    }
    let value = if let Some(rest) = raw.strip_prefix('"') {
        let rest = rest
            .strip_suffix('"')
            .ok_or(Error("skill_frontmatter_invalid"))?;
        rest.replace("\\\"", "\"")
            .replace("\\\\", "\\")
            .replace("\\n", "\n")
            .replace("\\t", "\t")
    } else if let Some(rest) = raw.strip_prefix('\'') {
        let rest = rest
            .strip_suffix('\'')
            .ok_or(Error("skill_frontmatter_invalid"))?;
        rest.replace("''", "'")
    } else {
        require(
            !raw.starts_with(['&', '*', '!', '{', '[', '|', '>', '\'']),
            "skill_frontmatter_invalid",
        )?;
        raw.to_string()
    };
    *index += 1;
    Ok(value)
}

fn validate_reference_path(path: &str) -> Result<()> {
    require(
        !path.is_empty()
            && path.len() <= 160
            && !path.starts_with('/')
            && !path.contains('\\')
            && !path.contains('\0')
            && !path.chars().any(char::is_control),
        "skill_reference_invalid",
    )?;
    let parts: Vec<&str> = path.split('/').collect();
    require(
        parts.len() >= 2
            && parts[0] == "references"
            && parts.iter().all(|part| {
                !part.is_empty() && *part != "." && *part != ".." && !part.starts_with('.')
            })
            && (path.ends_with(".md") || path.ends_with(".txt")),
        "skill_reference_invalid",
    )?;
    Ok(())
}

#[derive(Serialize, Deserialize, Default)]
struct Catalog {
    #[serde(default)]
    generation: u64,
    #[serde(default)]
    skills: Vec<Skill>,
    #[serde(default)]
    disabled: HashSet<String>,
    /// Multiple connector/account instances. Legacy catalogs use the single
    /// connection field below and are migrated on load.
    #[serde(default)]
    connections: Vec<connector::Connection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    connection: Option<connector::Connection>,
}
impl Catalog {
    fn path(account: &str) -> PathBuf {
        PathBuf::from(format!(
            "brain-profiles/agents/{}/catalog.json",
            sha256(account.as_bytes())
        ))
    }
    fn load(store: &Store, account: &str) -> Result<Self> {
        let mut cat = Self::stored(store, account)?;
        if cat.connections.is_empty() {
            if let Some(mut legacy) = cat.connection.take() {
                legacy.normalize();
                cat.connections.push(legacy);
            }
        } else {
            cat.connection = None;
            for connection in &mut cat.connections {
                connection.normalize();
            }
        }
        // Retired connector/knowledge defaults are not built-in basics; they are removed
        // from existing catalogs so the catalog only offers skills that work out of the box.
        cat.skills.retain(|s| {
            !matches!(
                s.name.as_str(),
                "order-status" | "track-shipment" | "return-guide"
            )
        });
        for name in ["order-status", "track-shipment", "return-guide"] {
            cat.disabled.remove(name);
        }
        // Built-in basics are seeded on load so old catalogs pick them up without a migration.
        for tool in web::skills().into_iter().chain(basic::skills()) {
            if !cat.skills.iter().any(|s| s.digest == tool.digest) {
                cat.skills.push(tool);
            }
        }
        Ok(cat)
    }
    fn stored(store: &Store, account: &str) -> Result<Self> {
        let path = Self::path(account);
        if store.exists(&path)? {
            let cat: Self = serde_json::from_slice(&store.bytes(&path, 1024 * 1024)?)?;
            for s in &cat.skills {
                require(s.digest == s.clone().seal()?.digest, "integrity_mismatch")?
            }
            require(
                cat.connections.len() <= MAX_CONNECTIONS,
                "storage_capacity_exceeded",
            )?;
            return Ok(cat);
        }
        Ok(Self::default())
    }
    fn skill(&self, digest: &str) -> Result<&Skill> {
        self.skills
            .iter()
            .find(|s| s.digest == digest)
            .ok_or(Error("skill_missing"))
    }
    fn connection(&self, id: Option<&str>) -> Result<&connector::Connection> {
        match id {
            Some(id) => self
                .connections
                .iter()
                .find(|connection| connection.id == id)
                .ok_or(Error("not_found")),
            None => {
                require(self.connections.len() == 1, "invalid_arguments")?;
                Ok(&self.connections[0])
            }
        }
    }
    fn check(&self, p: &Pins, knowledge: bool) -> Result<()> {
        let mut names = HashSet::new();
        for hash in &p.skills {
            let s = self.skill(hash)?;
            require(names.insert(&s.name), "skill_conflict")?;
            require(!self.disabled.contains(&s.name), "skill_disabled")?;
            match s.operation.as_str() {
                "knowledge.read" => require(knowledge, "knowledge_required")?,
                "instructions" => {}
                "web.search" | "browser.read" => require(web::builtin(s), "invalid_operation")?,
                "calc" | "datetime" | "handoff" => require(basic::builtin(s), "invalid_operation")?,
                "orders.read" | "shipments.read" => require(
                    self.connections.iter().any(|connection| {
                        Some(&connection.id) == p.connection.as_ref()
                            && connection.kind == connector::Kind::ReadonlyGateway
                    }),
                    "connection_required",
                )?,
                _ => return Err(Error("invalid_operation")),
            }
        }
        Ok(())
    }
}
const MAX_CONNECTIONS: usize = 8;

fn validate_fields(req: &Value) -> Result<Value> {
    let kind_raw = req
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or("readonly_gateway");
    let mut errors: Vec<Value> = Vec::new();
    let kind = match kind_raw {
        "readonly_gateway" => Some(connector::Kind::ReadonlyGateway),
        "mcp" => Some(connector::Kind::Mcp),
        _ => {
            errors.push(json!({"field":"kind","code":"invalid_kind"}));
            None
        }
    };
    let name_raw = req.get("name").and_then(Value::as_str).unwrap_or("");
    let endpoint_raw = req.get("endpoint").and_then(Value::as_str).unwrap_or("");
    let merchant_raw = req
        .get("merchant")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let mut name_norm = String::new();
    let mut endpoint_norm = String::new();
    let mut merchant_norm: Option<String> = None;
    if let Some(kind) = kind {
        let name_source = if name_raw.trim().is_empty() && kind == connector::Kind::ReadonlyGateway
        {
            merchant_raw.unwrap_or("")
        } else {
            name_raw
        };
        match connector::connection_name(name_source) {
            Ok(name) => name_norm = name,
            Err(e) => errors.push(json!({"field":"name","code":e.0})),
        }
        let endpoint_result = match kind {
            connector::Kind::ReadonlyGateway => connector::gateway_endpoint(endpoint_raw),
            connector::Kind::Mcp => connector::mcp_endpoint_url(endpoint_raw),
        };
        match endpoint_result {
            Ok(endpoint) => endpoint_norm = endpoint,
            Err(e) => errors.push(json!({"field":"endpoint","code":e.0})),
        }
        if kind == connector::Kind::ReadonlyGateway {
            let merchant_result = match merchant_raw {
                Some(merchant) => connector::gateway_merchant(merchant),
                None => Err(Error("invalid_merchant")),
            };
            match merchant_result {
                Ok(merchant) => merchant_norm = Some(merchant),
                Err(e) => errors.push(json!({"field":"merchant","code":e.0})),
            }
        }
    }
    let valid = errors.is_empty();
    let normalized = if valid {
        json!({
            "kind": kind_raw,
            "name": name_norm,
            "endpoint": endpoint_norm,
            "merchant": merchant_norm,
        })
    } else {
        Value::Null
    };
    Ok(json!({"valid":valid,"normalized":normalized,"errors":errors}))
}

fn import_references(req: &Value) -> Result<Vec<(String, String)>> {
    let Some(value) = req.get("references") else {
        return Ok(Vec::new());
    };
    let array = value.as_array().ok_or(Error("skill_reference_invalid"))?;
    let mut out = Vec::with_capacity(array.len());
    for item in array {
        let path = item
            .get("path")
            .and_then(Value::as_str)
            .ok_or(Error("skill_reference_invalid"))?;
        let text = item
            .get("text")
            .and_then(Value::as_str)
            .ok_or(Error("skill_reference_invalid"))?;
        out.push((path.to_string(), text.to_string()));
    }
    Ok(out)
}

fn agent_response(
    store: &Store,
    ctx: &AccountContext,
    account: &str,
    cat: &Catalog,
    req: &Value,
) -> Result<Value> {
    let selected = if let Some(r) = req.get("role") {
        pins(
            store,
            &store.role(ctx, &serde_json::from_value(r.clone())?)?,
        )?
    } else {
        Pins::default()
    };
    let mut catalog = serde_json::to_value(cat)?;
    catalog["connection"] = match cat.connections.first() {
        Some(first) => json!({
            "id": first.id,
            "merchant": first.merchant.clone().unwrap_or_default(),
            "endpoint": first.endpoint,
        }),
        None => Value::Null,
    };
    Ok(json!({"account_id":account,"catalog":catalog,"selection":selected}))
}

fn persist_catalog(store: &Store, account: &str, cat: &mut Catalog) -> Result<()> {
    cat.generation += 1;
    let bytes = serde_json::to_vec(cat)?;
    require(bytes.len() <= 1024 * 1024, "storage_capacity_exceeded")?;
    store.persist(&Catalog::path(account), &bytes, true)
}

pub(crate) fn control(store: &Store, ctx: &AccountContext, req: &Value) -> Result<Value> {
    let account = ctx.account_id();
    let op = req["op"].as_str().unwrap_or("list");
    let write = !matches!(op, "list" | "preview" | "validate" | "mcp-call");
    let _lock = if write { Some(store.lock()?) } else { None };
    let mut cat = Catalog::load(store, account)?;
    let field = |key: &str| req[key].as_str().ok_or(Error("invalid_arguments"));
    if let Some(requested) = req.get("account_id").and_then(Value::as_str) {
        require(requested == account, "not_found")?;
    }
    if write
        && matches!(
            op,
            "connect"
                | "update"
                | "disconnect"
                | "probe"
                | "mcp-approve"
                | "set-credential-status"
                | "import"
                | "toggle"
        )
    {
        require(
            req["generation"].as_u64() == Some(cat.generation),
            "revision_conflict",
        )?;
    }
    match op {
        "list" => {}
        "validate" => return validate_fields(req),
        "import" => {
            let references = import_references(req)?;
            let skill = Skill::import_package(field("source")?, &references)?;
            require(cat.skills.len() < 69, "storage_capacity_exceeded")?;
            require(
                !cat.skills
                    .iter()
                    .any(|s| s.name == skill.name && s.version == skill.version),
                "skill_conflict",
            )?;
            cat.skills.push(skill);
        }
        "toggle" => {
            let name = cat.skill(field("digest")?)?.name.clone();
            if req["enabled"].as_bool().ok_or(Error("invalid_arguments"))? {
                cat.disabled.remove(&name);
            } else {
                cat.disabled.insert(name);
            }
        }
        "connect" => {
            require(cat.connections.len() < MAX_CONNECTIONS, "limit_reached")?;
            let kind = req["kind"].as_str().unwrap_or("readonly_gateway");
            let connection = match kind {
                "readonly_gateway" => connector::Connection::gateway(
                    field("endpoint")?,
                    field("merchant")?,
                    req.get("name").and_then(Value::as_str),
                )?,
                "mcp" => connector::Connection::mcp(
                    field("endpoint")?,
                    req.get("name")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                        .ok_or(Error("invalid_name"))?,
                )?,
                _ => return Err(Error("invalid_kind")),
            };
            cat.connections.push(connection);
        }
        "update" => {
            let id = field("id")?;
            let current = cat.connection(Some(id))?.clone();
            if let Some(endpoint) = req.get("endpoint").and_then(Value::as_str) {
                let normalized = match current.kind {
                    connector::Kind::ReadonlyGateway => connector::gateway_endpoint(endpoint)?,
                    connector::Kind::Mcp => connector::mcp_endpoint_url(endpoint)?,
                };
                require(normalized == current.endpoint, "immutable_endpoint")?;
            }
            if let Some(merchant) = req.get("merchant").and_then(Value::as_str) {
                require(
                    current.merchant.as_deref() == Some(merchant),
                    "immutable_endpoint",
                )?;
            }
            let name = connector::connection_name(field("name")?)?;
            let target = cat
                .connections
                .iter_mut()
                .find(|c| c.id == id)
                .ok_or(Error("not_found"))?;
            target.name = name;
        }
        "disconnect" => {
            let id = req.get("id").and_then(Value::as_str);
            let target = cat.connection(id)?.clone();
            cat.connections.retain(|c| c.id != target.id);
            connector::delete_keychain("Wbot.ReadOnly", &target.id);
            connector::delete_keychain("Wbot.MCP", &target.id);
        }
        "set-credential-status" => {
            let id = field("id")?;
            let configured = req["configured"]
                .as_bool()
                .ok_or(Error("invalid_arguments"))?;
            let target = cat
                .connections
                .iter_mut()
                .find(|c| c.id == id)
                .ok_or(Error("not_found"))?;
            if configured {
                if target.status == "needs_authorization" {
                    target.status = "unverified".into();
                    target.status_message.clear();
                }
            } else {
                target.status = "needs_authorization".into();
                target.status_message = "尚未配置访问令牌".into();
            }
        }
        "probe" => {
            let id = req.get("id").and_then(Value::as_str);
            let target = cat.connection(id)?.clone();
            let result: Result<Option<mcp::Discovery>> = match target.kind {
                connector::Kind::ReadonlyGateway => connector::probe(&target).map(|_| None),
                connector::Kind::Mcp => mcp::probe(&target).map(Some),
            };
            let entry = cat
                .connections
                .iter_mut()
                .find(|c| c.id == target.id)
                .ok_or(Error("not_found"))?;
            entry.last_checked_at = Some(connector::now());
            match result {
                Ok(discovery) => {
                    entry.status = "connected".into();
                    entry.status_message.clear();
                    match discovery {
                        Some(discovery) => {
                            entry.protocol_version = Some(discovery.protocol_version);
                            entry.server_name = (!discovery.server_name.is_empty())
                                .then_some(discovery.server_name);
                            entry.tools = mcp::merge_tools(&entry.tools, discovery.tools);
                        }
                        None => {
                            entry.protocol_version = None;
                            entry.server_name = None;
                            entry.tools.clear();
                        }
                    }
                }
                Err(error) => {
                    entry.status =
                        if matches!(error.0, "authorization_required" | "credential_required") {
                            "needs_authorization".into()
                        } else {
                            "failed".into()
                        };
                    entry.status_message = error.0.to_string();
                    persist_catalog(store, account, &mut cat)?;
                    return Err(error);
                }
            }
            persist_catalog(store, account, &mut cat)?;
            return agent_response(store, ctx, account, &cat, req);
        }
        "mcp-approve" => {
            let id = field("id")?;
            let approve = req["approve"]
                .as_array()
                .ok_or(Error("invalid_arguments"))?;
            let target = cat
                .connections
                .iter()
                .find(|c| c.id == id)
                .ok_or(Error("not_found"))?
                .clone();
            require(target.kind == connector::Kind::Mcp, "invalid_kind")?;
            let mut wanted: Vec<(String, String)> = Vec::new();
            for item in approve {
                let name = item["name"]
                    .as_str()
                    .ok_or(Error("invalid_arguments"))?
                    .to_string();
                let digest = item["digest"]
                    .as_str()
                    .ok_or(Error("invalid_arguments"))?
                    .to_string();
                wanted.push((name, digest));
            }
            for (name, digest) in &wanted {
                let tool = target
                    .tools
                    .iter()
                    .find(|t| &t.name == name)
                    .ok_or(Error("stale_tool"))?;
                require(&tool.digest == digest, "stale_tool")?;
                require(tool.eligible(), "tool_not_readonly")?;
            }
            let entry = cat
                .connections
                .iter_mut()
                .find(|c| c.id == id)
                .ok_or(Error("not_found"))?;
            for tool in &mut entry.tools {
                if !tool.eligible() {
                    tool.status = "unavailable".into();
                    continue;
                }
                if wanted
                    .iter()
                    .any(|(name, digest)| name == &tool.name && digest == &tool.digest)
                {
                    tool.status = "approved".into();
                    tool.reason.clear();
                } else if tool.status == "approved" {
                    tool.status = "pending".into();
                }
            }
        }
        "mcp-call" => {
            let id = field("id")?;
            let name = field("tool")?;
            let target = cat.connection(Some(id))?.clone();
            require(target.kind == connector::Kind::Mcp, "invalid_kind")?;
            match target.status.as_str() {
                "connected" => {}
                "needs_authorization" => return Err(Error("authorization_required")),
                _ => return Err(Error("connection_required")),
            }
            let tool = target
                .tools
                .iter()
                .find(|t| t.name == name)
                .ok_or(Error("tool_not_approved"))?;
            require(tool.approved(), "tool_not_approved")?;
            let arguments = req.get("arguments").cloned().unwrap_or_else(|| json!({}));
            let result = mcp::call_tool(&target, tool, &arguments)?;
            return Ok(json!({
                "ok": true,
                "text": result.text,
                "is_error": result.is_error,
            }));
        }
        "preview" => {
            let p: Pins = serde_json::from_value(req["selection"].clone())?;
            let role = if let Some(r) = req.get("role") {
                Some(store.role(ctx, &serde_json::from_value(r.clone())?)?)
            } else {
                None
            };
            return runtime::preview(
                &cat,
                &p,
                role.as_ref(),
                field("text")?,
                req["group"] == true,
            );
        }
        _ => return Err(Error("invalid_arguments")),
    }
    if write {
        persist_catalog(store, account, &mut cat)?;
    }
    agent_response(store, ctx, account, &cat, req)
}

#[derive(Default, Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pins {
    skills: Vec<String>,
    connection: Option<String>,
}
#[derive(Serialize, Deserialize)]
struct Release {
    owner_account_id: String,
    role_id: String,
    seed: String,
    pins: Pins,
}
fn path(role: &RoleRevision) -> Result<PathBuf> {
    Store::object_path("agent-releases", &role.role_id, &role.revision_id)
}
fn pins(store: &Store, r: &RoleRevision) -> Result<Pins> {
    if !r.revision_id.starts_with("ag2_") {
        return Ok(Pins::default());
    }
    let x: Release = serde_json::from_slice(&store.bytes(&path(r)?, 32768)?)?;
    require(
        x.owner_account_id == r.owner_account_id
            && x.role_id == r.role_id
            && r.revision_id == format!("ag2_{}", sha256(&canonical(&x)?)),
        "integrity_mismatch",
    )?;
    Ok(x.pins)
}
pub(crate) fn prepare(
    store: &Store,
    ctx: &AccountContext,
    role: &mut RoleRevision,
    selection: Option<&Value>,
) -> Result<()> {
    if selection.is_none()
        && role
            .parent_revision_id
            .as_deref()
            .is_some_and(|s| s.starts_with("ag2_"))
    {
        return Err(Error("agent_selection_required"));
    }
    require(!role.revision_id.starts_with("ag2_"), "invalid_arguments")?;
    let Some(selection) = selection else {
        return Ok(());
    };
    let p: Pins = serde_json::from_value(selection.clone())?;
    if p.skills.is_empty() {
        return Ok(());
    }
    require(
        p.skills.len() <= 32
            && role.revision_id.len() <= 80
            && p.connection.as_ref().is_none_or(|id| id.len() <= 64),
        "invalid_arguments",
    )?;
    let _lock = store.lock()?;
    let cat = Catalog::load(store, ctx.account_id())?;
    for d in &p.skills {
        cat.skill(d)?;
    }
    let x = Release {
        owner_account_id: ctx.account_id().into(),
        role_id: role.role_id.clone(),
        seed: role.revision_id.clone(),
        pins: p,
    };
    role.revision_id = format!("ag2_{}", sha256(&canonical(&x)?));
    store.object(ctx, &path(role)?, &x)
}
pub(crate) fn check_publish(store: &Store, role: &RoleRevision) -> Result<()> {
    if role.revision_id.starts_with("ag2_") {
        Catalog::load(store, &role.owner_account_id)?
            .check(&pins(store, role)?, !role.knowledge_refs.is_empty())?;
    }
    Ok(())
}

#[cfg(test)]
pub(crate) fn install_test_skill(
    store: &Store,
    account: &str,
    name: &str,
    operation: &str,
    triggers: &[&str],
) -> Result<String> {
    let mut cat = Catalog::load(store, account)?;
    let skill = Skill::builtin(name, operation, triggers);
    let digest = skill.digest.clone();
    cat.skills.retain(|s| s.name != name);
    cat.skills.push(skill);
    store.persist(&Catalog::path(account), &serde_json::to_vec(&cat)?, true)?;
    Ok(digest)
}

#[cfg(test)]
pub(crate) mod tests;
