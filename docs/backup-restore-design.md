# 最小备份与恢复 —— 增量架构设计

- 架构师：高见远（Gao）
- 版本：v1.0（供工程师直接实现）
- 上游输入：`docs/backup-restore-prd.md`（许清楚，v1.0）
- 基线：`master b07b0976`，工作分支 `fix/backup-restore`；只读设计，**未改任何源码**
- 目标：**零新增 crate 下载**、单容器、同步、全库级 tar.gz 备份与空库恢复

> 说明：主理人提到的 `reviews/v3-strategy-review.md` 在本工作区不存在（`find . -name '*strategy*review*'` 无结果），本设计对该背景的引用全部以 PRD §0 / §1 / §3 / §6 的转述为准，未臆造该文件内容。

---

## 0. 证据基线（所有结论可回溯）

| 结论 | 证据 |
|---|---|
| WAL + 连接池 | `crates/backend/src/db/mod.rs:21-38`（`PRAGMA journal_mode = WAL`、`busy_timeout=5000`、pool max 8）；`docs/DESIGN.md:180` |
| `rusqlite 0.42` 只开 `bundled` | `crates/backend/Cargo.toml:20`：`rusqlite = { version = "0.42", features = ["bundled"] }` |
| `sha2` **已在依赖树**：0.10.9 与 0.11.1 两个版本 | `Cargo.lock:3648-3657`（0.10.9）、`Cargo.lock:3659-3667`（0.11.1）；0.10.9 被 `cookie 0.18.3`（`Cargo.lock:562`）与 `wasm_split_macros`（`Cargo.lock:4461`）依赖 |
| 本地缓存有 sha2 / flate2 / rusqlite 源码 | `D:/Programfiles/PATH/rustup/cargo/registry/src/rsproxy.cn-e3de039b2554c837/` 下 `sha2-0.10.9`、`sha2-0.11.1`、`flate2-1.1.11`、`rusqlite-0.42.0` 均存在 |
| workspace 层**没有**声明 sha2 | 根 `Cargo.toml` 的 `[workspace.dependencies]` 只有 common/serde/serde_json/chrono/uuid/thiserror |
| `flate2` / `miniz_oxide` / `rusqlite` / `tokio-util` 在 lock | `Cargo.lock:1025` / `2120` / `3078` / `4041`（tokio-util 0.7.20） |
| 附件相对路径格式固定为 `{entity_id}/{uuid}{ext}` | `crates/backend/src/api/attachments.rs:151-174`（`rel = format!("{entity_id}/{attachment_id}{ext}")`、先 `rename` 后落库） |
| 路径穿越防护可复用 | `crates/backend/src/db/mod.rs:88-107` `safe_join`（canonicalize parent + `starts_with`） |
| owner 校验可复用 | `crates/backend/src/api/notifiers.rs:27-33` `require_owner`；`crates/backend/src/auth/guard.rs:27-30` `require_user` |
| multipart 上传与二进制下载已有范式 | `crates/backend/src/api/csvio.rs:479-498`（`form_data()` + `file.size()` 上限）、`csvio.rs:162-187`（`ResBody::Once` + `Content-Disposition`）；前端 `crates/frontend/src/api.rs:452-481`（`post_file`）、`484-509`（blob 下载） |
| 错误体契约 | `crates/common/src/error.rs`：`ApiError { error, code, fields }`；`crates/backend/src/error.rs:36-72`（`code()` / `status()` / `payload()` 掩码内部错误） |
| 迁移上限检查已有先例 | `crates/backend/src/db/migrations.rs:220-238`（`user_version > MIGRATIONS.len()` 直接拒绝启动）；`migrations::count()` 可复用 |
| 全库共 14 张表 | `crates/backend/src/db/migrations.rs` 的 14 处 `CREATE TABLE`：`app_settings, users, groups, user_groups, group_invitations, entity_types, entities, tags, entity_tags, entity_fields, attachments, maintenance_entries, notifiers, notification_log` |
| setup 播种 2 个 entity_type | `crates/backend/src/db/repo/taxonomy.rs:185-201`（`Location` / `Item`）；`users.rs:229-231` `count_users` |
| 令牌每次请求回查 role + token_version | `crates/backend/src/auth/middleware.rs:58-86` |
| JWT secret 是文件、不在 DB | `crates/backend/src/config.rs:103-126`（`data/.jwt_secret`） |
| `tokensRevoked` 可用列 | `crates/backend/src/db/repo/users.rs:25,159,166-169`（`token_version`，改密码时 +1） |

---

## 1. 实现方案

### 1.1 需要修正的一个关键前提（务必先读）

PRD / 主理人预研说"零新依赖"，这个结论**对"无需下载新 crate"成立**，但 Rust 的作用域规则要求：**间接依赖不能直接用 `use`**。因此除 `rusqlite` 加 `backup` feature 外，还必须在 `crates/backend/Cargo.toml` **显式声明两行**，否则 `use sha2::...` / `use flate2::...` 编译失败：

```toml
# crates/backend/Cargo.toml
rusqlite = { version = "0.42", features = ["bundled", "backup"] }  # 原 bundled 后追加 backup
sha2 = "0.10"        # 新增直接依赖行；解析到 lock 中已有的 0.10.9，缓存命中
flate2 = "1.1"       # 新增直接依赖行；解析到 lock 中已有的 1.1.11，缓存命中
```

