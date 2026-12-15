//! 备份恢复 AC1–AC10 可自动化项的集成测试。
//!
//! 直接调用与 HTTP handler 相同的核心函数，避免测试依赖端口/浏览器；
//! owner 判定与闸门冲突分别用 `require_owner` / `try_write` 覆盖。

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::Arc;

mod http_helpers;

use backend::api::backup::require_owner;
use backend::auth::jwt::{issue_with_role, AuthUser};
use backend::config::Config;
use backend::db::backup::{
    create_backup, pack_archive, preview_backup, restore_backup, sha256_file, try_write,
    unpack_archive, BackupGate, UnpackBudget,
};
use backend::db::{self, Pool};
use backend::router::router_with_gate;
use common::dto::BackupManifest;
use common::{GroupRole, TokenScope};
use flate2::{write::GzEncoder, Compression};
use rusqlite::Connection;
use salvo::http::StatusCode;
use salvo::test::{ResponseExt, TestClient};
use salvo::Service;
use tokio::sync::RwLockWriteGuard;

const ATTACH_BYTES: &[u8] = "homeitem backup attachment bytes - 照片.jpg".as_bytes();

fn test_config(dir: &Path) -> Config {
    Config {
        listen_addr: "127.0.0.1:0".into(),
        db_path: dir.join("data/homeitem.db"),
        upload_dir: dir.join("data/uploads"),
        jwt_secret: "test-secret".into(),
        allow_registration: false,
        cors_origins: Vec::new(),
        dev_cors: false,
        max_upload_mb: 25,
        max_backup_mb: 25,
        static_dir: None,
        smtp_url: None,
        mail_from: "homeitem@localhost".into(),
        reminder_interval_min: 60,
        public_base_url: "http://localhost:7745".into(),
    }
}

fn init_db(config: &Config) -> Pool {
    let pool = db::init(config).unwrap();
    db::init_upload_dir(config).unwrap();
    pool
}

/// 覆盖 PRD §7 验收数据集的 14 表种子（含中文文件名附件与父子关系）。
fn seed_data(config: &Config, pool: &Pool) {
    let conn = pool.get().unwrap();
    conn.execute_batch(
        "INSERT INTO app_settings(key,value) VALUES('currency','CNY');
         INSERT INTO groups(id,name,currency,created_at,updated_at)
           VALUES('g1','测试家庭','CNY','2026-01-01T00:00:00Z','2026-01-01T00:00:00Z');
         INSERT INTO users(id,name,email,password_hash,is_superuser,activated_on,created_at,updated_at,token_version)
           VALUES('u1','管理员','owner@example.com','hash',1,'2026-01-01T00:00:00Z','2026-01-01T00:00:00Z','2026-01-01T00:00:00Z',0);
         INSERT INTO user_groups(user_id,group_id,role) VALUES('u1','g1','owner');
         INSERT INTO group_invitations(id,group_id,token,role,email,created_at,expires_at)
           VALUES('i1','g1','invite-token','user','m@example.com','2026-01-01T00:00:00Z',NULL);
         INSERT INTO entity_types(id,group_id,name,description,icon,is_location,created_at,updated_at)
           VALUES
             ('t1','g1','电器','','',0,'2026-01-01T00:00:00Z','2026-01-01T00:00:00Z'),
             ('t2','g1','位置','','',1,'2026-01-01T00:00:00Z','2026-01-01T00:00:00Z');
         INSERT INTO entities(id,group_id,name,entity_type_id,parent_id,location_id,import_ref,archived,created_at,updated_at)
           VALUES
             ('room','g1','客厅','t2',NULL,NULL,'room',0,'2026-01-01T00:00:00Z','2026-01-01T00:00:00Z'),
             ('e1','g1','电视','t1',NULL,'room','e1',0,'2026-01-01T00:00:00Z','2026-01-01T00:00:00Z'),
             ('e2','g1','电视配件','t1','e1','room','e2',1,'2026-01-01T00:00:00Z','2026-01-01T00:00:00Z');
         INSERT INTO tags(id,group_id,name,parent_id,created_at,updated_at)
           VALUES
             ('tag1','g1','贵重',NULL,'2026-01-01T00:00:00Z','2026-01-01T00:00:00Z'),
             ('tag2','g1','客厅','tag1','2026-01-01T00:00:00Z','2026-01-01T00:00:00Z');
         INSERT INTO entity_tags(entity_id,tag_id) VALUES('e1','tag1'),('e1','tag2');
         INSERT INTO entity_fields(id,entity_id,name,type,text_value,number_value,boolean_value,time_value)
           VALUES
             ('f1','e1','备注','text','重要',0,0,''),
             ('f2','e1','价格','number','',2999.5,0,''),
             ('f3','e1','在保','boolean','',0,1,''),
             ('f4','e1','购买日','time','',0,0,'2026-02-03T10:00');
         INSERT INTO attachments(id,entity_id,type,file_name,path,mime_type,size_bytes,primary_photo,created_at,updated_at)
           VALUES('a1','e1','photo','照片.jpg','e1/a1.jpg','image/jpeg',60,1,'2026-01-01T00:00:00Z','2026-01-01T00:00:00Z');
         INSERT INTO maintenance_entries(id,entity_id,name,description,cost,completed_date,scheduled_date,created_at,updated_at)
           VALUES('m1','e1','保养','首次',100,'2026-03-01',NULL,'2026-01-01T00:00:00Z','2026-01-01T00:00:00Z');
         INSERT INTO notifiers(id,group_id,name,kind,target,kinds,created_at,updated_at)
           VALUES('n1','g1','邮箱','email','a@example.com','warranty,reminder','2026-01-01T00:00:00Z','2026-01-01T00:00:00Z');
         INSERT INTO notification_log(id,notifier_id,dedupe_key,sent_at)
           VALUES('log1','n1','dedupe-1','2026-01-01T00:00:00Z');",
    )
    .unwrap();
    let dir = config.upload_dir.join("e1");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("a1.jpg"), ATTACH_BYTES).unwrap();
}

