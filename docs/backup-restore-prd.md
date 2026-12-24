# 最小备份与恢复 —— 增量 PRD

- 产品负责人：许清楚（PM）
- 版本：v1.0（供架构设计使用）
- 基线：`xylon-y/homeitem` master `b07b0976`（PR #2 已合并，CSV 契约已修）
- 增量性质：**只新增能力，不改动现有数据模型与 API 契约**
- 依据：第 3 轮战略评审 A2 / F1（致命差距）、工程评审 §1「备份/升级」、README:46、DESIGN:180

---

## 0. 项目信息

| 项 | 值 |
|---|---|
| Language | 中文（与需求一致） |
| Programming Language | Rust（沿用现有 Salvo + Leptos + rusqlite；不引入前端/后端新语言） |
| Project Name | `homeitem_backup_restore` |
| 原始需求复述 | 为家庭耐用品资产台账补一套**最小可用**的全量备份与恢复：解决 CSV 不含附件、用户数据无法完整取回的风险（F1），做到"一次导出 → 换设备/重装 → 完整恢复"，以最低成本跨过"敢用"门槛。 |
| 本文档不做什么 | 不改源码；不写架构方案细节；不定义竞品/市场分析（简单 PRD）。 |

**定位锚点（架构师已定，不在此重新讨论）**：中国家庭的耐用品资产台账：在哪、值多少、保修到哪天；中文优先、单容器、**可完整备份**。

---

## 1. 产品目标

### 为什么做（痛点）

- 【事实】README:46 与 DESIGN:14 自陈「ZIP 全量备份恢复」未实现；README:68 的 CSV 导出明确**不含附件**。
- 【事实】DESIGN:180 数据库运行于 WAL 模式；工程评审 §1 指出热拷贝 `data/` 的一致性做法未文档化，"无备份 = 单点全损风险"。
- 【判断】对"不可重建的资产记录 + 家庭照片"，这是实质性数据丢失风险，不是功能缺口。战略评审把它列为唯一 F1「致命差距」和最高杠杆行动 A2（2–3 人日）。

### 三个正交目标

1. **G1 完整性**：一次导出覆盖全部用户数据——物品/位置层级、标签及父子、自定义字段（含 time）、附件**字节**、保养记录、通知器配置、用户与组角色、邀请；不靠 CSV 的语义近似，而是原样取回。
2. **G2 可恢复性**：全新实例（或空库）在界面上几步操作即可还原到导出时状态，恢复后可正常登录与访问，附件可下载且字节一致。
3. **G3 可信性**：导出包自带版本与校验信息；导入前可预览摘要、导入时校验完整性、拒绝损坏包与未来版本；危险操作有明确确认，普通成员无法触及。

### 成功标准（可量化）

| 指标 | 目标 |
|---|---|
| 往返一致性 | 导出 → 空库 → 导入后，验收数据集（见 §7）中**全部**记录逐字段一致，附件逐一 SHA-256 相等 |
| 覆盖范围 | 物品、位置层级、标签父子、自定义字段（text/number/boolean/time）、附件文件、保养记录、通知器、用户、组及角色、邀请令牌 —— 11 类数据 100% 覆盖 |
| 安全 | 非 owner 的导出/导入请求 100% 返回 403；损坏包/路径穿越包 100% 被拒且**不改动现有数据** |
| 可用性 | 导出/导入均从设置页一键发起，无需命令行、无需停容器 |
| 成本 | 不新增运行时依赖（详见 §3 P0-1）；不引入后台任务/进度轮询架构 |

---

## 2. 用户故事

1. 作为**家庭管理员（owner）**，我想在设置页一键导出完整备份（含照片），以便换设备、重装或升级前把全部家当安全带走。
2. 作为**家庭管理员**，我想在导入前看到备份包的时间、格式版本、数据统计和校验结果，以免误选了错误或过期的文件。
3. 作为**家庭管理员**，我想在全新实例的初始化完成后直接导入备份并恢复原密码登录，以便换设备后无缝继续记账，而不用逐条重录。
4. 作为**家庭成员（普通 user）**，我希望我**不能**导出或导入整库备份，以免我误操作覆盖全家的数据或拿走不该拿的资料。
5. 作为**家庭管理员**，我想在导入被拒绝时得到清晰原因（版本过新/文件损坏/体积超限/目标非空），以便我知道该换包还是该先处理当前数据。