- 根 `Cargo.toml` 的 `[workspace.dependencies]` 无 sha2/flate2，**不建议为此改 workspace 文件**：backend 现有 `salvo`/`tokio`/`rusqlite` 等也都是 crate 内直接声明（`Cargo.toml:14-32`），直接写 `sha2 = "0.10"` 与既有风格一致，且只动 1 个文件。
- `sha2` 选 **0.10.9** 而非 0.11.1：前者已有 `cookie`/`wasm_split_macros` 在 lock 中且 API 稳定（`Sha256::digest`）；两者源码都在缓存，但 0.10 是事实标准。
- **hex 编码自己写**（`format!("{:02x}", b)`），不要加 `hex` crate。
- 验收 AC10（`cargo build --offline -p backend`）仍然成立：三处改动均指向 lock 中已有、缓存中已有的版本；`backup` 是同一 crate 的 feature flag（会重编译 rusqlite，但不联网）。

### 1.2 整体数据流

```
导出（GET /api/v1/backup/export，owner）
  ① try_write(backup_gate)  ── 拒绝并发 → 409 BACKUP_CONFLICT
  ② spawn_blocking:
     a. pool.get() 源连接 + Connection::open(临时 db 文件) 目标
     b. rusqlite::backup::Backup::new(&src, &mut dst).run_to_completion(...)
        → 得到 WAL 一致快照（不阻塞其他 SQLite 读/写，备份 API 自带页级一致性）
     c. 遍历 config.upload_dir 下全部文件 → 复制到 staging/attachments/
     d. 对账：打开快照 DB，SELECT path FROM attachments；每个引用文件必须在 staging 中存在且 SHA-256 与复制时记录一致
     e. 从快照 DB 查询各表 counts；计算 DB 文件 SHA-256、附件 size/sha256
     f. 写 staging/manifest.json
     g. flate2::write::GzEncoder + 自写 tar header → 临时 .tar.gz
  ③ 清理 staging；临时归档 → HTTP 二进制响应（Content-Type: application/gzip + Content-Disposition）
  ④ finally: 释放 gate，删除临时文件

导入 preview（POST /backup/import/preview，owner）
  上传 → 大小上限（解包前）→ 解压到临时目录（带字节预算 + 路径白名单）→ 解析/校验 manifest + 逐项 SHA-256 + staged DB integrity_check
  → 返回摘要（只读，结束即删临时目录；不触碰当前 DB/uploads）

导入 execute（POST /backup/import，owner）
  ① try_write(gate) → 409 BACKUP_CONFLICT
  ② 重新完整校验一次（不信任 preview；preview 不产生任何服务端状态）
  ③ 空库前置检查（P0-7）
  ④ 同一 spawn_blocking 内：
     a. hold/ 保存当前 uploads（rename，同盘原子）
     b. 将 staging/uploads rename 到 config.upload_dir（失败则立刻回滚 a）
     c. 独占连接：ATTACH staged DB 为 restore → BEGIN
        DELETE 全 14 表 → INSERT ... SELECT 全 14 表 → UPDATE users SET token_version=token_version+1
        → PRAGMA main.user_version = manifest.schemaUserVersion → COMMIT
     d. 任一步失败：事务自动 rollback + uploads 从 hold/ 回滚 + 清理临时目录
  ⑤ 返回 RestoreResult（tokensRevoked=true）；前端清 token 跳登录页
```

### 1.3 关键一致性设计：DB 与 attachments 如何对齐

**根因**：SQLite online backup 只保证 **DB 内部**一致（`db/mod.rs:30` WAL），附件是普通文件，二者不在同一事务里。

**采用"上传端闸门 + 导出端对账"双保险**（最小、无新依赖）：

1. **闸门 `BackupGate`**（`Arc<tokio::sync::RwLock<()>>`，放 `router::state` 注入 Depot）：
   - 导出/导入取 **write**（`try_write()`，失败即 `BACKUP_CONFLICT`）。
   - 附件 `upload`/`delete` 取 **read**（`api/attachments.rs:98/288`）；附件 `download` 取 **read**（公开路由，不经 AuthMiddleware，`attachments.rs:218`）。
   - 所有**写方法**（POST/PUT/PATCH/DELETE）在新增的 `WriteGateHoop` 里取 **read** 并 `ctrl.call_next().await`（`AuthMiddleware` 本身不调 `call_next`，`auth/middleware.rs:31-91`，不能在那里挂 guard）。
   - 效果：导出/导入期间无附件文件变动、无普通写入；读请求仍可用。家庭规模下暂停 < 数秒。
   - 这是对 PRD §4.1 "导出过程不阻塞其他请求的写" 的**有意收敛**：online backup 本身仍在线，但为保证 DB↔附件一致，应用层的短暂停写是必要代价。已在 §7 Q6 列为待确认，建议默认采用。
2. **导出端对账**（即使闸门失效也不产出坏包）：
   - 快照 DB 里 `SELECT path FROM attachments` 的每个路径，必须在 `staging/attachments/` 下有同名文件；
   - 复制附件时记录 size+sha256，打包前复算一次；不一致 → 整个导出失败 `BACKUP_EXPORT_FAILED`，不做"带伤导出"。
   - 归档里多出未被 DB 引用的孤儿文件是**允许**的（恢复后只是多余文件，不破坏一致性）。
3. **并发上传的原子落盘**：现有上传是先 `std::fs::rename(file.path(), &dst)`（`attachments.rs:171`），同盘时为原子替换；`or_else(copy)` 兜底路径可能被读到半文件，但对账的 SHA-256 复算会捕获。

### 1.4 原子性与回滚（导入失败/中断不留半恢复）

**设计取舍说明**：PRD §3.6-4 提出"原子替换 DB 文件 + 连接池切换"。**不建议直接 rename DB 文件**——r2d2 池中 8 个连接持有旧 inode 的 fd（`db/mod.rs:35`），替换路径后 `pool.get()` 仍读到旧库；重建池需要把 `Pool` 包进 `Arc<RwLock<_>>` 并改动所有 handler 的 `router::pool()` 调用，侵入面过大。

**采用 `ATTACH` + 单事务 SQL 恢复**（DB 部分是真正的事务原子）：

