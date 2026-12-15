# 更新日志

本项目所有值得注意的变更都会记录在此文件中。格式遵循 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/)，版本号遵循[语义化版本](https://semver.org/lang/zh-CN/)。

> **待发布说明**：当前 `Cargo.toml` 中的 workspace 版本仍为 `0.1.0`，尚未正式发版。下方 `[Unreleased]` 记录 PR #2（CSV 契约层修复，已合并）与备份恢复增量（PR #3）的改动，合并后拟作为 `0.1.1` 发布。

## [Unreleased]

### 破坏性变更：CSV 导出格式

CSV **导出**格式已按上游 HomeBox 代码口径（`io_row.go` / `io_sheet.go`）调整，原有导出文件再次导入仍然兼容，但新导出的列名与旧版不同：

- **类型提示列命名空间变更**：字段类型提示列由 `HB.field.<名称>#type` 改为 `HB.type.<名称>`（取值仍为 `text` / `number` / `boolean` / `time`）。
  - 原因：上游以 `HasPrefix(h, "HB.field")`（无点号）判定自定义字段，旧格式会把 `<名称>#type` 当成真实自定义字段名写进上游，造成字段污染；对于名为 `X#type` 的字段还会产生重复表头并丢失字段值。新前缀不以 `HB.field` 开头，彻底避开该判定。
- **日期列名改为上游 canonical 名称**：购买日期 `HB.purchase_time` → `HB.purchase_date`，售出日期 `HB.sold_time` → `HB.sold_date`。
- **导出新增两列**：`HB.archived`（归档状态，`true` / `false`）与 `HB.parent_import_ref`（物品→物品父级关系，取父物品的 `HB.import_ref`，缺失时回落其 id）。

### 兼容性：旧 CSV 仍可导入

- 旧格式列名 `HB.field.<名>#type`、`HB.purchase_time`、`HB.sold_time`、`HB.label`、`HB.labels` **仍可正常导入**，只是新导出器不再产生这些列名（只读兼容）。
- `HB.type.<名>` 与旧 `HB.field.<名>#type` 的消歧规则：优先读取 `HB.type.<名>`；旧 `#type` 列仅在**其值恰为合法类型关键字**（`text` / `number` / `boolean` / `time`）**且同名值列 `HB.field.<名>` 出现在表头**时才当作类型提示，否则按上游语义当作名为 `<名>#type` 的普通自定义字段值列。
  - 已知边界：若旧文件同时包含 `HB.field.X` 与 `HB.field.X#type`，且后者值恰为类型关键字但本意是字段 `X#type` 的值，会被判为类型提示。新导出已改用 `HB.type.` 命名空间，仅混合旧文件可能出现。
- 标签分隔符按列名区分：`HB.tags` / `HB.labels` 按分号 `;` 分隔（上游代码口径），历史列 `HB.label` 按逗号 `,` 分隔。
- `HB.url` 属于上游导航元数据，明确识别并忽略，**不产生未知列告警**。

### 新增

- 未知列告警：未识别的列不再静默丢弃，统一输出 `已忽略未知列: HB.xxx` 警告；`HB.url` 与历史别名不误报。
- 缺列与空列区分：`HB.location` / `HB.tags` / `HB.field.*` / `HB.archived` **列缺失时保留数据库中的原值**，**列存在但为空时才清空或整体替换**，避免 upsert 静默抹掉已有数据。
- 解析失败告警：数量、价格、日期、资产 ID 等非空值解析失败时输出 `第 N 行 HB.xxx 无法解析: <值>` 警告，不再静默变成 0 / NULL。
- `HB.parent_import_ref` 支持两阶段回填：全表 upsert 完成后按 `import_ref` 解析并挂接 parent_id，带自引用与成环校验；未命中只记录警告。
- `HB.archived` 导入导出保真：区分「缺列 / 显式 false / 显式 true」三态，归档物品不再被重新导入「复活」。
- `PATCH /entities/{id}` 的 `tagIds` 采用三层语义：缺字段 = 不触碰，`null` = 清空标签，`[]` = 清空标签，带值 = 设置标签（与 `parentId` / `locationId` 一致）。

### 新增：完整备份与恢复（tar.gz）

设置页（仅 owner 可见）提供「导出完整备份」与「从备份恢复」。导出用 SQLite online backup 取得 WAL 一致快照，连同 `uploads/` 与 `manifest.json` 打成单个 `.tar.gz`（自写 USTAR header + gzip，不引入 `zip` / `hex` crate）。

- 三个端点：`GET /api/v1/backup/export`、`POST /api/v1/backup/import/preview`、`POST /api/v1/backup/import`，均要求 owner；恢复需 `confirm=RESTORE` 且目标为**空账本**。
- 归档含全部 14 张业务表、`uploads/` 全部附件字节与逐文件 SHA-256 清单；**不含** JWT 签名密钥 `data/.jwt_secret`。恢复后 `token_version + 1` 使旧令牌立即失效，必须用原账号密码重新登录。
- 恢复不 rename DB 文件（r2d2 连接池持有旧 inode），而是 `ATTACH` 快照库后在 `BEGIN IMMEDIATE` 单事务内逐表覆盖 14 张表；uploads 用 `rename` 换入，失败从 hold 回滚，任一步失败不留半恢复状态。
- `BackupGate`（`RwLock`）在导出/导入期间短暂阻塞写请求与备份预览，冲突返回 409 `BACKUP_CONFLICT`。
- 预览展示格式/来源版本/统计摘要并复算 SHA-256；`schemaUserVersion` 过新时返回 200 + `compatible=false` + warnings（前端禁用确认），恢复仍硬拒 422 `BACKUP_SCHEMA_TOO_NEW`；`formatVersion` 过新一律 422 `BACKUP_FORMAT_TOO_NEW`。
- 新增 `HOMEITEM_MAX_BACKUP_MB`（默认 200）与 13 个 `BACKUP_*` 错误码；解包有 tar 路径白名单、重复条目拒绝、解压预算 2× 与 10000 条目上限。

### 修复

- **数据库迁移 004（`004_import_ref_backfill`）**：一次性回填存量空锚点 `UPDATE entities SET import_ref = id WHERE import_ref = ''`，并创建索引 `idx_entities_import_ref(group_id, import_ref)` 消除 O(N×M) 全表扫描。
- 移除 `find_by_import_ref` 的 `id = ?2` 兜底匹配，恢复纯 `import_ref` 匹配，修复按主键兜底导致的静默覆盖风险；回填后「导出 → 导入不翻倍」仍然成立。
- `duplicate` 复制物品时补写 `import_ref = new_id`，避免复制品再次导入时误命中源行；附件复制改用 `safe_join`，单条路径非法只跳过并告警，不影响整个复制事务。
- 公式转义与还原对齐上游 `TrimLeft("'")` 语义（先去除前导单引号再判断触发符 `=+-@\t\r`）。
- 删除死代码 `set_import_ref`（全仓库无调用点）。
- 修复 Salvo 1.2 默认 `secure_max_size`（64 KiB）导致备份、附件与 CSV 的 multipart 请求被拒：三处改用 `form_data_max_size`（配置上限 + 1 MiB 开销），体积超限统一 413 `BACKUP_TOO_LARGE` / `PAYLOAD_TOO_LARGE`，使 `HOMEITEM_MAX_BACKUP_MB` 与 `HOMEITEM_MAX_UPLOAD_MB` 在 HTTP 层真正生效。
- 备份预览纳入 `BackupGate`，导出/导入写锁期间返回 409 `BACKUP_CONFLICT`；畸形包（缺 `db/homeitem.db`）由 500 改为 422 `BACKUP_BAD_MANIFEST`；4xx 拒绝改记 WARN，避免 5xx 日志噪声。

### 升级注意

- **迁移 004 不可逆**：`UPDATE entities SET import_ref = id WHERE import_ref = ''` 会把存量空锚点永久写为 id，程序未提供回滚路径。**升级前请务必备份数据库**，建议先在测试库上验证升级与一轮导出/导入往返，确认无误后再对生产库执行。
- 升级后新导出的 CSV 使用 `HB.type.` 与 canonical 日期列名；若下游系统依赖旧列名，请同步调整其解析逻辑，或继续使用旧 CSV 作为只读输入。
- **CSV** 导入导出仍不包含附件，附件需在导入后单独上传（完整备份 tar.gz 已包含附件）。
- 已知限制：备份导出目前整包读入内存后一次性返回（`ResBody::Once`），接近 `HOMEITEM_MAX_BACKUP_MB` 上限时内存/磁盘开销约 2×；流式响应属 PRD P1-2，列为后续优化，本期未实现。

## [0.1.0]

- 初始版本：物品/位置管理、标签与自定义字段、附件、提醒与统计、多租户与账号体系、CSV/TSV 导入导出等基础能力。