---

## 3. 需求池

### 3.1 关键决策一：备份范围与粒度（先定这个，其余随之）

**建议：备份粒度 = 整个 SQLite 数据库文件 + `uploads` 附件目录 + `manifest.json`，打成单一归档包。不逐表挑选导出。**

理由：

- 现有数据模型（DESIGN §3）共 10+ 张业务表（`entities`、`entity_fields`、`tags`、`entity_types`、`attachments`、`maintenance`、`notifiers`、`notification_log`、`groups`、`user_groups`、`users`、`invitations`）。逐表导出又要重写一套与 repo 层平行的序列化逻辑，必然漂移，违背"最小"且与战略评审"上游口径靠注释维持"的教训相悖。
- SQLite database 文件本身**就是**完整且自洽的快照（含 schema、`PRAGMA user_version`、全部表、索引、父子关系）。用 `VACUUM INTO` / online backup API 取一致快照即可一步覆盖 G1，无需枚举表。
- **JWT secret 的物理位置决定了它天然不在备份范围内**：工程评审 §3.3 已确认默认持久化到 `/data/.jwt_secret`（`config.rs:103-126`），是**文件**，不在 SQLite 内。既然备份只取 DB + uploads，secret 自动被排除 → 恢复后旧令牌自然失效、需重新登录。这既安全又省事（见 3.5 待确认 Q1）。
- 附件在库里只有元数据，文件在 `HOMEITEM_UPLOAD_DIR`（默认 `./data/uploads`，README:101）；必须同时打包目录并做路径白名单映射，否则 G1 不成立。

**范围清单（建议）**：

| 内容 | 是否入包 | 说明 |
|---|---|---|
| SQLite 全库（所有业务表 + schema + user_version） | ✅ 是 | 含用户、组、角色、令牌版本号 token_version、邀请等 |
| `uploads/` 全目录文件 | ✅ 是 | 逐文件记 SHA-256 |
| `manifest.json` | ✅ 是 | 格式/版本/时间/校验和/内容清单 |
| `data/.jwt_secret`（JWT 签名密钥） | ❌ 否 | 见 Q1；恢复后旧令牌失效 |
| SMTP 密码等环境变量 / 配置文件 | ❌ 否 | 密钥类不入包；新实例重新配置 |
| 通知去重日志 `notification_log` | ✅ 是 | 随整库带入，成本为零，避免恢复后重复发信 |
| 前端 `dist`、Docker 配置 | ❌ 否 | 属部署物，非用户数据 |

### 3.2 关键决策二：归档格式（zip vs tar.gz）——产品倾向：**b（tar.gz，零新依赖）**

主理人预研事实：本地 cargo 缓存无 `zip` crate，`Cargo.lock` 仅有间接依赖 `flate2 1.1.11` + `miniz_oxide`；README 与评审把"离线可构建"当作交付确定性。

| 方案 | 产品判断 |
|---|---|
| (a) 加 `zip` 依赖 | ❌ 不倾向。首次构建必须联网（`rsproxy.cn` 未必稳定），破坏离线可构建承诺；为一个"用户不直接打开"的黑盒格式引入供应链与 CI 风险。 |
| **(b) 用现成 `flate2` 写 tar.gz（tar header 约 50 行）** | ✅ **倾向**。零新依赖、离线可构建、格式透明可控；备份包对用户是**黑盒**——用户只负责保存文件、恢复在应用内导入，无需 Windows 资源管理器双击打开，故 ZIP 的生态兼容价值在本场景≈0。代价是手工查看需第三方解压工具，在文档里注明"无需手工解压"。 |

> 若未来出现"导出包要被外部系统消费/用户强烈要求双击打开"的真实需求，再升格为 P2 加 zip 支持（可同时读两种格式）。**当前不做。**

### 3.3 P0 —— 必须做（最小集）