- 在同一个 `spawn_blocking` 中取得一条独占连接，`ATTACH DATABASE '<staged db>' AS restore`；
- `PRAGMA defer_foreign_keys = ON`（14 张表有外键，避免逐表排序踩约束）；
- `BEGIN IMMEDIATE` → 按 14 张表 `DELETE FROM main.<t>` → 按依赖顺序 `INSERT INTO main.<t> (cols) SELECT cols FROM restore.<t>`；
- `UPDATE main.users SET token_version = token_version + 1`（确保 `tokensRevoked=true`，即使同一实例恢复、JWT secret 没变也强制旧令牌失效；对应 AC8）；
- `PRAGMA main.user_version = <manifest.schemaUserVersion>`（`user_version` 参与事务）；
- `COMMIT`。任何一步 `?` 退出 → `Transaction` drop 自动 rollback，`DETACH` 清理。

**uploads 的原子性**用 rename + hold 回滚，且**在 DB 事务提交之前完成**：

```
成功路径：fs::rename(upload_dir, hold/uploads) → fs::rename(staging/uploads, upload_dir) → DB COMMIT
失败路径：DB rollback（自动）→ 若 upload_dir 已被换走：fs::rename(hold/uploads, upload_dir)
          → 删 staging / hold → 记录 tracing::error! → 500 BACKUP_RESTORE_FAILED
```

- staging、hold 均建在 `config.db_path.parent()` 之下（与 DB 同盘，`rename` 才是 O(1) 原子的）；若 `upload_dir` 在另一盘，`rename` 失败 → 回退 `copy + remove`，并在响应里记录 `warnings`（P1，最小版直接报 `BACKUP_RESTORE_FAILED` 并回滚，不静默半恢复）。
- Windows 文件锁：SQL 恢复不替换 DB 文件，规避了 DB 句柄锁；uploads 目录 rename 时闸门已保证无请求持有文件句柄，仍建议 3 次退避重试（50ms）后失败回滚。
- **用户可见语义**：任一失败，当前库逐表数据与导入前完全相同（AC3/AC5/AC6 可直接断言）。
- **P1-1 恢复前快照**：在换 uploads 之前用同一 backup API 把当前库 + uploads 复制一份到 `data/backup-before-restore-<ts>/`，成本极低。

### 1.5 tar.gz 实现细节（零新 crate）

**归档内路径（固定白名单）**：`manifest.json`、`db/homeitem.db`、`attachments/{entity_id}/{attachment_id}{ext}`。附件相对路径直接取 `attachments.path`（`attachments.rs:158` 格式），前端文件名**不进包**（中文原名已在 DB 的 `file_name` 列里）。所有路径为 ASCII `/` 分隔，规避 Windows 分隔符与 tar 中文名编码问题。

**USTAR header：512 字节，字段偏移如下**（写满 512，不足补 0）：

| 偏移 | 长度 | 内容 |
|---|---|---|
| 0..100 | 100 | 归档内路径（≤100 字节，超长直接拒绝） |
| 100..108 | 8 | mode，固定 `0000644\0` |
| 108..116 | 8 | uid `0000000\0` |
| 116..124 | 8 | gid `0000000\0` |
| 124..136 | 12 | size：11 位八进制 + `\0`（上限 8^11-1 ≈ 8.6GB，足够 200MB 上限） |
| 136..148 | 12 | mtime：11 位八进制 + `\0`（固定取 manifest.createdAt 的 Unix 秒，保证可复现） |
| 148..156 | 8 | checksum：先把这 8 字节填空格，求和后写 6 位八进制 + `\0` + ` ` |
| 156 | 1 | typeflag `b'0'`（普通文件） |
| 157..257 | 100 | linkname 全 0 |
| 257..263 | 6 | magic `ustar\0` |
| 263..265 | 2 | version `00` |
| 265..297 / 297..329 | 32/32 | uname/gname 全 0 |
| 329..337 / 337..345 | 8/8 | devmajor/devminor `0000000\0` |
| 345..500 | 155 | prefix 全 0（路径短，用不到） |
| 500..512 | 12 | padding 全 0 |

- 文件数据后按 `(512 - size % 512) % 512` 补 0；归档结尾写 **2 个全 0 块（1024 字节）**。
- 编码：`flate2::write::GzEncoder<W>`（`Compression::default()`）包住输出 `Write`；tar 块直接写进 encoder。解码用 `flate2::read::GzDecoder<Take<File>>`。
- tar slip 防护（解包侧）：仅接受 typeflag `0`/`\0`；路径必须相对、无 `..` 段、无前导 `/` 或 `\`、不含 Windows 盘符（正则 `^[A-Za-z]:`）、以 `/` split 后每段非空、顶层必须是 `manifest.json` / `db` / `attachments` 之一；逐路径 `seen.insert()` 去重；落盘用 `safe_join(staging, rel)` 思路（逐段 `PathBuf::push` 后 canonicalize parent 校验 `starts_with`）；遇目录条目只建目录不写文件。
- 解压炸弹防护：压缩输入 `file.size() <= max_backup_mb`；累计解压字节 `<= uncompressed_budget = max_backup_mb * 2`（照片已压缩，2× 足够）；条目数 `<= 10000`；单条目 size 不得超过剩余预算。超限立即 `BACKUP_TOO_LARGE` / `UNSUPPORTED_ARCHIVE`，且**在写任何生产路径之前**失败。

**关键函数签名（建议）**：

```rust
// db/backup.rs
pub const SUPPORTED_FORMAT_VERSION: u32 = 1;
const TAR_BLOCK: usize = 512;
const BACKUP_DIR: &str = "db";
const ATTACH_DIR: &str = "attachments";
const MANIFEST_NAME: &str = "manifest.json";