/// 清空用户业务数据，但保留 setup 播种的 owner + 两个 entity_type。
fn clear_user_data(config: &Config, pool: &Pool) {
    let conn = pool.get().unwrap();
    conn.execute_batch(
        "DELETE FROM app_settings;
         DELETE FROM notification_log; DELETE FROM notifiers; DELETE FROM maintenance_entries;
         DELETE FROM attachments; DELETE FROM entity_fields; DELETE FROM entity_tags;
         DELETE FROM tags; DELETE FROM entities; DELETE FROM group_invitations;
         DELETE FROM entity_types WHERE id NOT IN ('t1','t2');
         UPDATE users SET token_version = 0;",
    )
    .unwrap();
    let _ = fs::remove_dir_all(&config.upload_dir);
    fs::create_dir_all(&config.upload_dir).unwrap();
}

fn entity_signature(conn: &Connection) -> String {
    conn.query_row(
        "SELECT group_concat(id || ':' || name || ':' || COALESCE(parent_id,'') || ':' || COALESCE(location_id,''), '|')
           FROM (SELECT id, name, parent_id, location_id FROM entities ORDER BY id)",
        [],
        |r| r.get::<_, Option<String>>(0),
    )
    .unwrap()
    .unwrap_or_default()
}

fn count(conn: &Connection, table: &str) -> i64 {
    conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}

async fn export_archive(config: &Config, pool: &Pool, gate: &BackupGate, dest: &Path) -> Vec<u8> {
    let (temp, filename) = create_backup(gate, pool, config).await.unwrap();
    assert!(filename.starts_with("homeitem-backup-"));
    assert!(filename.ends_with(".tar.gz"));
    let bytes = fs::read(&temp).unwrap();
    let _ = fs::remove_file(&temp);
    fs::write(dest, &bytes).unwrap();
    bytes
}

fn budget() -> UnpackBudget {
    UnpackBudget {
        max_compressed: 25 * 1024 * 1024,
        max_uncompressed: 50 * 1024 * 1024,
        max_entries: 10_000,
    }
}

