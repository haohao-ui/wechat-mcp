# Wbot 通用技能规范

Wbot 的技能导入遵循 [Agent Skills](https://agentskills.io/specification) 的 `SKILL.md` 目录结构，并保留 Wbot 的触发词与版本扩展。技能只提供确定性指令，不执行脚本，不扩大工具权限。

## 目录结构

```text
invoice-help/
  SKILL.md
  references/
    invoice-flow.md
    faq.txt
  scripts/      # 可选；导入时忽略，不执行
  assets/       # 可选；导入时忽略
```

- `SKILL.md` 必填，UTF-8 纯文本，包含 frontmatter 与正文。
- `references/` 只接受 `.md`、`.txt` 普通文件，不能是符号链接或路径穿越。
- 目录名必须与 `name` 一致（单文件导入不强制目录名）。
- 当前版本不执行 `scripts/`，也不使用 `assets/`；界面会在导入预览中提示已忽略的数量。

## Frontmatter

支持标准字段：`name`、`description`、可选 `license`、`compatibility`、`metadata`（字符串键值映射）和 `allowed-tools`（仅保存为说明，不授予权限）。

```markdown
---
name: invoice-help
description: 回答发票申请与开票流程问题。
license: MIT
compatibility: Wbot >= 1.0
allowed-tools: web.search
metadata:
  wbot-version: "1.0.0"
  wbot-triggers: "发票,开票,invoice"
  owner: support
---

仅依据 `references/invoice-flow.md` 说明办理流程。
```

- `name`：小写字母、数字、连字符，最长 64 字符，不能以 `-` 开头/结尾，不能有 `--`；不能使用保留的内置名。
- `description`：最长 1024 字符；支持单行、引号和 `|`/`>` 块标量。
- `metadata.wbot-version`：三段式版本号，缺省 `1.0.0`。
- `metadata.wbot-triggers`：逗号分隔触发词（2–48 字符，最多 12 个）；缺省使用 `name`。
- 不使用锚点、别名、自定义标签或多文档 YAML；未知顶层字段会被拒绝。

## 大小与预算

- `SKILL.md` ≤ 32 KiB；正文 ≤ 16 KiB。
- 引用文件最多 8 个，每个 ≤ 16 KiB；正文与引用合计 ≤ 24 KiB。
- 运行时命中技能后，正文与引用文件按路径排序一起注入指令，不截断。

## 兼容与摘要

- 旧版单文件 `SKILL.md` 继续可导入；只含旧版 `wbot-version`/`wbot-triggers` 等字段的技能沿用原 digest，不使已发布角色 pin 失效。
- 使用 `license`、`compatibility`、`allowed-tools`、额外 `metadata` 或 `references` 的技能使用摘要版本 2，覆盖全部正文、引用与元数据。
- 同一名称与版本的重复导入会被拒绝；修改引用内容会产生新摘要。

## 导入与错误码

在「智能体 → 技能」中选择 `SKILL.md` 或技能目录。确认框显示名称/版本/描述/触发词、引用数量，以及被忽略的 scripts/assets。

- `skill_format`：名称、版本、描述、触发词或正文不合法。
- `skill_frontmatter_invalid`：YAML 子集/字段不正确。
- `skill_reference_invalid`：引用路径、类型或单个大小不合法。
- `skill_limit_exceeded`：正文与引用总预算超限。
- `skill_conflict`：同名同版本已存在。

## 示例

[invoice-help](../examples/agent-skills/invoice-help/SKILL.md) 展示了正文与 `references/` 的用法。