pub fn snapshot_db(pool: &Pool, dest: &Path) -> AppResult<()>;          // Backup::new + run_to_completion
pub fn sha256_hex(bytes: &[u8]) -> String;                              // sha2::Sha256
pub fn sha256_file(path: &Path) -> AppResult<String>;                   // 分块读 64KiB
fn write_tar_header(w: &mut impl Write, name: &str, size: u64) -> AppResult<()>;
fn write_tar_entry(w: &mut impl Write, name: &str, data: &[u8]) -> AppResult<()>;
fn finish_tar(w: &mut impl Write) -> AppResult<()>;                     // 1024 zero bytes
pub fn pack_archive(out: &mut impl Write, staging: &Path, manifest: &BackupManifest) -> AppResult<u64>;
pub fn unpack_archive(src: impl Read, dest: &Path, budget: UnpackBudget) -> AppResult<Vec<String>>;
pub fn parse_manifest(bytes: &[u8]) -> AppResult<BackupManifest>;       // 全字段必填校验
pub fn validate_staged(staging: &Path, m: &BackupManifest) -> AppResult<()>; // sha256 + integrity_check + user_version
pub fn counts_from_db(conn: &Connection) -> AppResult<EntityCounts>;
pub async fn create_backup(gate: &BackupGate, pool: &Pool, config: &Config) -> AppResult<(PathBuf, String)>;
pub async fn restore_backup(gate: &BackupGate, pool: &Pool, config: &Config, archive: &Path) -> AppResult<RestoreOutcome>;
```

### 1.6 manifest schema 与校验和方案

- 校验和算法：**SHA-256 via `sha2 0.10.9`**（证据见 §0），十六进制小写 64 位。
- 字段完全采用 PRD §4.4（不增不减）：`format`、`formatVersion`、`createdAt`(RFC3339 UTC)、`appVersion`、`schemaUserVersion`、`db{path,sizeBytes,sha256}`、`attachments{count,totalBytes,entries[{path,sizeBytes,sha256}]}`、`counts{...10 项}`。
- `format` 必须精确 `homeitem-backup`；`formatVersion` 为 `1..=SUPPORTED_FORMAT_VERSION`；`schemaUserVersion <= migrations::count()`（复用 `migrations.rs:239-241` 的口径）；`appVersion` 不同只产生 `warnings`（PRD Q7）。
- `counts` 映射（取自快照 DB，非活库）：`entities`→`entities`、`locations`→`entity_types WHERE is_location=1`、`tags`→`tags`、`entityFields`→`entity_fields`、`attachments`→`attachments`、`maintenance`→`maintenance_entries`、`notifiers`→`notifiers`、`users`→`users`、`groups`→`groups`、`invitations`→`group_invitations`。
- `db.path` 固定 `db/homeitem.db`（**与运行时文件名无关**；恢复时写回 `config.db_path`，因此改过 `HOMEITEM_DB_PATH` 也能恢复）。
- 导出时把 `manifest.json` 作为 tar 的**最后一个文件**，便于流式解包时先收齐内容再校验。

---

## 2. 文件清单（相对路径）

| # | 文件 | 动作 | 用途 |
|---|---|---|---|
| 1 | `crates/backend/Cargo.toml` | 改 | `rusqlite` 加 `backup` feature；新增 `sha2 = "0.10"`、`flate2 = "1.1"` 直接依赖行 |
| 2 | `crates/common/src/dto.rs` | 改 | 新增 `BackupManifest` / `EntityCounts` / `BackupPreviewOut` / `BackupRestoreOut` / `DbFileInfo` / `AttachmentChecksum` 等共享 DTO（`#[serde(rename_all = "camelCase")]`），前后端共用 |
| 3 | `crates/backend/src/error.rs` | 改 | 新增带显式 code+status 的 `AppError::Coded { status, code, message }` 变体，供 PRD §4.5 的 13 个 `BACKUP_*` 码使用；`payload()` 对其不掩码（字符串由服务端常量构造，安全） |
| 4 | `crates/backend/src/config.rs` | 改 | `Config` 增加 `max_backup_mb: u64`（env `HOMEITEM_MAX_BACKUP_MB`，默认 200），`from_env_for_test` 同步加默认值（参照 `max_upload_mb`，`config.rs:17,73,93`） |
| 5 | `crates/backend/src/db/backup.rs` | **新** | 核心：backup API 快照、tar/gzip 编解码、manifest 生成/校验、SHA-256、解包对账、SQL 原子恢复、gate 类型 |
| 6 | `crates/backend/src/db/mod.rs` | 改 | 增加 `pub mod backup;`；导出 `BackupGate` 或由 backup.rs 自持；如需 `safe_join` 复用则不改其实现 |
| 7 | `crates/backend/src/api/backup.rs` | **新** | 3 个 handler：`export` / `import_preview` / `import`，含 multipart 读取与大小上限（复用 `csvio.rs:479-498` 范式） |
| 8 | `crates/backend/src/api/mod.rs` | 改 | `pub mod backup;` |
| 9 | `crates/backend/src/router.rs` | 改 | 注册 3 条路由；`StateHoop` 注入 `BackupGate`；新增 `WriteGateHoop`（写方法 read guard + `ctrl.call_next()`）；新增 `gate()` 取值函数 |
| 10 | `crates/backend/src/api/attachments.rs` | 改 | `upload` / `delete` / `download` 取 gate read guard（保护文件系统一致性），失败返回 `BACKUP_CONFLICT` |
| 11 | `crates/frontend/src/api.rs` | 改 | 新增 `export_backup()`（复用 `export_csv` blob 下载）、`preview_backup(bytes)`、`import_backup(bytes, confirm)`（复用 `post_file`）及 `BackupPreview` / `BackupRestoreOut` 类型 |
| 12 | `crates/frontend/src/pages/settings.rs` | 改 | 「备份与恢复」区块：owner 可见、导出按钮、文件选择+预览卡片、二次确认模态、busy/error/notice 信号；成功后 `api::logout()` + 跳 `/login`（参照 `settings.rs:133-140`） |
| 13 | `crates/backend/tests/backup_restore.rs` | **新** | 集成测试：往返一致、附件 SHA-256、损坏包、非 owner、非空目标、tar slip、体积超限、令牌失效、快照一致性、离线构建说明 |
| 14 | `README.md` | 改 | 「备份与恢复」段：包内/包外内容、恢复后重新登录、妥善保管（P1-4） |
| 15 | `docs/DESIGN.md` | 改 | `:14` 的"未实现 ZIP 全量备份"改为已实现（tar.gz）；补充原子恢复与并发闸门说明 |