| ID | 需求 | 理由 / 验收要点 |
|---|---|---|
| P0-1 | **零新依赖实现归档**：用 `flate2`（已在 lock）生成/读取 `tar.gz`，自写 tar header；启用 `rusqlite` 的 `backup` feature | 见 3.2；这是 A2 "2–3 人日"能成立的前提。`backup` feature 是同 crate 的 feature flag（`crates/backend/Cargo.toml:20` 现为 `bundled` 无 `backup`），不引入新 crate，但需重新编译。online backup API 保证 WAL 下快照一致——**这是"不能用简单 cp"的技术根因**（战略评审 F1 明示 DESIGN:180 WAL）。 |
| P0-2 | **导出**：对当前库做在线一致性快照 → 连同 `uploads/` 与 `manifest.json` 打成归档；`Content-Disposition: attachment; filename="homeitem-backup-<YYYYMMDD-HHMMSS>-<appVersion>.tar.gz"` | 一次动作产出完整可迁移包（G1）。快照必须一致，否则恢复出的库可能损坏。 |
| P0-3 | **manifest.json**：至少含 `format`、`formatVersion`(int，v1)、`createdAt`(RFC3339)、`appVersion`、`schemaUserVersion`(`PRAGMA user_version`)、DB 文件的 `sizeBytes`+`sha256`、`attachments` 的 `{count,totalBytes}` 与逐文件 `{path,sizeBytes,sha256}`、各实体 `counts` | G3 的可验证底座；`counts` 供导入预览展示"内容摘要"（用户故事 2），也是验收比对基准。 |
| P0-4 | **导入预览**：上传归档 → 只读解包到临时目录 → 校验完整性/版本/大小 → 返回 manifest 摘要 + `compatible`/`warnings`，**不落库、不改数据** | 用户故事 2 + "避免导错文件"；也让前端能在危险操作前展示摘要。 |
| P0-5 | **导入执行**：再次上传（最小实现不做临时 token）→ 服务端独立重校验 manifest → **校验全部通过后才**原子替换 DB 与 uploads；任一步失败必须回滚到导入前状态 | 防止"半恢复"造成数据全损（G2/G3）；不能信任 preview 结果，import 必须自带完整校验。 |
| P0-6 | **鉴权**：导出与导入（含预览）均**仅 owner**；模式参照 `api/notifiers.rs:27` 的 `require_owner` | 整库数据是最敏感资产；与普通成员不得管理通知器（`api/notifiers.rs`）的现有口径一致。用户故事 4。 |
| P0-7 | **导入前置条件**：仅允许恢复到"无用户创建数据"的目标（空库；系统播种的默认 Location/Item 类型不算）；非空返回 `BACKUP_TARGET_NOT_EMPTY` | 与上游已核实行为一致（见附录：上游导入要求目标 collection 为空）。避免覆盖进行中的账本，也绕开 UUID/组 ID 冲突的合并难题。见 Q2。 |
| P0-8 | **防护**：大小上限（`HOMEITEM_MAX_BACKUP_MB`，默认 **200**）、manifest 必填字段校验、逐文件 SHA-256 比对、`formatVersion` 与 `schemaUserVersion` 上限检查（拒绝未来版本）、归档内所有路径白名单相对路径校验（防 tar slip） | G3 + §6 风险；复用现有 `db/mod.rs:88` 的 `safe_join` 思路与 `error.rs` 统一错误体。 |
| P0-9 | **前端入口**：`/settings` 新增「备份与恢复」区块：导出按钮、导入文件选择 + 摘要展示 + 危险二次确认 + 结果提示（含"恢复后请用原密码重新登录"） | 用户故事 1/3；不做 CLI 先行（主理人的 A2 允许 UI 第二阶段，但产品上"一键"是 G2 的体验底线，且实现成本低于再做一个 CLI）。 |
| P0-10 | **自带回归测试**：导出→空库→导入往返一致性、附件 SHA-256、损坏包拒绝、非 owner 拒绝、非空目标拒绝、tar slip 拒绝 —— 至少这 6 类入库 | 工程评审 §4 指出 HTTP 层与迁移路径零覆盖；本功能是"唯一副本"的最后防线，必须有可复跑的守护。 |

