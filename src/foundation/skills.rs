//! 标准化技能加载器：解析与按需读取遵循 SKILL.md 规范的技能包，
//! 供外部宿主分发及内部底座上下文按需注入复用。

use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

/// 技能清单元数据
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillManifest {
    pub name: String,
    pub description: String,
    pub root_dir: PathBuf,
    pub entry_file: PathBuf,
    pub references: Vec<String>,
}

/// 技能加载器
#[derive(Debug, Clone)]
pub struct SkillLoader {
    roots: Vec<PathBuf>,
}

impl SkillLoader {
    pub fn new(roots: Vec<PathBuf>) -> Self {
        Self { roots }
    }

    /// 扫描已配置根目录下的所有合法技能包（含 SKILL.md）
    pub fn discover(&self) -> Result<Vec<SkillManifest>> {
        let mut manifests = Vec::new();
        for root in &self.roots {
            if !root.is_dir() {
                continue;
            }
            for entry in fs::read_dir(root)
                .with_context(|| format!("读取技能根目录失败: {}", root.display()))?
            {
                let entry = entry?;
                let path = entry.path();
                if !path.is_dir() {
                    continue;
                }
                let skill_file = path.join("SKILL.md");
                if !skill_file.is_file() {
                    continue;
                }
                let manifest = parse_skill_manifest(&path, &skill_file)?;
                manifests.push(manifest);
            }
        }
        manifests.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(manifests)
    }

    /// 按需读取技能入口或指定参考文档正文（限制在技能目录内，防路径穿越）
    pub fn load_content(
        &self,
        manifest: &SkillManifest,
        relative_ref: Option<&str>,
    ) -> Result<String> {
        let target = match relative_ref {
            None => manifest.entry_file.clone(),
            Some(rel) => {
                let candidate = manifest.root_dir.join(rel);
                let canonical_root = fs::canonicalize(&manifest.root_dir)?;
                let canonical_target = fs::canonicalize(&candidate)
                    .with_context(|| format!("技能参考文件不存在: {}", candidate.display()))?;
                if !canonical_target.starts_with(&canonical_root) {
                    bail!("拒绝越权访问技能目录之外的路径: {rel}");
                }
                canonical_target
            }
        };
        fs::read_to_string(&target)
            .with_context(|| format!("读取技能内容失败: {}", target.display()))
    }
}

fn parse_skill_manifest(root_dir: &Path, entry_file: &Path) -> Result<SkillManifest> {
    let raw = fs::read_to_string(entry_file)
        .with_context(|| format!("读取 SKILL.md 失败: {}", entry_file.display()))?;
    let (name, description) = parse_frontmatter(&raw).with_context(|| {
        format!(
            "技能前置元数据缺少 name 或 description: {}",
            entry_file.display()
        )
    })?;

    let mut references = Vec::new();
    let ref_dir = root_dir.join("references");
    if ref_dir.is_dir() {
        for entry in fs::read_dir(&ref_dir)? {
            let entry = entry?;
            let path = entry.path();
            if path.is_file()
                && let Some(file_name) = path.file_name().and_then(|s| s.to_str())
            {
                references.push(format!("references/{file_name}"));
            }
        }
        references.sort();
    }

    Ok(SkillManifest {
        name,
        description,
        root_dir: root_dir.to_path_buf(),
        entry_file: entry_file.to_path_buf(),
        references,
    })
}

fn parse_frontmatter(raw: &str) -> Result<(String, String)> {
    let trimmed = raw.trim_start();
    let Some(rest) = trimmed.strip_prefix("---") else {
        bail!("缺少 YAML 前置分隔符");
    };
    let Some(end_idx) = rest.find("\n---") else {
        bail!("YAML 前置元数据未闭合");
    };
    let header = &rest[..end_idx];
    let mut name: Option<String> = None;
    let mut description: Option<String> = None;
    for line in header.lines() {
        let line = line.trim();
        if let Some(val) = line.strip_prefix("name:") {
            name = Some(val.trim().trim_matches('"').trim_matches('\'').to_string());
        } else if let Some(val) = line.strip_prefix("description:") {
            description = Some(val.trim().trim_matches('"').trim_matches('\'').to_string());
        }
    }
    match (name, description) {
        (Some(n), Some(d)) if !n.is_empty() && !d.is_empty() => Ok((n, d)),
        _ => bail!("name 与 description 均不能为空"),
    }
}