fn stage_from_archive(archive: &Path, staging: &Path) -> BackupManifest {
    unpack_archive(File::open(archive).unwrap(), staging, budget()).unwrap();
    let bytes = fs::read(staging.join("manifest.json")).unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

fn repack(staging: &Path, manifest: &BackupManifest, dest: &Path) {
    let mut file = File::create(dest).unwrap();
    pack_archive(&mut file, staging, manifest).unwrap();
}

/// AC1/AC2/AC8/AC9：导出 → 清空 → 导入，逐表、附件、令牌版本号一致。
#[tokio::test]
async fn roundtrip_export_clear_import_preserves_data_and_attachments() {
    let dir = tempfile::tempdir().unwrap();
    let config = test_config(dir.path());
    let pool = init_db(&config);
    seed_data(&config, &pool);
    let gate = BackupGate::new();
    let archive = dir.path().join("backup.tar.gz");
    let bytes = export_archive(&config, &pool, &gate, &archive).await;
    assert_eq!(&bytes[..2], &[0x1f, 0x8b], "应为 gzip 归档");

    let preview = preview_backup(&config, &archive).await.unwrap();
    assert!(preview.compatible);
    assert!(preview.checksum_verified);
    assert_eq!(preview.counts.entities, 3);
    assert_eq!(preview.counts.attachments, 1);

    clear_user_data(&config, &pool);
    {
        let conn = pool.get().unwrap();
        assert_eq!(count(&conn, "entities"), 0);
        assert_eq!(
            conn.query_row("SELECT token_version FROM users WHERE id='u1'", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
    // 模拟空库中的陈旧文件，验证恢复时 uploads 被换入。
    let stale = config.upload_dir.join("e1/a1.jpg");
    fs::create_dir_all(stale.parent().unwrap()).unwrap();
    fs::write(&stale, b"stale").unwrap();

    let outcome = restore_backup(&gate, &pool, &config, &archive).await.unwrap();
    assert!(outcome.tokens_revoked);
    assert_eq!(outcome.counts.entities, 3);

    let conn = pool.get().unwrap();
    assert_eq!(entity_signature(&conn), "e1:电视::room|e2:电视配件:e1:room|room:客厅::");
    assert_eq!(count(&conn, "entity_fields"), 4);
    assert_eq!(count(&conn, "entity_tags"), 2);
    assert_eq!(count(&conn, "notification_log"), 1);
    let tv: i64 = conn
        .query_row("SELECT token_version FROM users WHERE id='u1'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(tv, 1, "恢复后旧令牌必须失效");
    let integrity: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0)).unwrap();
    assert_eq!(integrity, "ok");
    drop(conn);

    assert_eq!(fs::read(config.upload_dir.join("e1/a1.jpg")).unwrap(), ATTACH_BYTES);
}

/// AC3/AC5：篡改校验和、未来格式版本、截断 gzip、缺 manifest 均被拒绝且不改数据。
#[tokio::test]
async fn corrupt_archives_are_rejected_without_touching_live_data() {
    let dir = tempfile::tempdir().unwrap();
    let config = test_config(dir.path());
    let pool = init_db(&config);
    seed_data(&config, &pool);
    let gate = BackupGate::new();
    let archive = dir.path().join("valid.tar.gz");
    export_archive(&config, &pool, &gate, &archive).await;

    let staging = dir.path().join("staging");
    let manifest = stage_from_archive(&archive, &staging);
    let signature_before = entity_signature(&pool.get().unwrap());

    // 1) 篡改 DB SHA-256
    let mut bad = manifest.clone();
    bad.db.sha256 = "0".repeat(64);
    fs::write(staging.join("manifest.json"), serde_json::to_vec_pretty(&bad).unwrap()).unwrap();
    let bad_path = dir.path().join("bad-sha.tar.gz");
    repack(&staging, &bad, &bad_path);
    let err = preview_backup(&config, &bad_path).await.unwrap_err();
    assert_eq!(err.code(), "BACKUP_CHECKSUM_MISMATCH");

    // 2) formatVersion = 99
    let mut future = manifest.clone();
    future.format_version = 99;
    fs::write(staging.join("manifest.json"), serde_json::to_vec_pretty(&future).unwrap()).unwrap();
    let future_path = dir.path().join("future.tar.gz");
    repack(&staging, &future, &future_path);
    let err = preview_backup(&config, &future_path).await.unwrap_err();
    assert_eq!(err.code(), "BACKUP_FORMAT_TOO_NEW");

    // 3) 截断 gzip
    let bytes = fs::read(&archive).unwrap();
    let truncated = dir.path().join("truncated.tar.gz");
    fs::write(&truncated, &bytes[..bytes.len() / 2]).unwrap();
    let err = preview_backup(&config, &truncated).await.unwrap_err();
    assert_eq!(err.code(), "UNSUPPORTED_ARCHIVE");

    // 4) 缺少 manifest.json（仅 tar 结束块）
    let no_manifest = dir.path().join("no-manifest.tar.gz");
    let encoder = GzEncoder::new(File::create(&no_manifest).unwrap(), Compression::default());
    encoder.finish().unwrap();
    let err = preview_backup(&config, &no_manifest).await.unwrap_err();
    assert_eq!(err.code(), "BACKUP_BAD_MANIFEST");

    let signature_after = entity_signature(&pool.get().unwrap());
    assert_eq!(signature_before, signature_after, "拒绝损坏包时不得改动当前数据");
    assert!(!manifest.attachments.entries.is_empty());
}

/// AC6：非空目标拒绝，且数据保持不变。
#[tokio::test]
async fn non_empty_target_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let config = test_config(dir.path());
    let pool = init_db(&config);
    seed_data(&config, &pool);
    let gate = BackupGate::new();
    // 导出完整数据，随后把目标清成 setup 播种状态，再写入一条用户数据。
    let archive = dir.path().join("seed.tar.gz");
    export_archive(&config, &pool, &gate, &archive).await;
    clear_user_data(&config, &pool);
    let conn = pool.get().unwrap();
    conn.execute_batch(
        "INSERT INTO entity_types(id,group_id,name,created_at,updated_at)
           VALUES('t3','g1','新增类型','2026-01-01T00:00:00Z','2026-01-01T00:00:00Z');",
    )
    .unwrap();
    drop(conn);

    let err = restore_backup(&gate, &pool, &config, &archive).await.unwrap_err();
    assert_eq!(err.code(), "BACKUP_TARGET_NOT_EMPTY");
    let conn = pool.get().unwrap();
    assert_eq!(count(&conn, "entity_types"), 3, "被拒绝后数据必须原样保留");
}

/// AC7：超过配置上限的包在解包前拒绝。
#[tokio::test]
async fn oversized_archive_is_rejected_before_unpack() {
    let dir = tempfile::tempdir().unwrap();
    let config = test_config(dir.path());
    let pool = init_db(&config);
    let gate = BackupGate::new();
    let archive = dir.path().join("backup.tar.gz");
    export_archive(&config, &pool, &gate, &archive).await;

    let mut tight = config.clone();
    tight.max_backup_mb = 0;
    let err = preview_backup(&tight, &archive).await.unwrap_err();
    assert_eq!(err.code(), "BACKUP_TOO_LARGE");
}

/// AC4/AC10：非 owner 被拒；写闸门冲突返回 409；离线依赖不引入 zip/hex。
#[tokio::test]
async fn owner_and_gate_rules_hold() {
    let user = AuthUser {
        user_id: "u1".into(),
        group_id: "g1".into(),
        role: GroupRole::User,
        scope: TokenScope::User,
        expires_at: chrono::Utc::now(),
        token_version: 0,
    };
    let err = require_owner(&user).unwrap_err();
    assert_eq!(err.code(), "OWNER_REQUIRED");

    let owner = AuthUser { role: GroupRole::Owner, ..user };
    assert!(require_owner(&owner).is_ok());

    let dir = tempfile::tempdir().unwrap();
    let config = test_config(dir.path());
    let pool = init_db(&config);
    let gate = BackupGate::new();
    let _guard: RwLockWriteGuard<'_, ()> = try_write(&gate).unwrap();
    let err = create_backup(&gate, &pool, &config).await.unwrap_err();
    assert_eq!(err.code(), "BACKUP_CONFLICT");

    let manifest = fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"),
    )
    .unwrap();
    assert!(!manifest.contains("\nzip ="), "不得引入 zip crate");
    assert!(!manifest.contains("\nhex ="), "不得引入 hex crate");
}

/// 闸门 Arc 可被 handler 与 router 共享（类型层面守护）。
#[test]
fn gate_is_shareable() {
    let gate = BackupGate::new();
    let clone = gate.clone();
    assert!(Arc::ptr_eq(&gate.0, &clone.0));
    let _unused_write = |_guard: RwLockWriteGuard<'_, ()>| {};
}

// ---------------------------------------------------------------------------
// HTTP 层回归：P1-1 / P2-2 / P2-3 / P2-4（真实 Request::form_data_max_size 路径）
// ---------------------------------------------------------------------------

const HTTP_BASE: &str = "http://127.0.0.1:7745";

/// 与 seed_data 一致：u1 是 g1 的 owner，token_version = 0。
fn owner_token(config: &Config) -> String {
    issue_with_role(
        &config.jwt_secret,
        "u1",
        "g1",
        GroupRole::Owner,
        TokenScope::User,
        false,
        0,
    )
    .unwrap()
    .0
}

/// 走完整 Salvo Router + AuthMiddleware + WriteGateHoop + handler 链路。
async fn post_multipart(
    service: &Service,
    path: &str,
    token: &str,
    filename: &str,
    bytes: &[u8],
    confirm: Option<&str>,
) -> (StatusCode, String) {
    let (boundary, body) = http_helpers::multipart(filename, bytes, confirm);
    let mut res = TestClient::post(format!("{HTTP_BASE}{path}"))
        .add_header("authorization", format!("Bearer {token}"), true)
        .add_header(
            "content-type",
            format!("multipart/form-data; boundary={boundary}"),
            true,
        )
        .body(body)
        .send(service)
        .await;
    let status = res.status_code.unwrap_or(StatusCode::OK);
    let text = res.take_string().await.unwrap_or_default();
    (status, text)
}

fn pseudo_random_bytes(len: usize) -> Vec<u8> {
    let mut state: u64 = 0x2545_F491_4F6C_DD1D;
    let mut out = Vec::with_capacity(len);
    for _ in 0..len {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        out.push((state >> 33) as u8);
    }
    out
}

/// 追加一个 128 KiB 不可压缩附件，使真实导出包必然超过 Salvo 默认 64 KiB。
fn add_large_attachment(config: &Config, pool: &Pool) -> Vec<u8> {
    let bytes = pseudo_random_bytes(128 * 1024);
    let conn = pool.get().unwrap();
    conn.execute(
        "INSERT INTO attachments(id,entity_id,type,file_name,path,mime_type,size_bytes,primary_photo,created_at,updated_at)
         VALUES('a2','e1','attachment','large.bin','e1/a2.bin','application/octet-stream',131072,0,
                '2026-01-01T00:00:00Z','2026-01-01T00:00:00Z')",
        [],
    )
    .unwrap();
    drop(conn);
    fs::create_dir_all(config.upload_dir.join("e1")).unwrap();
    fs::write(config.upload_dir.join("e1/a2.bin"), &bytes).unwrap();
    bytes
}

/// P1-1 主证据：>64 KiB 合法包在真实 HTTP 路径上 preview + import 全链路 200。
#[tokio::test]
async fn http_large_backup_preview_and_import_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let config = test_config(dir.path());
    let pool = init_db(&config);
    seed_data(&config, &pool);
    let large = add_large_attachment(&config, &pool);
    let gate = BackupGate::new();
    let archive = dir.path().join("large.tar.gz");
    let bytes = export_archive(&config, &pool, &gate, &archive).await;
    assert!(bytes.len() > 65_536, "夹具必须超过 Salvo 默认 64 KiB，实际 {} B", bytes.len());

    let service = Service::new(router_with_gate(pool.clone(), &config, gate.clone()));
    let token = owner_token(&config);

    let (status, body) = post_multipart(
        &service,
        "/api/v1/backup/import/preview",
        &token,
        "large.tar.gz",
        &bytes,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "preview 响应: {body}");
    let preview: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(preview["checksumVerified"], true);
    assert_eq!(preview["counts"]["attachments"], 2);

    // 清成 setup 播种基线后，用同一包做真实 HTTP 恢复。
    clear_user_data(&config, &pool);
    let (status, body) = post_multipart(
        &service,
        "/api/v1/backup/import",
        &token,
        "large.tar.gz",
        &bytes,
        Some("RESTORE"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "import 响应: {body}");
    let restored: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(restored["tokensRevoked"], true);
    assert_eq!(restored["counts"]["attachments"], 2);
    assert_eq!(fs::read(config.upload_dir.join("e1/a2.bin")).unwrap(), large);
    // 恢复后 token_version + 1，旧 token 立即失效。
    let (status, body) = post_multipart(
        &service,
        "/api/v1/backup/import/preview",
        &token,
        "large.tar.gz",
        &bytes,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "旧令牌应失效: {body}");
}

/// P1-1：超过配置上限的两条 413 路径（file.size 精确门禁 / form_data_max_size 拒绝）契约一致。
#[tokio::test]
async fn http_oversized_uploads_return_413_without_unpack() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = test_config(dir.path());
    config.max_backup_mb = 1; // multipart_limit = 1 MiB + 1 MiB
    let pool = init_db(&config);
    seed_data(&config, &pool);
    let gate = BackupGate::new();
    let service = Service::new(router_with_gate(pool, &config, gate));
    let token = owner_token(&config);

    // 1) 1.5 MiB：HTTP 层能解析，file.size() 精确门禁 → 413。
    let medium = pseudo_random_bytes(3 * 1024 * 1024 / 2);
    let (status, body) = post_multipart(
        &service,
        "/api/v1/backup/import/preview",
        &token,
        "medium.tar.gz",
        &medium,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "响应: {body}");
    assert!(body.contains("BACKUP_TOO_LARGE"), "响应: {body}");
    assert!(body.contains("未进行解包"), "响应: {body}");

    // 2) 3 MiB：超过 form_data_max_size，ParseError::PayloadTooLarge → 413。
    let huge = pseudo_random_bytes(3 * 1024 * 1024);
    let (status, body) = post_multipart(
        &service,
        "/api/v1/backup/import/preview",
        &token,
        "huge.tar.gz",
        &huge,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "响应: {body}");
    assert!(body.contains("BACKUP_TOO_LARGE"), "响应: {body}");
    assert!(body.contains("未进行解包"), "响应: {body}");
    assert!(!body.contains("INVALID_MULTIPART"), "不得退化为 400: {body}");
}