### 3.4 P1 —— 应该做（可排在同迭代尾部）

| ID | 需求 | 理由 |
|---|---|---|
| P1-1 | 导入前自动**备份当前库**（即使用户选了空库，也留一份"恢复前快照"） | 廉价的回滚保险；若 P0-5 原子性有边界情况，用户仍可自救。 |
| P1-2 | 导出时 `Content-Length` 与写超时放宽（Salvo 默认写超时对大包不足；上游也专门处理了慢响应） | 家庭照片多时归档可达数百 MB，避免浏览器端"下载失败"误判。 |
| P1-3 | 导出/导入记录一条审计日志（时间、owner、结果、字节数；**不记**密钥） | 排障与责任界定；成本极低。 |
| P1-4 | README 增补「备份与恢复」段：包内含什么、不含什么（JWT secret/SMTP 密码）、恢复后需重新登录、妥善保管备份包 | 把产品决策透明化，避免"以为密码也能恢复"的误解。 |

### 3.5 P2 / 明确范围外 —— 不做（防范围蔓延）

| 能力 | 状态 | 理由 |
|---|---|---|
| 后台导出任务、进度条、轮询、WebSocket、任务历史/删除 | ❌ 不做 | 上游已核实有整套 `Enqueue`/`progress`/blob 暂存；本项目家庭规模数据量小、单容器，同步导出即可。这是 A2 "最小"的核心让渡。 |
| 增量/差异备份、定时自动备份、备份轮转与清理任务 | ❌ 不做 | 上游有 `ListOlderThan` sweep；当前先解决"能不能取回"，"自动化"是下一阶段。 |
| 备份加密 / 密码保护 | ❌ 不做 | 涉密钥管理与 UX 复杂度；文档提示"备份包含全部数据，请存放在可信位置"即可。 |
| 云存储 / S3 / 对象存储 | ❌ 不做 | 战略评审 T2 已定单容器 SQLite；上游用 gocloud blob，本项目无收益。 |
| 覆盖非空库 / 合并导入 | ❌ 本期不做（Q2 拍板） | UUID、组 ID、用户冲突语义复杂，违背最小。 |
| 跨组 / 跨租户恢复；部分/选择性恢复 | ❌ 不做 | 破坏租户隔离与一致性保证。 |
| ZIP 格式兼容（写出/读入） | ❌ 本期不做（见 3.2） | 格式对用户透明，无实际价值。 |
| 改数据模型、改 CSV 契约、改迁移策略 | ❌ 不做 | 增量 PRD 的边界。 |

### 3.6 技术前提（架构师落地前必须确认）

1. `crates/backend/Cargo.toml:20` 的 `rusqlite` 需从 `features = ["bundled"]` 改为 `features = ["bundled", "backup"]`；**同一 crate 的 feature flag，不引入新依赖，但需重新编译**。
2. 归档用 `flate2 1.1.11`（已在 `Cargo.lock`，间接依赖）自写 tar header；**不新增 `zip` crate**，保持离线可构建。
3. 路径拼接沿用 `db/mod.rs:88` 的 `safe_join`；owner 校验沿用 `api/notifiers.rs:27` 的 `require_owner`。
4. 导入的原子替换需要短暂切换/关闭连接池——架构师需在设计里明确"何时停服/是否要求无人写入"；产品侧只要求结果原子、失败可回滚。

---

## 4. API 契约草案

> 前缀 `/api/v1`，JSON 线协议 camelCase，统一错误体 `{ "error": "...", "code": "..." }`（DESIGN §4）。所有端点**必须 owner**，否则 `403 OWNER_REQUIRED`。以下给出具体字段，架构师据此细化。

### 4.1 `GET /backup/export`

- 鉴权：Bearer；owner。
- 请求：无 body。
- 响应：二进制流。`Content-Type: application/gzip`；`Content-Disposition: attachment; filename="homeitem-backup-20261215-083000-0.1.0.tar.gz"`。
- 失败：`401` / `403 OWNER_REQUIRED` / `500 BACKUP_EXPORT_FAILED`。
- 备注：导出的是**当前时刻一致性快照**；导出过程不阻塞其他请求的写（online backup）。

