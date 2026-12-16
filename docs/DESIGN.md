# homeitem 已实现架构说明

> 本文档描述**当前代码已实现**的架构与契约，以 `crates/backend/src/router.rs`、`crates/backend/src/db/migrations.rs` 与实际源码为准。
> 上游来源：[sysadminsmedia/homebox](https://github.com/sysadminsmedia/homebox)，协议 **AGPL-3.0**（见根目录 `LICENSE`）。

---

## 1. 项目定位与范围

homeitem 用纯 Rust 重构 HomeBox 的核心使用路径：家庭物品、位置、标签、附件、购买/保修/保养记录、到期提醒、搜索筛选、统计与多租户账号体系。后端 Salvo + SQLite，前端 Leptos CSR(WASM) 由 Trunk 构建并嵌入后端单二进制。

已实现：物品/位置 CRUD 与树、标签树、自定义字段（含 `time`）、附件、保养记录、多关键词搜索与筛选、CSV/TSV 导入导出、四类提醒与 SMTP 推送、统计、group 多租户与邀请注册、tar.gz 全量备份与空库恢复。

明确未实现：API Key、物品/标签模板、标签打印、二维码/AR、密码重置、ZIP 格式备份（tar.gz 已覆盖同等需求，不引入 `zip` crate）、外部 URL 附件、搜索 Facet、Webhook 通知器、字段值精确过滤（`fields` 参数为契约预留）。

### 1.1 技术栈

| 层 | 选型（与 Cargo.toml 一致） |
|---|---|
| 前端 | Leptos 0.8（CSR, `wasm32-unknown-unknown`）+ leptos_router + gloo-net，Trunk 0.22 构建 |
| 后端 | Salvo 1.2（`serve-static`, `cors`），tokio 1（`full`） |
| 数据库 | **rusqlite 0.42**（`bundled` + `backup`）+ r2d2 0.8 + r2d2_sqlite 0.37；阻塞调用统一经 `tokio::spawn_blocking` |
| 备份归档 | flate2 1.1（gzip）+ sha2 0.10（SHA-256）；USTAR header 自写，不引入 `zip`/`hex` crate |
| 序列化 | serde / serde_json（camelCase 线协议） |
| 密码 | argon2 0.6（Argon2id） |
| 令牌 | jsonwebtoken 12（HS256；`user` / `attachments` 两种 scope） |
| 邮件 | lettre 0.11（tokio1 + smtp-transport + native-tls） |
| 静态资源 | rust-embed 8 内嵌 `crates/frontend/dist`，`HOMEITEM_STATIC_DIR` 可覆盖 |

---

## 2. 仓库结构（Cargo workspace）

```
homeitem/
├─ Cargo.toml                 # members = ["crates/common", "crates/backend", "crates/frontend"]
├─ Cargo.lock  LICENSE         # AGPL-3.0
├─ README.md  Dockerfile  docker-compose.yml
├─ docs/DESIGN.md
└─ crates/
   ├─ common/src/{lib,dto,query,error}.rs     # 共享 DTO、查询参数、错误码、常量
   ├─ backend/
   │  ├─ build.rs                         # 保证 dist 目录存在（rust-embed 编译期要求）
   │  └─ src/
   │     ├─ main.rs  config.rs  error.rs  mail.rs  reminders.rs
   │     ├─ db/{mod,migrations}.rs        # 连接池/helper + 追加式迁移
   │     ├─ db/repo/{users,groups,entities,taxonomy,attachments,maintenance,notifiers,csvio}.rs
   │     ├─ auth/{password,jwt,guard,middleware}.rs
   │     ├─ api/{users,groups,entities,taxonomy,attachments,maintenance,notifiers,csvio,system}.rs
   │     └─ assets.rs  router.rs
   └─ frontend/
      ├─ Cargo.toml  Trunk.toml  index.html  dist/
      └─ src/{lib,app,api}.rs
         └─ src/pages/{login,setup,dashboard,items,locations,taxonomy,reminders,maintenance,csvio,settings}.rs
```

分层原则：`common` 只依赖 serde/chrono/uuid，不依赖 backend/frontend；两端互不依赖，仅共享 `common`。

---

## 3. 数据模型要点

完整 DDL 见 `crates/backend/src/db/migrations.rs`（`001_init`、`002_auth_hardening`、`003_entity_field_time`）。

- **物品与位置同表**：`entities` 通过 `entity_type.is_location` 区分；主键 TEXT UUIDv4。
- **租户隔离**：`groups` / `user_groups(user_id, group_id, role)`；业务表普遍带 `group_id`。
- **层级**：`entities.parent_id` 自引用（`ON DELETE CASCADE`）；`location_id` 为位置覆盖（`ON DELETE SET NULL`）。PUT/PATCH 共用环检测，禁止自引用与祖先成环。
- **有效位置（单一权威实现）**：`repo/entities.rs::resolve_effective_locations` —— 自身 `location_id` 优先，否则沿 `parent_id` 上溯，采纳第一个拥有自身 `location_id` 或 `is_location=1` 的祖先（128 跳环保护）。列表、详情、位置树计数、按位置统计、按位置筛选、CSV 导出全部复用该函数。
- **自定义字段**：`entity_fields(id, entity_id, name, type, text_value, number_value, boolean_value, time_value)`；`type ∈ {text, number, boolean, time}`，语义为整组替换。
- **标签**：`tags` 支持 `parent_id` 父子；筛选时以递归 CTE 展开后代后匹配。
- **通知去重**：`notification_log(notifier_id, dedupe_key)` 唯一索引；发送前原子占位（`try_claim_send`），成功保留、失败释放。
- **令牌撤销**：`users.token_version`，鉴权中间件每次请求都会回查成员资格、角色与版本号。
- **时间**：ISO-8601 UTC TEXT；日期字段允许 `YYYY-MM-DD`；金额 `REAL`。

### 3.1 用户与角色

- 组角色仅两档：`User` / `Owner`（`common/src/lib.rs::GroupRole`）。令牌 scope 为 `User` / `Attachments`，与组角色是两个不同维度。
- Owner 可管理组成员、邀请、组设置与通知器；普通成员不可管理通知器（`api/notifiers.rs::require_owner`）。
- 邀请可绑定邮箱：注册邮箱须与邀请邮箱大小写不敏感相等，否则拒绝。
- `/setup` 创建首个 owner 并播种 `Location` / `Item` 默认类型；CSV 导入在类型被删除时会惰性补种。

---

## 4. API 清单

以下清单与 `router.rs:108-203` 完全一致；前缀 `/api/v1`。除标注 public 外均需 `Authorization: Bearer <token>`。
未匹配的 `/api/v1/**` 由独立 catch-all 返回 JSON 404，**不会**被 SPA 兜底成 `index.html`。

统一错误体：`{ "error": "message", "code": "..." }`；分页响应：`{ "items": [...], "page": 1, "pageSize": 25, "total": 123 }`。

### 4.1 系统 / 认证（public）

| 方法 | 路径 | 说明 |
|---|---|---|
| GET | `/health` | 健康检查 |
| GET | `/status` | 版本、needsSetup、registrationEnabled |
| POST | `/setup` | 首次创建管理员（仅 needsSetup 时可用） |
| POST | `/login` | `{username,password,stayLoggedIn}` → 双令牌 |
| POST | `/register` | 邀请令牌或开放注册（校验令牌邮箱绑定） |
| GET | `/entities/{id}/attachments/{aid}` | 媒体下载（public，支持 `?token=` 媒体令牌） |

### 4.2 用户 / 组

| 方法 | 路径 | 说明 |
|---|---|---|
| GET / PUT | `/user` | 当前用户资料 / 改名 |
| PUT | `/user/password` | 修改密码并撤销旧令牌 |
| GET / PUT | `/group` | 组信息（PUT 仅 owner） |
| GET | `/group/members` | 成员列表 |
| DELETE | `/group/members/{id}` | 移除成员（owner） |
| PATCH | `/group/members/{id}/role` | 变更角色（owner） |
| GET / POST | `/group/invitations` | 邀请列表 / 创建（owner） |
| DELETE | `/group/invitations/{id}` | 删除邀请（owner） |

### 4.3 物品 / 位置

| 方法 | 路径 | 说明 |
|---|---|---|
| GET / POST | `/entities` | 分页列表 / 新建 |
| GET / PUT / PATCH / DELETE | `/entities/{id}` | 详情 / 全量更新 / 局部更新 / 删除 |
| POST | `/entities/{id}/duplicate` | 复制（可选字段/保养/附件） |
| GET | `/entities/{id}/path` | 面包屑 |
| GET | `/entities/export` | CSV 导出 |
| POST | `/entities/import` | CSV/TSV 导入（upsert） |
| POST | `/entities/import/preview` | 导入预览 |
| GET | `/locations/tree` | 位置树（含有效位置计数） |
| GET / POST | `/entity-types` | 类型列表 / 新建 |
| PUT / DELETE | `/entity-types/{id}` | 更新 / 删除（被引用时 409） |
| GET / POST | `/tags` | 标签列表 / 新建 |
| GET | `/tags/tree` | 标签树 |
| PUT / DELETE | `/tags/{id}` | 更新 / 删除 |

### 4.4 附件 / 保养

| 方法 | 路径 | 说明 |
|---|---|---|
| GET / POST | `/entities/{id}/attachments` | 列表 / multipart 上传 |
| DELETE | `/entities/{id}/attachments/{aid}` | 删除记录与磁盘文件 |
| GET / POST | `/entities/{id}/maintenance` | 保养记录列表 / 新建 |
| PUT / DELETE | `/entities/{id}/maintenance/{mid}` | 更新 / 删除 |

### 4.5 通知器 / 统计

| 方法 | 路径 | 说明 |
|---|---|---|
| GET / POST | `/notifiers` | 通知器列表 / 新建（仅 owner；拒绝 Webhook） |
| PUT / DELETE | `/notifiers/{id}` | 更新 / 删除（仅 owner） |
| POST | `/notifiers/{id}/test` | 测试发送（仅 Email，仅 owner） |
| GET | `/reminders` | 四类到期聚合 |
| GET | `/statistics` | 总数 / 总值 / 保修 / 归档 / 低库存 |
| GET | `/statistics/by-location` | 按有效位置汇总 |
| GET | `/statistics/by-tag` | 按标签汇总 |
| GET | `/statistics/value-over-time` | 采购时间线 |

### 4.6 静态资源

`/`、`/assets/*` 与非 API 路径由 rust-embed + SPA fallback 托管；`/api/v1/**` 未匹配返回 JSON 404。

---

## 5. 查询参数（GET /entities）

| 参数 | 类型 | 说明 |
|---|---|---|
| `q` | string | 按空白分词，每词跨名称/描述/序列号/型号/厂商/备注/资产编号/标签名/自定义字段值做 OR，词间 AND |
| `page` / `pageSize` | int | 默认 1 / 25，pageSize 上限 100 |
| `orderBy` / `orderDirection` | string | 白名单列；`asc` / `desc` |
| `includeArchived` | bool | 默认 false |
| `parentIds` / `entityTypeIds` / `tags` | string[] | 逗号分隔；`parentIds` 按有效位置匹配，`tags` 展开子标签 |
| `negateTags` / `matchAllTags` | bool | 标签匹配模式 |
| `isLocation` | bool | 接受 `1/true/yes/on` 与 `0/false/no/off` |
| `onlyWithPhoto` / `onlyWithoutPhoto` / `lowStock` | bool | 附加过滤 |
| `fields` | string | 契约预留，当前未实现 |

---

## 6. 关键实现约定

### 6.1 配置与数据库访问

环境变量以 README 为准（`HOMEITEM_DB_PATH`、`HOMEITEM_JWT_SECRET`、`HOMEITEM_SMTP_URL` 等）。所有 SQLite 访问经 `db/mod.rs` 的 `with_read` / `with_write`（`spawn_blocking` + r2d2，写操作在事务内）；连接池 `busy_timeout=5000`、WAL 模式。迁移追加式，通过 `PRAGMA user_version` 递增，禁止重放已完成版本。

### 6.2 安全

- Argon2id 随机盐；JWT HS256，`user` 24h（保持登录 30d）、`attachments` 7d；中间件每请求回查成员/角色/token_version。
- 附件上传按扩展名映射固定 MIME 白名单并拒绝 `html/svg/js` 等主动内容；下载固定安全 MIME、按类型设置 `inline`/`attachment`、`X-Content-Type-Options: nosniff`。
- 全局响应头：CSP（`script-src 'self' 'unsafe-inline' 'wasm-unsafe-eval'` 供 Trunk 内联引导使用）、`nosniff`、`X-Frame-Options: DENY`、`Referrer-Policy`。
- 所有 SQL 参数绑定；动态 IN/ORDER BY 仅由白名单或占位符生成。
- 邀请令牌按邮箱绑定并原子消费；通知去重原子占位。

### 6.3 CSV 兼容

列名以**上游代码**为准（`io_row.go` 的 csv tag + `io_sheet.go` 的 `primaryCSVTag`）；上游官方文档页滞后于代码，仅作为历史文件方言兼容面保留。

- canonical 列：`HB.import_ref`、`HB.name`、`HB.purchase_date` / `HB.sold_date`（旧 `HB.purchase_time` / `HB.sold_time` 仍可导入）、`HB.archived`、`HB.parent_import_ref`、`HB.tags`、`HB.location`、`HB.field.<名称>`；`HB.url` 是上游导航元数据，明确忽略且不告警。
- 类型提示列用 `HB.type.<名称>`（旧 `HB.field.<名称>#type` 仍可读）。上游 `indexHeaders` 以 `HasPrefix(h, "HB.field")`（无点号）判定自定义字段，任何以 `HB.field` 开头的伴随列都会在上游生成垃圾字段，`#type` 命名空间已废弃。
- 标签：上游代码 `parseSeparatedString(s, ";")` 只按分号切，`HB.tags` / `HB.labels` 同口径；历史 `HB.label` 按逗号切。导出分隔符 `; `、位置路径 ` / ` 与上游 `String()` 逐字节一致。
- 日期四种格式（`YYYY-MM-DD` / `MM/DD/YYYY` / `YYYY/MM/DD` / RFC3339）与上游 `types.DateFromString` 等价；导出写 UTF-8 BOM、导入剥 BOM；文本列公式转义与还原对齐上游 `csvNeedsNeutralizing` 的 `TrimLeft("'")`。
- 缺列语义：`ImportRow` 的 `has_location` / `has_tags` / `has_fields` 与 `archived: Option<bool>` 区分「列缺失 = 保留 DB 原值」与「列出现但为空 = 整体替换/清空」。未识别列收集后统一告警，不再静默丢弃。
- `HB.parent_import_ref` 在全表 upsert 后按 ref 两阶段回填 parent_id，带自引用/成环校验。导入导出不含附件。

### 6.4 备份与恢复

三个端点 `GET /api/v1/backup/export`、`POST /api/v1/backup/import/preview`、`POST /api/v1/backup/import` 均要求 owner。归档内路径白名单为 `manifest.json`、`db/homeitem.db`、`attachments/**`，解包前检查压缩大小（`HOMEITEM_MAX_BACKUP_MB`，默认 200MB），解包时限制解压字节 2×、条目数 10000 并逐项 SHA-256 对账。

- **快照一致性**：导出用 `rusqlite::backup::Backup::run_to_completion` 取得 WAL 一致快照，而非复制 DB 文件；快照库与附件复制后再复算 SHA-256，不一致直接导出失败。
- **并发闸门**：`db/backup.rs::BackupGate` 是 `Arc<RwLock<()>>`。导出/导入取写锁，附件上传/下载、普通 HTTP 写方法与备份预览取读锁；冲突返回 409 `BACKUP_CONFLICT`。这短暂阻塞写请求与备份预览（Q4/Q6 已批准），其余读请求不受影响。
- **原子恢复**：不 rename DB 文件（r2d2 池 8 连接持有旧 inode）。`ATTACH` 快照库为 `restore`，`BEGIN IMMEDIATE` 后对 14 张表 `DELETE` + `INSERT..SELECT`，同事务 `UPDATE users SET token_version = token_version + 1`、`PRAGMA main.user_version`，最后 `COMMIT`。uploads 用 `rename`（同盘，3 次 50ms 退避）在事务提交前换入；任一步失败则事务自动回滚并从 hold 目录换回旧 uploads。
- **令牌失效**：JWT secret 是文件、不入包；`token_version + 1` 是第二重保险。恢复成功后前端清 token 并跳 `/login`。
- **目标限制**：仅允许恢复到无用户创建数据的库（保留 setup 播种的 1 owner + 2 默认 entity_type），非空返回 409 `BACKUP_TARGET_NOT_EMPTY`。不支持合并导入、覆盖非空库、后台任务与加密。

### 6.5 前端路由

`/login`、`/setup`、`/`（仪表盘）、`/items`（搜索 + 标签/类型/位置/照片/低库存/排序筛选）、`/items/new`、`/items/:id`、`/items/:id/edit`（含自定义字段编辑器）、`/locations`、`/tags`、`/reminders`、`/maintenance`、`/csv`、`/settings`。

鉴权令牌存于 localStorage；未登录受保护路由重定向 `/login`。

---

## 7. 部署与交付

- `Dockerfile` 三阶段：`rust:1.85-slim` + Trunk 构建前端 → `rust:1.85-slim` 构建后端（三份 workspace 成员清单均需 COPY）→ `debian:bookworm-slim` 非 root 运行，`/data` 卷、`EXPOSE 7745`、`HEALTHCHECK /api/v1/health`。
- 验证命令：`cargo check --offline -p backend --all-targets`、`cargo test --offline -p backend`、`cargo test --offline -p common`、`cargo check --offline -p frontend`。
- 修复过程与逐项结论见 `reviews/fix-summary.md`。
