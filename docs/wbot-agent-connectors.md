# Wbot 连接器规范（只读网关与远程 MCP）

> 说明：默认技能目录已改为 5 项无需配置的内置基础技能（见 [内置基础技能](wbot-agent-builtin-skills.md)）；连接器页面不再把能力限定于订单/物流行业，底层 `orders.read` / `shipments.read` 运行时兼容保持不变。连接器管理、MCP 工具审核与旧版本兼容仍保留。

本版把连接器从单个只读网关升级为**账户级多实例目录**，同时保留原有单商户只读网关契约，并新增标准 **MCP 2025-11-25 Streamable HTTP** 客户端。目标：添加流程、凭证隔离、工具审核、只读测试和断开清理都有明确规范，可供桌面端、控制面和后续运行时复用。

## 1. 连接器类型

| 类型 | kind | 地址要求 | 认证 | 用途 |
|---|---|---|---|---|
| 内置只读网关 | `readonly_gateway` | 仅 HTTPS 源站（无路径/查询/片段/用户信息），或 `http://127.0.0.1:端口` 隔离测试 | 非回环用 Bearer；回环不发送令牌 | 通用只读服务适配器（可用能力由网关或服务端适配器定义），契约见 [只读网关文档](wbot-agent-readonly.md) |
| 远程 MCP | `mcp` | 固定 HTTPS URL（可含路径，如 `/mcp`），或 `http://127.0.0.1:端口/...` 隔离测试 | 首版静态 Bearer Token；回环不发送令牌 | 按 MCP 标准协商版本、发现工具、审核后做只读测试 |

每个连接实例字段（账户目录 `brain-profiles/agents/<account-sha256>/catalog.json` 的 `connections[]`，最多 8 个）：

```json
{
  "id": "UUID",
  "kind": "readonly_gateway | mcp",
  "name": "展示名（1–64 字符，不可含控制字符）",
  "endpoint": "创建时规范化并固定，不可修改",
  "merchant": "仅网关；1–64 位 ASCII 字母/数字/下划线/连字符",
  "auth": "none | bearer",
  "keychain_service": "Wbot.ReadOnly | Wbot.MCP",
  "status": "unverified | connected | failed | needs_authorization",
  "status_message": "错误码",
  "last_checked_at": 0,
  "protocol_version": null,
  "server_name": null,
  "tools": []
}
```

- 旧目录只有单个 `connection` 字段（`{id,endpoint,merchant}`）时，加载会自动迁移为 `connections[0]`（网关类型，回环无认证/HTTPS 为 Bearer）。响应中保留 `catalog.connection` 兼容别名，取第一个实例（无实例时为 `null`）。
- 地址与商户标识在创建后**不可修改**；只允许改名或撤销后重建。改名的 `update` 若带 `endpoint`/`merchant`，归一化后必须与当前值一致，否则返回 `immutable_endpoint`。
- 技能发布时通过 `selection.connection` 固定连接实例 ID；`orders.read` / `shipments.read` 只接受 `readonly_gateway` 实例，切换微信账号不会沿用旧绑定。

## 2. 凭证与 Keychain

- 网关令牌：钥匙串服务 `Wbot.ReadOnly`，账户填连接实例 `id`。
- MCP 令牌：钥匙串服务 `Wbot.MCP`，账户填连接实例 `id`。
- 桌面端通过 Security.framework 写入/删除；后端只读（`/usr/bin/security find-generic-password`），断开时尽力删除两个服务下的同名账户。
- 令牌不出现在控制请求、日志、错误文案或命令行参数中；控制面只存引用。`set-credential-status` 用于让桌面端同步「凭证是否已配置」：`configured=false` 置 `needs_authorization`，`configured=true` 把 `needs_authorization` 恢复为 `unverified`。
- 远程 MCP 认证首版仅静态 Bearer；OAuth 2.1 授权码/PKCE 与动态客户端注册暂不实现，401/403 进入 `needs_authorization`，由用户更新令牌后重新测试（`probe`）。

## 3. 远程 MCP 协议实现（2025-11-25 Streamable HTTP）

客户端（`src/core/agent/mcp.rs`）对每个连接器和每次只读测试建立独立会话：

1. `POST endpoint`，`Content-Type: application/json`，`Accept: application/json, text/event-stream`，JSON-RPC 2.0 `initialize`：
   `protocolVersion: 2025-11-25`、`capabilities: {}`、`clientInfo: {name:"Wbot",version}`。