### 4.2 `POST /backup/import/preview`

- 鉴权：Bearer；owner。
- 请求：`multipart/form-data`，字段名 `file`（归档文件）。
- 响应 `200`：

```json
{
  "format": "homeitem-backup",
  "formatVersion": 1,
  "createdAt": "2026-12-15T08:30:00Z",
  "appVersion": "0.1.0",
  "schemaUserVersion": 4,
  "sizeBytes": 15933440,
  "counts": {
    "entities": 42, "locations": 6, "tags": 10, "entityFields": 35,
    "attachments": 12, "maintenance": 8, "notifiers": 1,
    "users": 3, "groups": 1, "invitations": 0
  },
  "compatible": true,
  "warnings": [
    "备份来自不同应用版本（0.1.0 → 当前 0.1.1），恢复后请检查数据"
  ],
  "checksumVerified": true
}
```

- 语义：**只读**，解包到临时目录、校验后删除；不触碰当前 DB/uploads。`compatible=false` 时前端禁止进入"执行导入"。
- 失败：`400 INVALID_MULTIPART`、`413 BACKUP_TOO_LARGE`、`415 UNSUPPORTED_ARCHIVE`、`422 BACKUP_BAD_MANIFEST`、`422 BACKUP_CHECKSUM_MISMATCH`、`422 BACKUP_FORMAT_TOO_NEW`。

### 4.3 `POST /backup/import`

- 鉴权：Bearer；owner。
- 请求：`multipart/form-data`，字段 `file`（归档）+ `confirm`（字符串，前端二次确认后填 `"RESTORE"`；仅作 UX 双保险，**服务端不以此代替鉴权/校验**）。
- 成功 `200`：

```json
{
  "restoredAt": "2026-12-15T09:12:44Z",
  "formatVersion": 1,
  "counts": { "entities": 42, "attachments": 12, "users": 3 },
  "tokensRevoked": true,
  "message": "恢复完成，请使用原账号密码重新登录"
}
```

- 失败码（在 preview 基础上追加）：`409 BACKUP_TARGET_NOT_EMPTY`、`409 BACKUP_CONFLICT`（并发导入/导出中）、`422 BACKUP_UNSAFE_PATH`（tar slip，含 `..`/绝对路径/非白名单前缀）、`500 BACKUP_RESTORE_FAILED`（**必须已回滚**）。
- 语义：服务端**独立重新完整校验**（不信任 preview）；全部通过后再原子替换。成功后旧令牌失效（`tokensRevoked=true`）。

### 4.4 `manifest.json` schema（归档内）

```json
{
  "format": "homeitem-backup",
  "formatVersion": 1,
  "createdAt": "2026-12-15T08:30:00Z",
  "appVersion": "0.1.0",
  "schemaUserVersion": 4,
  "db": {
    "path": "db/homeitem.db",
    "sizeBytes": 245760,
    "sha256": "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08"
  },
  "attachments": {
    "count": 12,
    "totalBytes": 15728640,
    "entries": [
      { "path": "attachments/3f/a1b2c3d4.jpg", "sizeBytes": 204800,
        "sha256": "..." }
    ]
  },
  "counts": {
    "entities": 42, "locations": 6, "tags": 10, "entityFields": 35,
    "attachments": 12, "maintenance": 8, "notifiers": 1,
    "users": 3, "groups": 1, "invitations": 0
  }
}
```

约束：`format` 必须精确等于 `"homeitem-backup"`；`formatVersion` 为正整数且 `<= SUPPORTED_FORMAT_VERSION`；所有 `path` 为归档内相对路径、无 `..`、无前导 `/`、前缀仅限 `db/` 与 `attachments/`；`sha256` 为 64 位小写十六进制。

### 4.5 错误码汇总