/// P1-1：10001 条目夹具能到达 unpack 层并被条目预算拒绝，而不是卡在 form_data 层。
#[tokio::test]
async fn http_10001_entries_reach_unpack_budget_gate() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = test_config(dir.path());
    config.max_backup_mb = 8;
    let pool = init_db(&config);
    seed_data(&config, &pool);
    let gate = BackupGate::new();
    let service = Service::new(router_with_gate(pool, &config, gate));
    let token = owner_token(&config);

    let names: Vec<String> = (0..10_001)
        .map(|i| format!("attachments/f{i:05}"))
        .collect();
    let entries: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), &[][..])).collect();
    let archive = http_helpers::gzip_tar(&entries);
    assert!(archive.len() < 8 * 1024 * 1024, "夹具压缩后 {} B", archive.len());

    let (status, body) = post_multipart(
        &service,
        "/api/v1/backup/import/preview",
        &token,
        "10001.tar.gz",
        &archive,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "响应: {body}");
    assert!(body.contains("BACKUP_TOO_LARGE"), "响应: {body}");
    assert!(!body.contains("INVALID_MULTIPART"), "不得卡在 form_data 层: {body}");
}

/// P2-4：导出/导入写锁期间 preview 返回 409，而不是并发解包。
#[tokio::test]
async fn http_preview_conflicts_while_gate_write_lock_is_held() {
    let dir = tempfile::tempdir().unwrap();
    let config = test_config(dir.path());
    let pool = init_db(&config);
    seed_data(&config, &pool);
    let gate = BackupGate::new();
    let archive = dir.path().join("conflict.tar.gz");
    let bytes = export_archive(&config, &pool, &gate, &archive).await;
    let service = Service::new(router_with_gate(pool, &config, gate.clone()));
    let token = owner_token(&config);

    let _guard = gate.0.write().await;
    let (status, body) = post_multipart(
        &service,
        "/api/v1/backup/import/preview",
        &token,
        "conflict.tar.gz",
        &bytes,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "响应: {body}");
    assert!(body.contains("BACKUP_CONFLICT"), "响应: {body}");
}