> 合计 15 个文件；其中 5 个新增、10 个修改。根 `Cargo.toml` **不改**（见 §1.1）。

---

## 3. 数据结构与接口

### 3.1 后端核心类型（放 `common/src/dto.rs`，前端可直接反序列化）

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupManifest {
    pub format: String,               // 必须 "homeitem-backup"
    pub format_version: u32,          // 1
    pub created_at: String,           // RFC3339 UTC
    pub app_version: String,
    pub schema_user_version: i64,
    pub db: DbFileInfo,
    pub attachments: AttachmentIndex,
    pub counts: EntityCounts,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DbFileInfo { pub path: String, pub size_bytes: u64, pub sha256: String }

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentIndex {
    pub count: usize,
    pub total_bytes: u64,
    pub entries: Vec<AttachmentChecksum>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentChecksum { pub path: String, pub size_bytes: u64, pub sha256: String }

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct EntityCounts {
    pub entities: i64, pub locations: i64, pub tags: i64, pub entity_fields: i64,
    pub attachments: i64, pub maintenance: i64, pub notifiers: i64,
    pub users: i64, pub groups: i64, pub invitations: i64,
}

/// preview 响应（在 manifest 字段之上追加 3 个判定字段）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupPreviewOut {
    pub format: String, pub format_version: u32, pub created_at: String,
    pub app_version: String, pub schema_user_version: i64, pub size_bytes: u64,
    pub counts: EntityCounts, pub compatible: bool,
    pub warnings: Vec<String>, pub checksum_verified: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupRestoreOut {
    pub restored_at: String, pub format_version: u32,
    pub counts: EntityCounts, pub tokens_revoked: bool, pub message: String,
}
```

**后端内部类型（`db/backup.rs`，不外泄）**：

```rust
#[derive(Debug, Clone, Copy)]
pub struct BackupGate(pub tokio::sync::RwLock<()>);          // try_write / try_read

#[derive(Debug, Clone)]
pub(crate) struct UnpackBudget { pub max_compressed: u64, pub max_uncompressed: u64, pub max_entries: usize }

#[derive(Debug)]
pub(crate) enum BackupError {
    BadManifest(&'static str),
    ChecksumMismatch(String),
    UnsafePath(String),
    TooLarge(u64),
    UnsupportedArchive(&'static str),
    FormatTooNew(u32),
    SchemaTooNew(i64),
    TargetNotEmpty,
    Conflict,
    Io(std::io::Error),
    Db(rusqlite::Error),
}
// impl From<BackupError> for AppError：映射到 error.rs 的 AppError::Coded（PRD §4.5 状态码）
```

**`AppError` 增补（实现细节）**：

```rust
#[derive(Debug, thiserror::Error)]
pub enum AppError {
    // ...existing variants...
    #[error("{message}")]
    Coded { status: StatusCode, code: &'static str, message: String },
}
// code() → self.code；status() → self.status；
// payload() → ApiError::new(code, message)（不掩码，message 仅由常量/数值拼装）
```

### 3.2 API 契约（与 PRD §4 对齐；仅两处细化）

| 端点 | 方法/鉴权 | 请求 | 成功响应 | 失败 |
|---|---|---|---|---|
| `/api/v1/backup/export` | GET / owner | 无 | `application/gzip` 二进制流 + `Content-Disposition: attachment; filename="homeitem-backup-<YYYYMMDD-HHMMSS>-<appVersion>.tar.gz"` | 401 / 403 / 409 `BACKUP_CONFLICT` / 500 `BACKUP_EXPORT_FAILED` |
| `/api/v1/backup/import/preview` | POST / owner | multipart `file` | `BackupPreviewOut`（§3.1） | PRD §4.2 全部错误码 |
| `/api/v1/backup/import` | POST / owner | multipart `file` + `confirm=RESTORE` | `BackupRestoreOut`（§3.1） | PRD §4.3 全部错误码 |

**细化 1**：`multipart` 解析失败统一映射 `400 INVALID_MULTIPART`（PRD 已有），缺 `confirm` 或值不等 `RESTORE` 时映射 `400 INVALID_MULTIPART` 并附中文提示；`confirm` 仅为 UX 双保险，**服务端仍以 token + 完整校验为准**（PRD §4.3）。

**细化 2**：`GET export` 的最小实现用 `ResBody::Once(Bytes)`（与 `csvio.rs:185` 完全一致），内存约为归档 2 倍；200MB 上限下可接受。`tokio-util 0.7.20` 已在 `Cargo.lock:4041`，P1-2 可无新 crate 切成 `ResBody::Stream` + `ReaderStream`。

**空库前置判定（P0-7 的精确 SQL）**——目标已完成 setup（有 1 个 owner + 2 个播种类型），不能简单查 `users=0`：

```sql
SELECT
  (SELECT COUNT(*) FROM entities) +
  (SELECT COUNT(*) FROM tags) +
  (SELECT COUNT(*) FROM attachments) +
  (SELECT COUNT(*) FROM maintenance_entries) +
  (SELECT COUNT(*) FROM notifiers) +
  (SELECT COUNT(*) FROM group_invitations) +
  MAX(0, (SELECT COUNT(*) FROM entity_types) - 2)   -- 2 = seed_defaults 的 Location/Item (taxonomy.rs:185-201)
AS user_data_rows;
-- > 0 → 409 BACKUP_TARGET_NOT_EMPTY
```

### 3.3 前端状态模型（`settings.rs` 内 `RwSignal`）

| 信号 | 类型 | 用途 |
|---|---|---|
| `backup_busy` | `RwSignal<bool>` | 导出/导入按钮禁用 + "正在生成备份…"/"正在恢复，请勿关闭页面…" |
| `backup_error` | `RwSignal<String>` | `ApiError.message`（后端已映射为中文）；展示后附"当前数据未被改动"（失败时） |
| `backup_notice` | `RwSignal<String>` | 成功提示 |
| `import_file` | `RwSignal<Option<(String, Vec<u8>)>>` | 文件名 + 字节（`<input type=file>` → `JsFuture` + `Uint8Array`） |
| `import_preview` | `RwSignal<Option<BackupPreviewOut>>` | 预览卡片；`compatible=false` 时禁用"确认恢复"按钮 |
| `confirm_checked` | `RwSignal<bool>` | 模态框勾选「我理解：恢复将替换当前所有数据，且当前登录会失效」 |
| `show_confirm` | `RwSignal<bool>` | 模态框显隐 |

普通成员通过既有 `user.get()` 的 `u.role == GroupRole::Owner` 判断（`settings.rs:173,265` 已有同款写法），整块 `Show when={owner}` 隐藏。

---

## 4. 程序调用流程

### 4.1 导出流程

```mermaid
sequenceDiagram
    actor U as Owner(浏览器)
    participant FE as settings.rs / api.rs
    participant H as api/backup.rs::export
    participant G as BackupGate
    participant C as db/backup.rs
    participant DB as SQLite(WAL)
    participant FS as uploads/ + tmp/

    U->>FE: 点击"导出备份(.tar.gz)"
    FE->>H: GET /api/v1/backup/export (Bearer)
    H->>H: require_user + require_owner (guard.rs:27 / notifiers.rs:27)
    H->>G: try_write()
    alt 有并发导入/导出
        G-->>H: WouldBlock
        H-->>FE: 409 BACKUP_CONFLICT
    else 获得写锁
        H->>C: create_backing(gate, pool, config) [spawn_blocking]
        C->>DB: Backup::new(src,dst).run_to_completion()
        DB-->>FS: tmp/.../db/homeitem.db (一致快照)
        C->>FS: 复制 upload_dir → staging/attachments/
        C->>DB: SELECT path FROM attachments (查快照库)
        C->>FS: 逐文件复算 SHA-256 与对账
        alt 缺失或校验失败
            C-->>H: BACKUP_EXPORT_FAILED
            H-->>FE: 500（不产出坏包）
        else 对账通过
            C->>C: counts_from_db + build_manifest
            C->>FS: GzEncoder + tar header → tmp/*.tar.gz
            C->>FS: 删除 staging，保留归档
            C-->>H: (archive_path, filename)
            H->>FE: 200 application/gzip + Content-Disposition
            FE->>U: blob + <a download> 触发下载
        end
    end
    H->>G: 释放写锁 + finally 删除临时归档
```

### 4.2 导入流程（含失败回滚分支）

```mermaid
sequenceDiagram
    actor U as Owner(浏览器)
    participant FE as settings.rs / api.rs
    participant H as api/backup.rs::import
    participant G as BackupGate
    participant C as db/backup.rs
    participant FS as staging/ + hold/ + uploads/
    participant DB as SQLite(main)

    U->>FE: 选文件 → 预览卡片 → 勾选确认 → "确认恢复"
    FE->>H: POST /api/v1/backup/import (multipart file + confirm=RESTORE)
    H->>H: require_user + require_owner
    H->>H: file.size() <= max_backup_mb，否则 413（解压前）
    H->>G: try_write()
    alt 并发冲突
        H-->>FE: 409 BACKUP_CONFLICT
    else 获得写锁
        H->>C: unpack_archive(Take(file), staging, budget)
        alt 路径越界/炸弹/坏 gzip
            C-->>H: UNSAFE_PATH / TOO_LARGE / UNSUPPORTED_ARCHIVE
            H->>FS: 删除 staging
            H-->>FE: 4xx（当前数据未动）
        else 解包 OK
            C->>C: parse_manifest + validate_staged(SHA-256 + integrity_check + user_version)
            alt 校验失败
                C-->>H: BAD_MANIFEST / CHECKSUM_MISMATCH / FORMAT_TOO_NEW / SCHEMA_TOO_NEW
                H->>FS: 删除 staging
                H-->>FE: 422（当前数据未动）
            else 校验 OK
                C->>DB: 空库前置检查 (user_data_rows)
                alt 非空
                    C-->>H: TARGET_NOT_EMPTY
                    H-->>FE: 409（当前数据未动）
                else 空库
                    C->>FS: rename(uploads → hold/uploads)
                    C->>FS: rename(staging/uploads → uploads)
                    alt uploads 替换失败
                        C->>FS: rename(hold/uploads → uploads) [回滚]
                        C-->>H: RESTORE_FAILED
                        H-->>FE: 500（当前数据未动）
                    else uploads 替换 OK
                        C->>DB: ATTACH staging/db AS restore; BEGIN IMMEDIATE
                        C->>DB: DELETE ×14 表 → INSERT..SELECT ×14 表
                        C->>DB: UPDATE users SET token_version+1; PRAGMA user_version=N
                        alt SQL 任一步失败
                            DB-->>C: Tx drop → 自动 rollback
                            C->>FS: rename(hold/uploads → uploads) [回滚]
                            C->>FS: 删除 staging/hold
                            C-->>H: RESTORE_FAILED
                            H-->>FE: 500（当前数据未动）
                        else COMMIT OK
                            C->>FS: 删除 staging/hold
                            C-->>H: RestoreOutcome{tokensRevoked:true}
                            H-->>FE: 200 BackupRestoreOut
                            FE->>U: 清 token → /login "请用原密码重新登录"
                        end
                    end
                end
            end
        end
    end
    H->>G: 释放写锁
```

---

## 5. 任务列表（按依赖顺序；P0 必做 / P1 可延后）

> 受"总任务数 ≤5"约束，按功能层次分组；每项列出的文件即验收时要检查的全部文件。

### T01 — 依赖、共享契约与错误码（P0）

- **涉及文件**：`crates/backend/Cargo.toml`、`crates/common/src/dto.rs`、`crates/backend/src/error.rs`、`crates/backend/src/config.rs`
- **依赖**：无（起点）
- **内容**：
  1. `Cargo.toml`：`rusqlite` 加 `backup`；新增 `sha2 = "0.10"`、`flate2 = "1.1"`（证据 §0/§1.1）。
  2. `dto.rs`：按 §3.1 新增 6 个 DTO，全部 `rename_all = "camelCase"`。
  3. `error.rs`：新增 `AppError::Coded{status, code, message}`，`code()`/`status()`/`payload()` 三处补齐；**不得**改变现有 `Internal` 掩码行为（`error.rs:65-72` 与测试 `error.rs:97-103`）。
  4. `config.rs`：加 `max_backup_mb`（env `HOMEITEM_MAX_BACKUP_MB` 默认 200）及 `from_env_for_test` 默认值。
- **验收点**：`cargo check --offline -p backend` 通过；单测断言 `AppError::Coded{code:"BACKUP_TOO_LARGE",...}.code() == "BACKUP_TOO_LARGE"` 且 `status()==413`；DTO 序列化后 key 为 camelCase；`cargo tree -p backend -i sha2` 显示 0.10.9 为直接依赖。

### T02 — 备份核心引擎（P0）

- **涉及文件**：`crates/backend/src/db/backup.rs`（新）、`crates/backend/src/db/mod.rs`
- **依赖**：T01
- **内容**：按 §1.3–§1.6 实现 `BackupGate`、snapshot、tar/gzip 编解码、manifest、SHA-256、解包校验、`counts_from_db`、SQL 原子恢复；`db/mod.rs` 加 `pub mod backup;`。
- **验收点**：
  - 单测：tap `(name,size)` 手写 tar header 的 checksum 可被独立解析；512 对齐 + 1024 结尾块正确；自己打包再解包字节相等。
  - 单测：`unpack_archive` 对 `../escape`、`/abs/path`、`C:\x`、重复路径、超预算分别返回对应 `BackupError`，且 staging 外无文件写入。
  - 单测：对 14 张表做一次 `DELETE+INSERT..SELECT` 往返（内存库 + ATTACH 临时文件），逐表行数与 `user_version` 一致，`token_version` +1。
  - 无 `zip`/`hex` crate 出现在 `Cargo.toml`。

### T03 — HTTP API、路由与并发闸门（P0）

- **涉及文件**：`crates/backend/src/api/backup.rs`（新）、`crates/backend/src/api/mod.rs`、`crates/backend/src/router.rs`、`crates/backend/src/api/attachments.rs`
- **依赖**：T01、T02
- **内容**：3 个 handler（owner 校验、`form_data()` 读取、大小上限、调 core）；路由注册；`StateHoop` 注入 gate；`WriteGateHoop`（写方法 read guard + `ctrl.call_next()`）；附件三处取 read guard。
- **验收点**：`GET /backup/export` 返回正确 Content-Disposition 且 gzip 魔数 `1f 8b`；非 owner 三端点均 403 `OWNER_REQUIRED`（复用 `notifiers.rs:27` 形态）；缺 `file` → 400 `INVALID_MULTIPART`；超限 → 413 且未解包；并发两个导入第二个 409 `BACKUP_CONFLICT`；`api_not_found` 未被 SPA fallback 吞掉（`router.rs:246-255` 保持不变）。

### T04 — 前端入口（P0）

- **涉及文件**：`crates/frontend/src/api.rs`、`crates/frontend/src/pages/settings.rs`
- **依赖**：T01（DTO 已在 common）
- **内容**：3 个 API 函数（复用 `post_file` / `export_csv` 范式）+ 设置页区块与状态信号（§3.3）；owner 才渲染；二次确认；成功后跳登录。
- **验收点**：`cargo check --target wasm32-unknown-unknown -p frontend` 通过；普通成员看不到区块；`compatible=false` 时确认按钮 disabled；失败提示含"当前数据未被改动"；成功调用 `token::clear()` 并跳转 `/login`（对齐 `settings.rs:133-140`）。

### T05 — 回归测试与文档（P0 测试 / P1 文档）

- **涉及文件**：`crates/backend/tests/backup_restore.rs`（新）、`README.md`、`docs/DESIGN.md`
- **依赖**：T02、T03
- **内容**：覆盖 PRD §7 的 AC1–AC10 中可自动化项；README 增补「备份与恢复」段；DESIGN `:14` 更新为已实现。
- **验收点**：`cargo test --offline -p backend` 全绿；往返后逐表比对、附件 SHA-256 相等；篡改 manifest / 截断 gzip / `formatVersion=99` / 缺 manifest / tar slip / 非空目标 / 超限 7 类均返回预期码且原库不变；非 owner 无临时残留；恢复后旧令牌 `GET /user` → 401；文档不含"密码也能恢复"的误导表述。

### 依赖图

```mermaid
graph LR
  T01[T01 依赖/契约/错误码 P0] --> T02[T02 核心引擎 P0]
  T01 --> T03[T03 API/路由/闸门 P0]
  T01 --> T04[T04 前端入口 P0]
  T02 --> T03
  T02 --> T05[T05 测试与文档 P0/P1]
  T03 --> T05
  T04 --> T05
```

### 建议实现顺序

`T01 → T02 → T03 → T04 → T05`。T04 可在 T02 完成后与 T03 并行（只依赖 common DTO）。不做后台任务/进度条/加密/增量/合并导入。

---

## 6. 共享约定

1. **命名**：后端 Rust `snake_case`，线协议/JSON 一律 `camelCase`（`#[serde(rename_all = "camelCase")]`），与既有 DTO 一致；归档内路径固定小写 `/` 分隔。
2. **错误码**：全部通过 `AppError::Coded` 输出，code 字符串与 PRD §4.5 逐字一致；`BACKUP_*_FAILED` 必须在返回前 `tracing::error!(error = %e, op = "backup.export"|"backup.restore", ...)`（A5），客户端只收中文短句。
3. **临时文件**：
   - 导出：`{db_path.parent()}/.backup-tmp/export-<uuid>.tar.gz` + 同目录 staging；
   - 导入：`{db_path.parent()}/.backup-tmp/import-<uuid>/{db,attachments,manifest.json}`；
   - 回滚保留：`{db_path.parent()}/.backup-tmp/hold-<uuid>/`；
   - 全部 `Drop`/`finally` 清理；进程启动时可选择性清理超 24h 的遗留目录（P1，本期不做）。
4. **日志埋点**：`api/backup.rs` 各 handler 入口一行 `tracing::info!(op, user_id, bytes, result)`；`db/backup.rs` 的 `snapshot_db` 完成、`unpack_archive` 校验通过、SQL 恢复 COMMIT 三处各一行；**不记录** JWT secret、密码哈希、SMTP URL。
5. **鉴权**：三个端点统一 `require_user(req, config)` + 本地 `require_owner(&auth)`；`accept` 字段 `RESTORE` 不替代鉴权。
6. **大小**：压缩输入 `max_backup_mb`（默认 200，env 可配）；解压预算 `2 * max_backup_mb`；条目上限 10000。
7. **平台兼容**：tar 名恒为 `/`；解包逐段 `push` + canonicalize 校验；rename 同盘优先，跨盘回退 copy 并告警；Windows rename 前 3 次 50ms 退避。
8. **测试夹具**：沿用 PRD §7 的数据集描述（20+ 物品 / 3 层位置 / 10+ 标签 / 4 类自定义字段 / 5+ 附件含中文名与 >1MB / 8 保养 / 2 通知器 / 3 用户 1 组 / 1 邀请），固化为 SQL 种子脚本随测试文件提交。

---

## 7. 待明确事项（含建议默认值）

| # | 问题 | 建议默认值 | 影响 / 若否决 |
|---|---|---|---|
| Q1 | JWT secret 是否备份？ | **不备份**（PRD 同）。`config.rs:103-126` 文件形态天然排除；恢复后 `UPDATE users SET token_version+1` 双保险 | 若要求备份，AC8 失效且备份包泄露=可伪造令牌，需重做 §6 |
| Q2 | 恢复模式 | **仅空库 + 整库覆盖**（PRD P0-7）；空库判定见 §3.2 的 7 项 SQL | 支持覆盖非空/合并需额外 UUID/组 ID 冲突语义，超出 A2 工期 |
| Q3 | 归档格式 | **tar.gz**（PRD Q4），零新 crate、离线可构建 | 改 zip 需联网拉 crate，破坏 AC10 |
| Q4 | 导出是否短暂阻塞写 | **是**（§1.3 的 gate；与 PRD §4.1 "不阻塞写"有偏差）。家庭规模 < 数秒，换得 DB↔附件一致 | 若坚持完全不阻塞，改为"导出失败重试 + 对账失败报 500"，并在 UI 提示并发上传期可能需重试 |
| Q5 | `HOMEITEM_MAX_BACKUP_MB` | **200**（PRD Q5）；解压预算 2× | 过小则照片多的家庭无法恢复 |
| Q6 | 导入期间是否拒写 | gate 写锁期间阻塞附件上传/下载与所有写方法（读不受影响）；前端文案"正在恢复，请勿关闭页面" | 若需完全无人写入，部署层单容器已基本保证 |
| Q7 | `appVersion` 不同 | **只警告不拒绝**；`schemaUserVersion` 为硬门禁（PRD Q7） | — |
| Q8 | DB 替换方式 | 采用 **ATTACH + 单事务 SQL**，而非 rename DB 文件（§1.4）；理由：r2d2 池持有旧 inode，rename 会导致恢复后仍读旧库 | 若坚持 rename，须把 `Pool` 包 `Arc<RwLock>` 并改所有 handler，超出最小范围 |
| Q9 | `reviews/v3-strategy-review.md` 缺失 | 本设计只依据 PRD 转述；若主理人能提供原文，我再核对 A2/F1 细节 | 不影响当前任务分解 |

---

## 附：给工程师的三条"别踩坑"

1. **一定要在 `Cargo.toml` 显式加 `sha2` 和 `flate2` 两行**——lock 里有 ≠ 代码里能 `use`，这是本设计最容易漏的一步（§1.1）。
2. **不要 rename DB 文件**——用 ATTACH + 事务，否则 r2d2 池会继续读旧库（§1.4 / Q8）。
3. **不要信任 preview 的结论**——`import` 必须独立重跑完整校验；preview 不落任何服务端状态（PRD P0-5）。