| HTTP | code | 触发 |
|---|---|---|
| 401 | `UNAUTHORIZED` | 未登录 |
| 403 | `OWNER_REQUIRED` | 非 owner |
| 400 | `INVALID_MULTIPART` | 缺 `file` 字段 / 非 multipart |
| 409 | `BACKUP_TARGET_NOT_EMPTY` | 目标库已有用户数据（P0-7） |
| 409 | `BACKUP_CONFLICT` | 并发导出/导入 |
| 413 | `BACKUP_TOO_LARGE` | 超过 `HOMEITEM_MAX_BACKUP_MB` |
| 415 | `UNSUPPORTED_ARCHIVE` | 非 gzip/tar 或解包失败 |
| 422 | `BACKUP_BAD_MANIFEST` | manifest 缺失/字段不全/格式串不符 |
| 422 | `BACKUP_CHECKSUM_MISMATCH` | DB 或任一附件 SHA-256 不符 |
| 422 | `BACKUP_FORMAT_TOO_NEW` | `formatVersion > SUPPORTED` |
| 422 | `BACKUP_SCHEMA_TOO_NEW` | **仅 import**：`schemaUserVersion >` 当前迁移支持（参照 `migrations.rs:219-223`）；preview 改为 200 + `compatible=false` |
| 422 | `BACKUP_UNSAFE_PATH` | 归档内路径越界（tar slip） |
| 500 | `BACKUP_EXPORT_FAILED` / `BACKUP_RESTORE_FAILED` | 内部错误（响应不含堆栈；需按战略评审 A5 记 5xx 日志） |

---

## 5. 用户交互草案

### 5.1 入口

`/settings` 页面新增独立区块「**备份与恢复**」（与组成员、组设置并列）。不新增顶部菜单项，避免导航膨胀；设置页已是管理员操作的既有归属（DESIGN §6.4）。

### 5.2 导出

- 标题「导出完整备份」，说明文案：**"包含全部物品、位置、标签、照片和账号信息；不包含登录密钥与邮件密码。请妥善保管备份文件。"**
- 单个主按钮「导出备份（.tar.gz）」。点击后 `busy` 态 + "正在生成备份…"；失败用 `<p class="error">` 显示 code 对应中文提示；成功由浏览器下载文件。
- 与现有页面一致：用 `busy`/`error` 信号模式（`settings.rs` 已有 `Result` 正确显示错误的先例）。

### 5.3 导入（危险操作，三步）

1. **选择文件**：文件输入 + "选择备份文件（.tar.gz）"。
2. **预览摘要**：选文件后自动调 `/backup/import/preview`，展示卡片：备份时间、来源版本、格式版本、数据统计（物品数/位置数/附件数/用户数）、校验状态。`compatible=false` 时红色提示"该备份版本不受支持，无法恢复"并**禁用**下一步；有 `warnings` 时黄色提示。
3. **二次确认**：模态框，必须勾选「我理解：恢复将替换当前所有数据，且当前登录会失效」并手动点「确认恢复」。文案要明确写出当前库会被清空——这是产品层的兜底，不能只靠技术上的空库检查。
4. **执行与结果**：调 `/backup/import`；"正在恢复，请勿关闭页面…"；成功后跳转登录页并显示"恢复完成，请用原账号密码重新登录"；失败显示中文错误码提示且明确"当前数据未被改动"。

### 5.4 交互约束

- 导入按钮默认 `disabled`，仅 owner 可见可点；普通成员整个区块隐藏（不展示"无权限"按钮以免诱导）。
- 不使用进度条（P2 明确不做）；用 busy 文案代替。
- 所有错误复用 `error.rs` 的 `code` → 中文映射，不暴露堆栈。

---

## 6. 安全与风险

