# homeitem

> 中文优先的家庭物品管理系统（Home Inventory）。单容器部署、纯 Rust 实现。

> 版本变更与升级注意事项见 [CHANGELOG.md](CHANGELOG.md)。

基于开源项目 [HomeBox](https://github.com/sysadminsmedia/homebox) 的功能设计，使用 Rust 技术栈重写实现。上游使用 Go + Vue + SQLite，本项目使用：

- **后端**：[Salvo](https://salvo.rs) 1.2（HTTP 框架）+ rusqlite（SQLite, bundled）+ r2d2 连接池 + Argon2id 密码哈希 + JWT（双令牌：API 令牌 / 媒体令牌）
- **前端**：[Leptos](https://leptos.dev) 0.8 CSR（WASM）+ Trunk 构建，界面默认中文
- **架构**：Cargo workspace（crates/common 共享 DTO / crates/backend / crates/frontend），前后端分离，后端同时托管前端静态产物，单容器部署
- **阻塞 IO**：所有 SQLite 操作经 tokio::spawn_blocking 封装，不阻塞异步运行时

## 上游来源与协议

- 功能设计与数据模型参考上游 [sysadminsmedia/homebox](https://github.com/sysadminsmedia/homebox)（物品/位置共用实体表、位置就近解析逻辑等均沿用上游行为）
- 上游协议为 **AGPL-3.0**，本项目遵循同一协议发布（见 LICENSE）
- 本项目代码为原创实现，未复制上游源码

## 功能

### 物品管理
- 物品与位置管理（共享实体表，树形位置视图，面包屑，位置就近解析）
- 物品新建 / 编辑 / 详情 / 删除 / 复制 / 归档，完整前端操作界面
- 自定义物品类型（entity types，含 CRUD 界面）
- 标签（含嵌套父子标签，含 CRUD 界面）
- 自定义字段：物品表单内可增删改，支持 `text` / `number` / `boolean` / `time` 四种类型
- 附件上传（multipart），照片自动设为主图，画廊展示与删除，媒体链接支持 7 天媒体令牌；上传按扩展名做 MIME 白名单校验，下载固定安全 MIME 并强制 `nosniff`
- 保养/维护记录（scheduled / completed，含独立管理页面）
- 搜索与筛选：多关键词 AND 全文搜索（名称/序列号/备注/标签名/自定义字段值），标签（含子标签展开）、类型、位置（按有效位置，含继承）、仅带照片、低库存、排序分页。字段值精确过滤（`fields` 参数）尚未实现，仍为契约预留
- **CSV / TSV 导入导出**（与上游 HomeBox **代码口径**的 `HB.*` 列格式对齐，另兼容其文档口径的历史列名）：
  - 导出：一键下载全部物品，含 `HB.import_ref`、`HB.location`、`HB.tags`、`HB.archived`、`HB.parent_import_ref` 与 `HB.field.*` 自定义字段；位置导出为完整层级路径，日期写 canonical `HB.purchase_date` / `HB.sold_date`，字段类型另以 `HB.type.<名称>` 提示列保留（`number` / `boolean` / `time`；该前缀不以 `HB.field` 开头，不会在上游生成垃圾字段）
  - 导入：自动识别 CSV/TSV 分隔符与 UTF-8 BOM（导出也带 BOM），支持预览、按 `HB.import_ref` 去重更新（upsert）、`HB.location` 嵌套路径（如 `Home / Office / Desk`）自动建层级、标签自动创建、`HB.archived` 归档状态与 `HB.parent_import_ref` 物品父子关系（全表导入后两阶段回填）；未识别列会给出「已忽略未知列」警告；文本列以 `'` 前缀防公式注入并在导入时还原
  - 接口：`GET /entities/export`、`POST /entities/import`、`POST /entities/import/preview`

### 提醒与统计
- 到期提醒：保修到期 / 自定义提醒 / 保养计划 / 库存不足（低库存阈值），聚合页展示
- 通知器管理（CRUD + 测试发送）：仅 owner 可管理；SMTP 邮件推送，后台定时扫描，按 (通知器, 物品, 日期) 原子占位去重。Webhook 通知器未实现，创建/更新会返回 400（界面不提供该选项）
- 统计：物品总数 / 资产总值 / 按位置汇总 / 按标签汇总 / 采购时间线图表

### 账号与协作
- 账号密码登录（Argon2id，支持用户名或邮箱），保持登录 30 天，邀请码注册页
- 密码修改后自动撤销所有旧令牌（token version 机制）
- 多租户组：组内成员角色（user / owner），成员管理、邀请令牌、组设置界面

### 暂未实现的上游能力

API Key、物品/标签模板、标签打印、二维码/AR、密码重置、ZIP 格式备份（本期提供 tar.gz，见下）、外部 URL 附件、搜索 Facet、Webhook 通知器。邀请令牌支持绑定邮箱（注册邮箱必须匹配）；JWT 存于 localStorage，媒体令牌有效期 7 天。

## 备份与恢复（tar.gz）

设置页（仅 owner 可见）提供「导出完整备份」和「从备份恢复」。导出用 SQLite online backup 取得 WAL 一致快照，连同 `uploads/` 与 `manifest.json` 打成单个 `.tar.gz`；恢复前可预览摘要与校验状态，执行时要求目标为**空账本**，任一步失败自动回滚。

- **包内含**：全部 14 张业务表（含用户、组角色、邀请、通知日志）、`uploads/` 全部附件字节、逐文件 SHA-256 清单。
- **包外不含**：JWT 签名密钥 `data/.jwt_secret`、SMTP 密码等环境变量。因此**恢复后必须用原账号密码重新登录**，旧令牌立即失效；不要误以为密码也随包恢复。
- **格式**：自写 USTAR header + gzip，归档内固定 `manifest.json`（最后一条）、`db/homeitem.db`、`attachments/{entity_id}/{uuid}{ext}`。不需要手工解压，直接在本应用内导入；本包**不加密**，含全部数据，请存放在可信位置。
- **大小与并发**：上传上限由 `HOMEITEM_MAX_BACKUP_MB` 控制（默认 200MB，解压预算 2×）；导出/导入期间短暂阻塞写请求**与备份预览**（冲突返回 409），其余读请求仍可用。家庭规模停顿通常小于数秒。
- **升级/迁移前**：请先在设置页导出一份备份再操作；数据库迁移 004 不可逆。恢复不替换 DB 文件，而是在单事务内逐表覆盖，因此连接池持有的连接也会立即看到新数据。

## CSV 导入格式

列名与上游 HomeBox **代码**口径一致（`HB.` 前缀，大小写敏感，顺序任意，除 `HB.name` 外均可省略），并兼容上游文档口径的历史列名。支持 CSV（逗号）与 TSV（制表符），扩展名不影响识别。

> **格式变更提示**：CSV 导出格式有破坏性变更——类型提示列改为 `HB.type.<名称>`（旧 `HB.field.<名>#type` 不再写出）、日期列改为 canonical 的 `HB.purchase_date` / `HB.sold_date`，并新增 `HB.archived` / `HB.parent_import_ref` 列。**旧格式 CSV 仍可导入**。数据库迁移 004 不可逆，**升级前请备份数据库**，建议先在测试库验证。详见 [CHANGELOG.md](CHANGELOG.md)。

| 列 | 说明 |
|---|---|
| `HB.import_ref` | 去重键（≤100 字符）。已存在则**更新**该物品，否则新建。强烈建议填写 |
| `HB.name` | 物品名称（必填，缺失行会跳过） |
| `HB.location` | 位置路径，支持 `Home / Office / Desk` 嵌套自动创建 |
| `HB.tags` / `HB.labels` | 标签，**分号**分隔（上游代码口径，如 `家电; 备用`），可引用已有或新建；标签名本身可含逗号或 `/` |
| `HB.label` | 历史列名（上游文档口径），**逗号**分隔，仅为兼容旧文件保留 |
| `HB.field.名称` | 自定义字段，如 `HB.field.Serial Number`；字段名本身可含 `#type` |
| `HB.type.名称` | 字段类型提示：`text`（默认）/ `number` / `boolean` / `time`；由本项目导出器生成。旧 `HB.field.名称#type` 仍可读取，但不再写出 |
| `HB.quantity` / `HB.min_quantity` | 数量 / 最低库存（数字） |
| `HB.purchase_price` / `HB.purchase_date` | 购价 / 购买日期；旧列名 `HB.purchase_time` 仍接受 |
| `HB.archived` | 归档状态：`true/false`、`yes/no`、`1/0`。列缺失时更新保留原值，显式给出则覆盖 |
| `HB.parent_import_ref` | 父物品的 `HB.import_ref`，表达物品→物品层级；全表导入后两阶段回填，未命中会给出警告 |
| `HB.serial_number` / `HB.model_number` / `HB.manufacturer` | 序列号 / 型号 / 厂商 |
| `HB.description` / `HB.notes` | 描述 / 备注 |
| `HB.insured` / `HB.lifetime_warranty` | 布尔：`true/false`、`yes/no`、`1/0`（大小写不敏感） |
| `HB.warranty_expires` / `HB.warranty_details` | 保修到期 / 保修详情 |
| `HB.sold_to` / `HB.sold_price` / `HB.sold_date` / `HB.sold_notes` | 售出信息；旧列名 `HB.sold_time` 仍接受 |

**注意**：导入导出不含附件，附件需在导入后单独上传。位置路径用 `/` 分隔。日期接受 `YYYY-MM-DD`、`MM/DD/YYYY`、`YYYY/MM/DD` 与 RFC3339 四种格式（与上游 `types.DateFromString` 一致）。**缺列 = 保留数据库原值；列出现但为空 = 清空**（位置 / 标签 / 字段 / 归档）。文本列以 `'` 前缀防公式注入，导入时对称还原；未识别列会给出「已忽略未知列」警告。

## 开发

依赖：Rust 1.99+（salvo 1.2 / rusqlite 0.42 等依赖要求 rustc ≥1.95；含 wasm32-unknown-unknown target）、[Trunk](https://trunkrs.dev) 0.22+

```bash
# 克隆后直接运行后端（dev 模式前端产物用占位页）
cargo run -p backend
# 或先构建前端再托管真实界面
cd crates/frontend
trunk serve              # 前端热重载开发（:3000）
trunk build --release    # 产物输出 crates/frontend/dist
cd ../..
cargo run -p backend     # :7745，自动托管 dist

# 测试
cargo test --workspace
```

### 环境变量

| 变量 | 默认值 | 说明 |
| --- | --- | --- |
| HOMEITEM_LISTEN_ADDR | 0.0.0.0:7745 | 监听地址 |
| HOMEITEM_DB_PATH | ./data/homeitem.db | SQLite 路径 |
| HOMEITEM_UPLOAD_DIR | ./data/uploads | 附件目录 |
| HOMEITEM_JWT_SECRET | 自动生成 | JWT 密钥（缺省持久化到 data/.jwt_secret） |
| HOMEITEM_ALLOW_REGISTRATION | false | 是否允许无邀请注册 |
| HOMEITEM_DEV_CORS | false | 开发用放行所有 CORS |
| HOMEITEM_MAX_UPLOAD_MB | 25 | 单附件上限（MB） |
| HOMEITEM_SMTP_URL | 空 | 如 smtp://user:pass@mail.example.com:587 |
| HOMEITEM_MAIL_FROM | homeitem@localhost | 发件人 |
| HOMEITEM_PUBLIC_BASE_URL | http://localhost:7745 | 邮件里的站点链接 |
| HOMEITEM_REMINDER_INTERVAL_MIN | 60 | 提醒扫描间隔（分钟） |

首次访问 http://localhost:7745/setup 初始化管理员账号。

## Docker 部署

```bash
# 先在本地构建前端产物（Dockerfile 使用预构建 dist，不在容器内编译 wasm）
cd crates/frontend && trunk build --release && cd ../..
docker compose up -d --build
# 访问 http://localhost:7745
```

前端产物由 `trunk build --release` 生成到 `crates/frontend/dist/`，随构建上下文 COPY 进镜像；这样做是为了避开容器内 trunk 与 rustc 版本的兼容问题（trunk 0.22 要求 rustc ≥1.96）。后端构建用 `rust:1.99-slim`，需要联网拉 crate 及 apt 安装 `pkg-config`/`libssl-dev`（openssl-sys 编译所需）。

数据卷挂载 ./data（SQLite 数据库 + 上传文件），**宿主机需保证该目录对 uid 10001 可写**（`chown -R 10001:999 ./data`），否则容器无法创建数据库。在 docker-compose.yml 中配置 SMTP 环境变量即可启用邮件推送。

> 部署实测（dbcheck / 2026-12-17）：`rust:1.99-slim` 首次拉取较慢；health 与 status 端点返回 200，4 个数据库迁移正常应用。

## 项目结构

```
crates/
  common/      # 前后端共享 DTO、查询参数、错误码（serde camelCase 线协议）
  backend/     # Salvo API 服务器：db(SQLite+迁移) / auth / api / 静态托管 / 后台提醒
  frontend/    # Leptos CSR：登录/初始化/仪表盘/物品/位置/提醒/设置
Dockerfile     # 2 阶段：cargo 构建后端（嵌入预构建前端 dist）→ debian-slim 非 root
docker-compose.yml
```

## API 概览

前缀 /api/v1，JSON 线协议 camelCase。未匹配的 API 路径返回 JSON 404（不会被 SPA 兜底成 HTML）。完整清单见 docs/DESIGN.md。

- GET /health  GET /status
- POST /setup  POST /login  POST /register
- GET|PUT /user  PUT /user/password
- GET|PUT /group  GET /group/members  DELETE /group/members/{id}  PATCH /group/members/{id}/role
- GET|POST /group/invitations  DELETE /group/invitations/{id}
- GET|POST /entities  GET|PUT|PATCH|DELETE /entities/{id}  POST /entities/{id}/duplicate  GET /entities/{id}/path
- GET /entities/export  POST /entities/import  POST /entities/import/preview
- GET|POST /entities/{id}/attachments  GET|DELETE /entities/{id}/attachments/{aid}
- GET|POST /entities/{id}/maintenance  PUT|DELETE /entities/{id}/maintenance/{mid}
- GET /locations/tree
- GET|POST /entity-types  PUT|DELETE /entity-types/{id}
- GET /tags  GET /tags/tree  POST /tags  PUT|DELETE /tags/{id}
- GET|POST /notifiers  PUT|DELETE /notifiers/{id}  POST /notifiers/{id}/test
- GET /reminders  GET /statistics  GET /statistics/by-location  GET /statistics/by-tag  GET /statistics/value-over-time