/// P2-2：包内缺 db/homeitem.db 属于畸形包，落 422 而非 500。
#[tokio::test]
async fn http_missing_db_archive_is_client_error_not_500() {
    let dir = tempfile::tempdir().unwrap();
    let config = test_config(dir.path());
    let pool = init_db(&config);
    seed_data(&config, &pool);
    let gate = BackupGate::new();
    let archive = dir.path().join("valid.tar.gz");
    export_archive(&config, &pool, &gate, &archive).await;
    let staging = dir.path().join("staging");
    let manifest = stage_from_archive(&archive, &staging);
    let manifest_bytes = serde_json::to_vec_pretty(&manifest).unwrap();
    let missing_db = http_helpers::gzip_tar(&[("manifest.json", &manifest_bytes)]);

    let service = Service::new(router_with_gate(pool, &config, gate));
    let token = owner_token(&config);
    let (status, body) = post_multipart(
        &service,
        "/api/v1/backup/import/preview",
        &token,
        "missing-db.tar.gz",
        &missing_db,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "响应: {body}");
    assert!(body.contains("BACKUP_BAD_MANIFEST"), "响应: {body}");
    assert!(!body.contains("INTERNAL"), "不得落 5xx: {body}");
}

/// P2-3：邀请已被消费、仅多出一个成员的实例不得被当作空库覆盖。
#[tokio::test]
async fn multi_member_instance_is_not_treated_as_empty() {
    let dir = tempfile::tempdir().unwrap();
    let config = test_config(dir.path());
    let pool = init_db(&config);
    seed_data(&config, &pool);
    let gate = BackupGate::new();
    let archive = dir.path().join("seed.tar.gz");
    export_archive(&config, &pool, &gate, &archive).await;
    clear_user_data(&config, &pool);

    let conn = pool.get().unwrap();
    conn.execute_batch(
        "INSERT INTO users(id,name,email,password_hash,is_superuser,activated_on,created_at,updated_at,token_version)
           VALUES('u2','成员','member@example.com','hash',0,'2026-01-01T00:00:00Z','2026-01-01T00:00:00Z','2026-01-01T00:00:00Z',0);
         INSERT INTO user_groups(user_id,group_id,role) VALUES('u2','g1','user');",
    )
    .unwrap();
    drop(conn);

    let err = restore_backup(&gate, &pool, &config, &archive).await.unwrap_err();
    assert_eq!(err.code(), "BACKUP_TARGET_NOT_EMPTY");
    let conn = pool.get().unwrap();
    assert_eq!(count(&conn, "users"), 2, "被拒绝后成员必须原样保留");
}