2. 服务端返回 `result.protocolVersion` 必须是 `2025-11-25` 或 `2025-06-18`，且 `capabilities` 为对象；否则 `protocol_unsupported` / `response_invalid`。记录 `serverInfo.name`。
3. 后续请求携带 `MCP-Protocol-Version: <协商版本>`，以及服务端在初始化响应头下发的 `Mcp-Session-Id`。通知 `notifications/initialized` 无 `id`，接受 `202`。
4. `tools/list` 支持 `nextCursor` 分页（最多 10 页、100 个工具、防重复游标/重名）；工具名限 128 字符 `[A-Za-z0-9_.-]`，标题 ≤256，描述 ≤1024，`inputSchema` 必须是 `type=object` 的 JSON Schema 且序列化 ≤4 KiB。
5. 响应支持 `application/json` 与 `text/event-stream`：SSE 增量解析，收到匹配 `id` 的 JSON-RPC 事件即返回（不等待服务端关闭长连接）。
6. 安全边界：禁止重定向（`Policy::none()`）、不走系统代理；单请求 5 秒、整次探测/调用 12 秒（早于桌面端 15 秒控制超时，确保失败状态先落盘）；响应体上限 256 KiB；非 2xx 除 401/403 外映射 `connection_denied`；JSON-RPC `-32601` 映射 `protocol_unsupported`，其他服务端错误只映射 `mcp_error`（不回显敏感内容）。
7. 工具元数据（名称、标题、描述、`inputSchema`、`readOnlyHint`、`destructiveHint`）计算规范化摘要作为审核快照。**只有 `readOnlyHint=true` 且非 `destructiveHint` 的工具可被审核**；服务端声明只是提示，实际调用仍受 Wbot 白名单与审核约束。

## 4. 工具审核与只读测试

- 每次 `probe` 重新拉取工具目录并与既有审核合并：摘要不变保留 `approved`；摘要变化或新工具变为 `pending`（变化时 reason 提示重新审核）；不可只读/破坏性工具为 `unavailable`；服务端删除的工具从目录移除。
- `mcp-approve` 的 `approve` 数组为**完整批准集合**（`[{name,digest}]`）；省略的已批准工具降级为 `pending`，空数组等于全部撤销。摘要过期返回 `stale_tool`，不可只读工具返回 `tool_not_readonly`。
- `mcp-call` 只能调用 `connected` 实例上 `approved` 且只读的工具；参数必须是 JSON 对象且序列化 ≤8 KiB；结果只提取 `content[]` 中的 `type=text` 文本（≤16 KiB），`isError` 以 `is_error` 透传。
- 首版 MCP 工具**不进入**自动回复/销售助手运行时，只用于目录审核与只读测试；现有只读网关的 `orders.read` / `shipments.read` 运行时保持不变。

## 5. 状态与错误码

| 状态 | 含义 |
|---|---|
| `unverified` | 已创建/已配置凭证，尚未探测 |
| `connected` | 最近一次探测成功（工具目录已更新） |
| `needs_authorization` | 缺少凭证或服务端 401/403 |
| `failed` | 其他探测失败，`status_message` 为错误码 |

错误码：`invalid_kind`、`invalid_name`、`invalid_endpoint`、`invalid_merchant`、`limit_reached`、`not_found`、`connection_required`、`credential_required`、`authorization_required`、`connection_denied`、`connection_failed`、`connection_timeout`、`protocol_unsupported`、`response_invalid`、`mcp_error`、`tool_not_approved`、`tool_not_readonly`、`tool_input_invalid`、`stale_tool`、`immutable_endpoint`、`revision_conflict`。

`probe` 失败会先持久化 `failed`/`needs_authorization`、`status_message` 和 `last_checked_at`（generation+1）再返回错误，桌面端应刷新目录后再展示错误。

## 6. 控制面操作（`brain-agent`）

| op | 是否写目录 | 说明 |
|---|---|---|
| `list` | 否 | 返回 `{account_id,catalog,selection}`；可带 `role` 计算选择 |
| `validate` | 否 | 校验 `kind/name/endpoint/merchant`，返回 `{valid,normalized,errors:[{field,code}]}` |
| `connect` | 是 | 需 `generation`；网关需 `endpoint+merchant`，MCP 需 `name+endpoint` |
| `update` | 是 | 需 `generation` 与 `id`；仅改名 |
| `disconnect` | 是 | 需 `generation`；`id` 在多实例时必须显式 |
| `probe` | 是 | 需 `generation`；失败落盘状态后返回错误 |
| `mcp-approve` | 是 | 需 `generation`、`id`、`approve` 完整集合 |
| `mcp-call` | 否 | `id`、`tool`、`arguments`；返回 `{ok,text,is_error}` |
| `set-credential-status` | 是 | 需 `generation`、`id`、`configured` |
| `import` / `toggle` / `preview` | 同既有 | 技能管理保持不变 |

所有写操作进行乐观并发校验：`generation` 不匹配返回 `revision_conflict`。多实例时省略 `id` 的 `probe`/`disconnect` 返回 `invalid_arguments`，只有单实例可省略。

## 7. 测试

`cargo test --locked --lib core::agent::tests` 覆盖：回环 mock MCP 服务的分页、SSE 长连接、请求头/会话/协议版本协商、工具审核与变更重审、只读测试、401/403、重定向拒绝、超时、响应上限、重名/非法工具、旧目录迁移、多实例固定路由与原地更新限制、连接数上限。