| 风险 | 防护（对应需求） | 残留/说明 |
|---|---|---|
| 导入恶意/损坏归档导致进程崩溃或数据全损 | 大小上限 200MB（P0-8）；gzip 解压**限制解压后总字节数**防 zip/tar 炸弹；manifest 必填校验 + DB/附件逐项 SHA-256；解包到临时目录，**全部校验通过后才替换**；失败回滚（P0-5） | 仍需架构师确认"替换"的原子边界（3.6-4） |
| 路径穿越（tar slip / Zip Slip）写任意文件 | 归档内路径强制相对、无 `..`、无绝对路径、前缀白名单 `db/`+`attachments/`；复用 `safe_join`（`db/mod.rs:88`）；`BACKUP_UNSAFE_PATH` 拒绝 | tar 无原生"目录遍历"保护，必须自拟校验 |
| 越权 | 导出/预览/导入统一 `require_owner`（P0-6）；导出含全库数据，不向普通成员开放；会话 middleware 每次回查角色与 `token_version`（DESIGN §6.2） | — |
| 备份包泄露敏感数据 | 包内含 Argon2id 密码哈希、SMTP 通知器配置、全部照片 → 文档显著提示"包含全部数据，请存放可信位置"；加密为 P2 不做 | JWT secret **不在包内**（Q1），泄露包不能直接伪造令牌 |
| 恢复后旧令牌仍有效 | 不备份 `.jwt_secret` → 新实例密钥不同 → 旧令牌自然失效；`tokensRevoked=true` 提示重新登录 | 需 Q1 拍板；若决定备份 secret 则此防护消失（不建议） |
| 未来版本包导致不可恢复 | 校验 `formatVersion <= SUPPORTED` 与 `schemaUserVersion <=` 当前迁移上限（P0-8，参照 `migrations.rs:219-223` 的"更高版本拒绝启动"） | `appVersion` 不同只警告不拒绝（宽松兼容） |
| 并发写入时导出/导入产生不一致 | 导出用 SQLite online backup（WAL 一致，P0-1）；导入要求空库 + `BACKUP_CONFLICT` 拒绝并发（P0-7） | 架构师需定义导入期间是否短暂拒写 |
| 5xx 被掩码且不记录 | 复用 `error.rs` 统一体；`BACKUP_*_FAILED` 按战略评审 A5 补一行 `tracing::error!`，客户端内容不变 | 属独立行动 A5，本 PRD 只提出要求 |

---

## 7. 验收标准（可测试 Checklist）

> 验收数据集（建议固化成测试夹具）：**20+ 物品**（含父子关系、归档、数量/低库存）、**3 层位置层级**、**10+ 标签含父子**、**每物品 2+ 自定义字段且覆盖 text/number/boolean/time**、**5+ 附件**（含中文文件名、>1MB 文件）、**8 保养记录**、**2 通知器**、**3 用户 / 1 组 / 含 user+owner 角色**、**1 邀请**。

- [ ] **AC1 导出→清空→导入→数据完全一致**：用验收数据集导出包 → 在全新实例（已完成 setup、空业务数据）导入 → 逐表比对：物品、位置层级与有效位置、标签父子、自定义字段四类型、物品父子关系、归档状态、保养记录、通知器配置、用户与组角色、邀请 —— 全部字段一致（以 manifest `counts` + 逐表行比对为准）。
- [ ] **AC2 附件字节一致**：所有附件的 `sha256` 与导出前逐一相等；随机抽 1 个附件经 `GET /entities/{id}/attachments/{aid}` 下载后字节相等；中文文件名不乱码。
- [ ] **AC3 损坏包拒绝且不改数据**：篡改 manifest 的 sha256 → `422 BACKUP_CHECKSUM_MISMATCH`；截断 gzip → `415`；`formatVersion=99` → `422 BACKUP_FORMAT_TOO_NEW`；缺 manifest → `422 BACKUP_BAD_MANIFEST`。**每种情况下原库数据逐表校验与导入前完全相同。**
- [ ] **AC4 非 owner 拒绝**：普通 user 调三个端点 → `403 OWNER_REQUIRED`；未登录 → `401`；且均未产生任何临时落盘残留。
- [ ] **AC5 路径穿越拒绝**：构造含 `../escape` 与 `/abs/path` 条目的归档 → `422 BACKUP_UNSAFE_PATH`，目标目录无新增文件，现有数据未变。
- [ ] **AC6 非空目标拒绝**：在已有物品的实例导入 → `409 BACKUP_TARGET_NOT_EMPTY`，数据未变。
- [ ] **AC7 体积超限**：构造超过 `HOMEITEM_MAX_BACKUP_MB` 的请求 → `413 BACKUP_TOO_LARGE`，在解包前拒绝。
- [ ] **AC8 恢复后令牌失效**：导出时持有有效令牌，导入完成后用该令牌调 `GET /user` → `401`；用原密码重新登录成功且数据可见。
- [ ] **AC9 快照一致性**：导出过程中并发写入（模拟），导出包内 DB 通过 `PRAGMA integrity_check` 且无半事务。
- [ ] **AC10 离线构建**：在断网环境 `cargo build --offline -p backend` 成功（验证未引入 `zip` 新依赖；`backup` feature 已启用）。

