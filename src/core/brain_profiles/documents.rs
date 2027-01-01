//! Canonical seven-document Markdown layout for an agent revision.
//!
//! The legacy `tone`, `goals` and `business_rules` fields are projected into
//! `SOUL.md`, `IDENTITY.md` and `AGENTS.md` respectively. Stored historical
//! revisions stay immutable; new revisions store only the packed documents.

use super::schema::{Error, Result, chars, require};

pub const FILES: [&str; 7] = [
    "IDENTITY.md",
    "SOUL.md",
    "MEMORY.md",
    "AGENTS.md",
    "HEARTBEAT.md",
    "TOOLS.md",
    "USER.md",
];

const DEFAULTS: [&str; 7] = [
    include_str!("../../../native/bootstrap/AgentDefaults/IDENTITY.md"),
    include_str!("../../../native/bootstrap/AgentDefaults/SOUL.md"),
    include_str!("../../../native/bootstrap/AgentDefaults/MEMORY.md"),
    include_str!("../../../native/bootstrap/AgentDefaults/AGENTS.md"),
    include_str!("../../../native/bootstrap/AgentDefaults/HEARTBEAT.md"),
    include_str!("../../../native/bootstrap/AgentDefaults/TOOLS.md"),
    include_str!("../../../native/bootstrap/AgentDefaults/USER.md"),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentDocuments {
    files: [String; 7],
}

impl Default for AgentDocuments {
    fn default() -> Self {
        Self::defaults()
    }
}

impl AgentDocuments {
    pub fn defaults() -> Self {
        Self {
            files: std::array::from_fn(|i| DEFAULTS[i].trim_end_matches('\n').to_string()),
        }
    }

    /// Parse a packed seven-document persona. Non-packed legacy text becomes the
    /// identity section while the remaining sections keep their defaults.
    pub fn from_persona(persona: &str) -> Self {
        let mut docs = Self::defaults();
        if let Some((rule, rest)) = persona.split_once('\n') {
            if rule.len() >= 3
                && rule.bytes().all(|b| b == b'-')
                && let Some(parsed) = Self::parse_sections(rule, rest)
            {
                return parsed;
            }
        }
        docs.files[0] = persona.to_string();
        docs
    }

    fn parse_sections(rule: &str, rest: &str) -> Option<Self> {
        let separator = format!("\n\n{rule}\n");
        let sections: Vec<&str> = rest.split(&separator).collect();
        if sections.len() != FILES.len() {
            return None;
        }
        let mut files: [String; 7] = std::array::from_fn(|_| String::new());
        for (index, (file, section)) in FILES.iter().zip(sections).enumerate() {
            let header = format!("# {file}\n\n");
            let body = section.strip_prefix(&header)?;
            files[index] = body.to_string();
        }
        Some(Self { files })
    }

    /// Fold legacy fields into the canonical documents. Idempotent.
    pub fn migrating(
        persona: &str,
        tone: &str,
        goals: &[String],
        business_rules: &[String],
    ) -> Self {
        let mut docs = Self::from_persona(persona);
        let tone = tone.trim();
        if !tone.is_empty() {
            docs.files[idx("SOUL.md")] =
                append_to_section(&docs.files[idx("SOUL.md")], "## 语气与表达", tone);
        }
        for goal in goals {
            let goal = goal.trim();
            if !goal.is_empty() {
                let line = format!("- {goal}");
                docs.files[idx("IDENTITY.md")] =
                    append_to_section(&docs.files[idx("IDENTITY.md")], "## 职责与目标", &line);
            }
        }
        for rule in business_rules {
            let rule = rule.trim();
            if !rule.is_empty() {
                let line = format!("- {rule}");
                docs.files[idx("AGENTS.md")] =
                    append_to_section(&docs.files[idx("AGENTS.md")], "## 回复规则", &line);
            }
        }
        docs
    }

    pub fn set(&mut self, file: &str, value: impl Into<String>) -> Result<()> {
        let index = FILES
            .iter()
            .position(|name| *name == file)
            .ok_or(Error("invalid_arguments"))?;
        self.files[index] = value.into();
        Ok(())
    }

    pub fn get(&self, file: &str) -> Option<&str> {
        FILES
            .iter()
            .position(|name| *name == file)
            .map(|index| self.files[index].as_str())
    }

    pub fn persona(&self) -> String {
        // A longer Markdown rule avoids collisions with separators inside pasted text.
        let mut rule = "---".to_string();
        let lines: std::collections::HashSet<&str> =
            self.files.iter().flat_map(|body| body.lines()).collect();
        while lines.contains(rule.as_str()) {
            rule.push('-');
        }
        FILES
            .iter()
            .enumerate()
            .map(|(index, name)| format!("{rule}\n# {name}\n\n{}", self.files[index]))
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    /// The same Unicode scalar count used by `RoleRevision::validate`.
    pub fn persona_chars(&self) -> usize {
        self.persona().chars().count()
    }

    pub fn ensure_within_limit(&self) -> Result<()> {
        require(chars(&self.persona(), 8000), "storage_capacity_exceeded")
    }
}

fn idx(name: &str) -> usize {
    FILES.iter().position(|f| *f == name).expect("known file")
}

fn append_to_section(body: &str, heading: &str, line: &str) -> String {
    if line.is_empty() || body.contains(line) {
        return body.to_string();
    }
    if let Some(pos) = body.find(heading) {
        let after = pos + heading.len();
        let rest = &body[after..];
        let insert_at = rest.find("\n## ").map(|i| after + i).unwrap_or(body.len());
        let before = body[..insert_at].trim_end_matches('\n');
        let tail = &body[insert_at..];
        let mut out = String::with_capacity(body.len() + line.len() + 2);
        out.push_str(before);
        out.push('\n');
        out.push_str(line);
        if !tail.is_empty() {
            out.push('\n');
            out.push_str(tail);
        }
        return out;
    }
    let trimmed = body.trim_end_matches('\n');
    let mut out = String::with_capacity(body.len() + line.len() + heading.len() + 8);
    if !trimmed.is_empty() {
        out.push_str(trimmed);
        out.push_str("\n\n");
    }
    out.push_str(heading);
    out.push('\n');
    out.push_str(line);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_parse_roundtrip_and_collision_rule() {
        let mut docs = AgentDocuments::defaults();
        docs.set("SOUL.md", "第一行\n---\n第三行").unwrap();
        let packed = docs.persona();
        assert!(packed.starts_with("----\n# IDENTITY.md\n\n"));
        assert_eq!(AgentDocuments::from_persona(&packed), docs);
        assert_eq!(
            AgentDocuments::from_persona("仅旧版指令").get("IDENTITY.md"),
            Some("仅旧版指令")
        );
    }

    #[test]
    fn legacy_fields_merge_idempotently_into_canonical_sections() {
        let legacy = "旧版身份";
        let docs = AgentDocuments::migrating(
            legacy,
            "亲切简短",
            &["回答咨询".to_string(), "".to_string()],
            &["赔偿金额转人工".to_string()],
        );
        let identity = docs.get("IDENTITY.md").unwrap();
        assert!(identity.starts_with("旧版身份"));
        assert!(identity.contains("## 职责与目标"));
        assert!(identity.contains("- 回答咨询"));
        assert!(docs.get("SOUL.md").unwrap().contains("## 语气与表达"));
        assert!(docs.get("SOUL.md").unwrap().contains("亲切简短"));
        let agents = docs.get("AGENTS.md").unwrap();
        assert!(agents.contains("## 回复规则"));
        assert!(agents.contains("- 赔偿金额转人工"));

        let again = AgentDocuments::migrating(
            &docs.persona(),
            "亲切简短",
            &["回答咨询".to_string()],
            &["赔偿金额转人工".to_string()],
        );
        assert_eq!(again, docs);
    }
}