/// 裁决 C（A/B 分层）：未来 schema 的合法包 preview 200 + compatible=false，
/// import 仍 422 BACKUP_SCHEMA_TOO_NEW 且当前库数据不变。
#[tokio::test]
async fn future_schema_preview_is_incompatible_but_import_is_hard_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let config = test_config(dir.path());
    let pool = init_db(&config);
    seed_data(&config, &pool);
    let gate = BackupGate::new();
    let archive = dir.path().join("valid.tar.gz");
    export_archive(&config, &pool, &gate, &archive).await;

    // 构造语义自洽的「更新版本备份」：manifest 与快照库的 user_version 同步提升，
    // 并复算 DB 的 sizeBytes / sha256，保证 validate_staged 的 SHA-256 可验。
    let staging = dir.path().join("future-staging");
    let mut manifest = stage_from_archive(&archive, &staging);
    let future_version = backend::db::migrations::count() as i64 + 1;
    let db_path = staging.join("db/homeitem.db");
    {
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(&format!("PRAGMA user_version = {future_version};"))
            .unwrap();
    }
    manifest.schema_user_version = future_version;
    manifest.db.size_bytes = fs::metadata(&db_path).unwrap().len();
    manifest.db.sha256 = sha256_file(&db_path).unwrap();
    fs::write(staging.join("manifest.json"), serde_json::to_vec_pretty(&manifest).unwrap()).unwrap();
    let future_archive = dir.path().join("future-schema.tar.gz");
    repack(&staging, &manifest, &future_archive);
    let future_bytes = fs::read(&future_archive).unwrap();

    // 引擎层 preview：摘要直接来自 manifest，不查 staged DB 的具体表。
    let preview = preview_backup(&config, &future_archive).await.unwrap();
    assert!(!preview.compatible);
    assert!(preview.checksum_verified);
    assert_eq!(preview.schema_user_version, future_version);
    assert_eq!(preview.counts.entities, 3);
    assert!(preview.warnings.iter().any(|w| w.contains("无法直接恢复")));

    // HTTP 层 preview 200 + compatible=false；import 硬拒 422 且数据不变。
    let service = Service::new(router_with_gate(pool.clone(), &config, gate.clone()));
    let token = owner_token(&config);
    let (status, body) = post_multipart(
        &service,
        "/api/v1/backup/import/preview",
        &token,
        "future-schema.tar.gz",
        &future_bytes,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "响应: {body}");
    let wire: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(wire["compatible"], false);
    assert_eq!(wire["checksumVerified"], true);
    assert_eq!(wire["counts"]["entities"], 3);
    assert!(wire["warnings"].as_array().is_some_and(|w| !w.is_empty()));

    let signature_before = entity_signature(&pool.get().unwrap());
    let (status, body) = post_multipart(
        &service,
        "/api/v1/backup/import",
        &token,
        "future-schema.tar.gz",
        &future_bytes,
        Some("RESTORE"),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "响应: {body}");
    assert!(body.contains("BACKUP_SCHEMA_TOO_NEW"), "响应: {body}");
    assert_eq!(entity_signature(&pool.get().unwrap()), signature_before);
    assert_eq!(fs::read(config.upload_dir.join("e1/a1.jpg")).unwrap(), ATTACH_BYTES);
}