---

## 8. 待确认问题（需架构师 / 用户拍板）

| # | 问题 | 我的建议 | 影响 |
|---|---|---|---|
| **Q1** | **JWT secret 是否备份？** | **不备份**。它在 `/data/.jwt_secret`（文件、非 DB），天然排除；恢复后旧令牌失效需重新登录。理由：备份包常存网盘/邮件，不应成为"令牌伪造密钥"；令牌本就 24h/30d 过期，重登成本极低；符合"恢复后需主动接管"的安全语义。 | 若决定备份，则恢复后旧令牌继续有效，且备份包泄露风险上升，需重新设计 §6 与 AC8。 |
| **Q2** | **恢复是覆盖、空库导入还是合并？** | **P0 = 仅空库导入 + 整库覆盖**（同上游已核实行为）；覆盖非空库列 P1/P2 并强制"先自动备份当前库 + 强确认"。合并模式因 UUID/组 ID/用户冲突复杂，本期不做。 | 决定 P0-7 与前端确认文案；若必须支持"原地回滚非空库"，工作量显著增加。 |
| **Q3** | **备份文件命名规则** | `homeitem-backup-<YYYYMMDD-HHMMSS>-<appVersion>.tar.gz`（秒级时间戳，版本便于识别兼容性） | 影响 4.1 `Content-Disposition` 与文档。 |
| **Q4** | **归档格式最终确认：tar.gz (b) vs zip (a)** | **tar.gz（b）**，理由见 3.2；保持离线可构建是硬约束。 | 若选 a，需确认 CI/用户构建环境联网策略，并重估工期。 |
| **Q5** | 导入大小上限默认值 | `HOMEITEM_MAX_BACKUP_MB` 默认 **200**（家庭场景照片量级），可按 `HOMEITEM_*` 既有模式配置 | 过小则大量照片用户无法恢复；过大增加解压炸弹风险。 |
| **Q6** | 导入期间是否短暂拒绝写入 / 是否需停容器 | 产品只要求"结果原子、失败可回滚"；建议导入时短时拒写并明确提示用户稍候（约几秒） | 影响架构师对连接池切换与并发的设计。 |
| **Q7** | `appVersion` 不同但 `formatVersion` 相同的备份 | **只警告不拒绝**（`warnings`），依赖 `schemaUserVersion` 上限做硬门禁 | 过严会让跨版本升级后无法恢复旧备份，违背"可完整取回"。 |

---

## 附录：上游对照（已用 GitHub 核实，**不照搬**）

核实来源：`sysadminsmedia/homebox` 的 `backend/app/api/handlers/v1/v1_ctrl_exports.go` 与 `backend/internal/data/repo/repo_exports.go`（2026-12 通过 GitHub API 读取）。

上游实际做法（事实）：

- 导出是**异步任务**：`POST /v1/group/exports` 入队 → 轮询 `GET /v1/group/exports/{id}` → `GET /v1/group/exports/{id}/download` 下载 artifact；有 `progress`/`status`/`sizeBytes` 字段与列表/删除端点。
- 导入 `POST /v1/group/import`：**仅 owner**；要求目标组**为空**（"no user-created items, tags, templates, notifiers, or custom types"，否则 409）；multipart 上传暂存到 blob `{gid}/imports/{uuid}.zip`，后台 worker 恢复；demo 模式禁止。
- 安全：下载/删除时用 `path.Clean` + group 前缀校验防越权；owner 检查；大包设置 `Content-Length` 与放宽写超时。

本项目**有选择地借鉴**：✅ 仅 owner 导入、✅ 目标空库前置、✅ 大包写超时、✅ 路径前缀校验；**明确不借鉴**：❌ 异步任务/进度/轮询、❌ blob 存储与任务轮转、❌ ZIP 格式、❌ 组级多租户导出模型（本项目单组家庭场景，直接整库）。