/// 裁决 C：formatVersion 过新仍维持 422，不随 schema 放宽。
#[tokio::test]
async fn future_format_version_stays_422() {
    let dir = tempfile::tempdir().unwrap();
    let config = test_config(dir.path());
    let pool = init_db(&config);
    seed_data(&config, &pool);
    let gate = BackupGate::new();
    let archive = dir.path().join("valid.tar.gz");
    export_archive(&config, &pool, &gate, &archive).await;
    let staging = dir.path().join("future-format-staging");
    let mut manifest = stage_from_archive(&archive, &staging);
    manifest.format_version = 99;
    fs::write(staging.join("manifest.json"), serde_json::to_vec_pretty(&manifest).unwrap()).unwrap();
    let future = dir.path().join("future-version.tar.gz");
    repack(&staging, &manifest, &future);
    let err = preview_backup(&config, &future).await.unwrap_err();
    assert_eq!(err.code(), "BACKUP_FORMAT_TOO_NEW");
    assert_eq!(err.status(), StatusCode::UNPROCESSABLE_ENTITY);
}

/// P1-1 同源修复：100 KB JPEG 附件上传不再被 64 KiB 默认值拒绝。
#[tokio::test]
async fn http_100kb_attachment_upload_passes_multipart_layer() {
    let dir = tempfile::tempdir().unwrap();
    let config = test_config(dir.path());
    let pool = init_db(&config);
    seed_data(&config, &pool);
    let gate = BackupGate::new();
    let service = Service::new(router_with_gate(pool, &config, gate));
    let token = owner_token(&config);

    let jpeg = pseudo_random_bytes(100 * 1024);
    let (boundary, body) = http_helpers::multipart("photo.jpg", &jpeg, None);
    // 追加 type=photo 字段，走到 repo::insert 之前必须先通过 form_data_max_size。
    let mut patched = Vec::new();
    patched.extend_from_slice(
        format!("--{boundary}\r\nContent-Disposition: form-data; name=\"type\"\r\n\r\nphoto\r\n").as_bytes(),
    );
    patched.extend_from_slice(&body);
    let mut res = TestClient::post(format!("{HTTP_BASE}/api/v1/entities/e1/attachments"))
        .add_header("authorization", format!("Bearer {token}"), true)
        .add_header(
            "content-type",
            format!("multipart/form-data; boundary={boundary}"),
            true,
        )
        .body(patched)
        .send(&service)
        .await;
    let status = res.status_code.unwrap_or(StatusCode::OK);
    let text = res.take_string().await.unwrap_or_default();
    assert!(status.is_success(), "100 KB 上传响应 {status}: {text}");
    assert!(!text.contains("INVALID_MULTIPART"), "响应: {text}");
}
