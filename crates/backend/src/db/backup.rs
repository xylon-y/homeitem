//! 最小全量备份/恢复引擎。
//!
//! 归档格式：自写 USTAR header + flate2 gzip，内部路径固定为
//! `manifest.json`、`db/homeitem.db`、`attachments/{entity_id}/{uuid}{ext}`。
//! 恢复不替换 DB 文件（r2d2 池持有旧 inode），而是 `ATTACH` 快照库后在单个
//! 事务内逐表覆盖，并在提交前完成 uploads 目录的原子换入/回滚。

use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use chrono::{DateTime, Utc};
use common::dto::{
    AttachmentChecksum, AttachmentIndex, BackupManifest, BackupPreviewOut, BackupRestoreOut,
    DbFileInfo, EntityCounts,
};
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use rusqlite::{backup::Backup, Connection, TransactionBehavior};
use salvo::http::StatusCode;
use sha2::{Digest, Sha256};
use tokio::sync::{RwLock, RwLockReadGuard, RwLockWriteGuard};
use uuid::Uuid;

use crate::config::Config;
use crate::db::{migrations, safe_join, Pool};
use crate::error::{AppError, AppResult};

/// 当前支持的归档格式版本。
pub const SUPPORTED_FORMAT_VERSION: u32 = 1;

const TAR_BLOCK: usize = 512;
const BACKUP_DIR: &str = "db";
const ATTACH_DIR: &str = "attachments";
const MANIFEST_NAME: &str = "manifest.json";
const DB_ARCHIVE_PATH: &str = "db/homeitem.db";
const BACKUP_FORMAT: &str = "homeitem-backup";
const MAX_ENTRIES: usize = 10_000;
const CHUNK: usize = 64 * 1024;
const SHA_HEX_LEN: usize = 64;

/// 14 张业务表，恢复时按此清单逐表 DELETE + INSERT..SELECT。
const RESTORE_TABLES: &[&str] = &[
    "app_settings",
    "users",
    "groups",
    "user_groups",
    "group_invitations",
    "entity_types",
    "entities",
    "tags",
    "entity_tags",
    "entity_fields",
    "attachments",
    "maintenance_entries",
    "notifiers",
    "notification_log",
];

/// 导出/导入期间持有写锁；附件上传/下载与所有 HTTP 写方法持有读锁。
#[derive(Debug, Clone, Default)]
pub struct BackupGate(pub Arc<RwLock<()>>);

impl BackupGate {
    /// 创建未上锁的闸门。
    pub fn new() -> Self {
        Self(Arc::new(RwLock::new(())))
    }
}

/// 解包预算：压缩输入上限、解压后总字节上限、条目数上限。
#[derive(Debug, Clone, Copy)]
pub struct UnpackBudget {
    pub max_compressed: u64,
    pub max_uncompressed: u64,
    pub max_entries: usize,
}

/// 内部错误分类；对外统一映射为 `AppError::Coded`。
#[derive(Debug, thiserror::Error)]
pub enum BackupError {
    #[error("备份清单无效: {0}")]
    BadManifest(&'static str),
    #[error("校验和不匹配: {0}")]
    ChecksumMismatch(String),
    #[error("归档内路径不安全: {0}")]
    UnsafePath(String),
    #[error("备份超过大小上限: {0} 字节")]
    TooLarge(u64),
    #[error("不支持的归档: {0}")]
    UnsupportedArchive(&'static str),
    #[error("归档格式版本过新: {0}")]
    FormatTooNew(u32),
    #[error("数据库 schema 版本过新: {0}")]
    SchemaTooNew(i64),
    #[error("目标库已有用户数据")]
    TargetNotEmpty,
    #[error("备份或恢复正在进行中")]
    Conflict,
    #[error("导出失败: {0}")]
    ExportFailed(String),
    #[error("恢复失败: {0}")]
    RestoreFailed(String),
    #[error("IO 错误: {0}")]
    Io(#[from] std::io::Error),
    #[error("数据库错误: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("连接池错误: {0}")]
    Pool(#[from] r2d2::Error),
    #[error("序列化错误: {0}")]
    Serde(#[from] serde_json::Error),
    #[error("{0}")]
    Other(String),
}

pub type BackupResult<T> = Result<T, BackupError>;

impl From<BackupError> for AppError {
    fn from(err: BackupError) -> Self {
        match err {
            BackupError::Io(e) => AppError::Internal(format!("backup io: {e}")),
            BackupError::Db(e) => AppError::Database(e),
            BackupError::Pool(e) => AppError::Pool(e),
            BackupError::Serde(e) => AppError::Internal(format!("backup json: {e}")),
            BackupError::Other(msg) => AppError::Internal(format!("backup: {msg}")),
            BackupError::BadManifest(_) => coded(
                StatusCode::UNPROCESSABLE_ENTITY,
                "BACKUP_BAD_MANIFEST",
                "备份清单无效或缺少必要字段",
            ),
            BackupError::ChecksumMismatch(_) => coded(
                StatusCode::UNPROCESSABLE_ENTITY,
                "BACKUP_CHECKSUM_MISMATCH",
                "备份文件校验失败，文件可能已损坏",
            ),
            BackupError::UnsafePath(_) => coded(
                StatusCode::UNPROCESSABLE_ENTITY,
                "BACKUP_UNSAFE_PATH",
                "备份包内存在不安全的路径",
            ),
            BackupError::TooLarge(_) => coded(
                StatusCode::PAYLOAD_TOO_LARGE,
                "BACKUP_TOO_LARGE",
                "备份文件超过大小上限",
            ),
            BackupError::UnsupportedArchive(_) => coded(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "UNSUPPORTED_ARCHIVE",
                "不是受支持的备份归档格式",
            ),
            BackupError::FormatTooNew(_) => coded(
                StatusCode::UNPROCESSABLE_ENTITY,
                "BACKUP_FORMAT_TOO_NEW",
                "备份格式版本过新，请升级应用后再恢复",
            ),
            BackupError::SchemaTooNew(_) => coded(
                StatusCode::UNPROCESSABLE_ENTITY,
                "BACKUP_SCHEMA_TOO_NEW",
                "备份数据库版本过新，请升级应用后再恢复",
            ),
            BackupError::TargetNotEmpty => coded(
                StatusCode::CONFLICT,
                "BACKUP_TARGET_NOT_EMPTY",
                "当前账本已有数据，只能在空账本中恢复",
            ),
            BackupError::Conflict => conflict_error(),
            BackupError::ExportFailed(_) => coded(
                StatusCode::INTERNAL_SERVER_ERROR,
                "BACKUP_EXPORT_FAILED",
                "导出备份失败，请稍后重试",
            ),
            BackupError::RestoreFailed(_) => coded(
                StatusCode::INTERNAL_SERVER_ERROR,
                "BACKUP_RESTORE_FAILED",
                "恢复失败，当前数据未被改动",
            ),
        }
    }
}

fn coded(status: StatusCode, code: &'static str, message: &str) -> AppError {
    AppError::coded(status, code, message.to_string())
}

/// 并发导出/导入冲突错误。
pub fn conflict_error() -> AppError {
    coded(StatusCode::CONFLICT, "BACKUP_CONFLICT", "备份或恢复正在进行，请稍后重试")
}

/// 附件/普通读请求尝试获取闸门读锁（供公开下载路由使用）。
pub fn try_read(gate: &BackupGate) -> AppResult<RwLockReadGuard<'_, ()>> {
    gate.0.try_read().map_err(|_| conflict_error())
}

/// 导出/导入获取写锁；失败即 409。
pub fn try_write(gate: &BackupGate) -> AppResult<RwLockWriteGuard<'_, ()>> {
    gate.0.try_write().map_err(|_| conflict_error())
}

fn mib(value: u64) -> u64 {
    value.saturating_mul(1024).saturating_mul(1024)
}

fn budget(config: &Config) -> UnpackBudget {
    let max_compressed = mib(config.max_backup_mb);
    UnpackBudget {
        max_compressed,
        max_uncompressed: max_compressed.saturating_mul(2),
        max_entries: MAX_ENTRIES,
    }
}

fn tmp_root(config: &Config) -> PathBuf {
    config
        .db_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .join(".backup-tmp")
}

fn cleanup_path(path: &Path) {
    if path.is_dir() {
        let _ = fs::remove_dir_all(path);
    } else if path.exists() {
        let _ = fs::remove_file(path);
    }
}

fn is_sha256_hex(value: &str) -> bool {
    value.len() == SHA_HEX_LEN && value.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn parse_created_at(value: &str) -> BackupResult<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value)
        .map(|dt| dt.with_timezone(&Utc))
        .map_err(|_| BackupError::BadManifest("createdAt 不是合法 RFC3339 时间"))
}

// ---------------------------------------------------------------------------
// SHA-256（hex 自写，不引入 hex crate）
// ---------------------------------------------------------------------------

/// 计算字节切片的 SHA-256，小写十六进制。
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// 分块计算文件 SHA-256（64 KiB 缓冲，适合大附件）。
pub fn sha256_file(path: &Path) -> BackupResult<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; CHUNK];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

// ---------------------------------------------------------------------------
// USTAR tar.gz 编解码
// ---------------------------------------------------------------------------

fn write_octal(field: &mut [u8], value: u64, digits: usize) -> BackupResult<()> {
    let text = format!("{:0width$o}", value, width = digits);
    if text.len() > digits || field.len() <= digits {
        return Err(BackupError::UnsupportedArchive("numeric field overflow"));
    }
    field[..digits].copy_from_slice(text.as_bytes());
    field[digits] = 0;
    Ok(())
}

fn parse_octal(field: &[u8]) -> BackupResult<u64> {
    let end = field
        .iter()
        .position(|&b| b == 0 || b == b' ')
        .unwrap_or(field.len());
    let text = std::str::from_utf8(&field[..end])
        .map_err(|_| BackupError::UnsupportedArchive("bad octal field"))?
        .trim();
    if text.is_empty() {
        return Ok(0);
    }
    u64::from_str_radix(text, 8).map_err(|_| BackupError::UnsupportedArchive("bad octal field"))
}

/// 写入 512 字节 USTAR header；校验和字段先填空格再求和。
fn write_tar_header(w: &mut impl Write, name: &str, size: u64, mtime: u64) -> BackupResult<()> {
    if name.is_empty() || name.len() > 100 || name.contains('\0') {
        return Err(BackupError::UnsupportedArchive("entry name too long"));
    }
    let mut header = [0u8; TAR_BLOCK];
    header[0..name.len()].copy_from_slice(name.as_bytes());
    header[100..108].copy_from_slice(b"0000644\0");
    header[108..116].copy_from_slice(b"0000000\0");
    header[116..124].copy_from_slice(b"0000000\0");
    write_octal(&mut header[124..136], size, 11)?;
    write_octal(&mut header[136..148], mtime, 11)?;
    header[148..156].fill(b' ');
    header[156] = b'0';
    header[257..263].copy_from_slice(b"ustar\0");
    header[263..265].copy_from_slice(b"00");
    header[329..337].copy_from_slice(b"0000000\0");
    header[337..345].copy_from_slice(b"0000000\0");

    let checksum: usize = header.iter().map(|&b| b as usize).sum();
    let sum_text = format!("{checksum:06o}");
    header[148..154].copy_from_slice(sum_text.as_bytes());
    header[154] = 0;
    header[155] = b' ';

    w.write_all(&header)?;
    Ok(())
}

/// 写入一个普通文件条目（内存数据）。
fn write_tar_entry(w: &mut impl Write, name: &str, data: &[u8], mtime: u64) -> BackupResult<()> {
    write_tar_header(w, name, data.len() as u64, mtime)?;
    w.write_all(data)?;
    let padding = (TAR_BLOCK - data.len() % TAR_BLOCK) % TAR_BLOCK;
    if padding > 0 {
        w.write_all(&vec![0u8; padding])?;
    }
    Ok(())
}

/// 流式写入一个普通文件条目，避免把大附件整体读入内存。
fn write_tar_entry_from_path(w: &mut impl Write, name: &str, path: &Path, mtime: u64) -> BackupResult<()> {
    let size = fs::metadata(path)?.len();
    write_tar_header(w, name, size, mtime)?;
    let mut file = File::open(path)?;
    let mut buf = [0u8; CHUNK];
    let mut copied = 0u64;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        w.write_all(&buf[..n])?;
        copied += n as u64;
    }
    if copied != size {
        return Err(BackupError::UnsupportedArchive("file changed while packing"));
    }
    let padding = (TAR_BLOCK - (size as usize % TAR_BLOCK)) % TAR_BLOCK;
    if padding > 0 {
        w.write_all(&vec![0u8; padding])?;
    }
    Ok(())
}

/// 归档结束的两个全零块。
fn finish_tar(w: &mut impl Write) -> BackupResult<()> {
    w.write_all(&[0u8; TAR_BLOCK * 2])?;
    Ok(())
}

struct CountingWriter<W: Write> {
    inner: W,
    written: u64,
}

impl<W: Write> CountingWriter<W> {
    fn new(inner: W) -> Self {
        Self { inner, written: 0 }
    }
}

impl<W: Write> Write for CountingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.written += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// 归档内路径白名单：只接受 manifest.json / db/homeitem.db / attachments/**。
///
/// 允许 UTF-8 附件段（用户上传的中文扩展名需要原样往返），但拒绝所有
/// 路径穿越形态：`..`/`.`/空段、前导 `/` 或 `\`、Windows 盘符、控制字符。
fn validate_archive_path(name: &str) -> BackupResult<()> {
    let fail = || BackupError::UnsafePath(name.to_string());
    if name.is_empty() || name.len() > 100 || name.contains('\0') {
        return Err(fail());
    }
    if name.starts_with('/') || name.starts_with('\\') || name.contains('\\') {
        return Err(fail());
    }
    let bytes = name.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        return Err(fail());
    }
    if name.chars().any(|c| c.is_control()) {
        return Err(fail());
    }
    let parts: Vec<&str> = name.split('/').collect();
    if parts.iter().any(|p| p.is_empty() || *p == "." || *p == "..") {
        return Err(fail());
    }
    match parts[0] {
        "manifest.json" if parts.len() == 1 => Ok(()),
        "db" if parts.len() == 2 && parts[1] == "homeitem.db" => Ok(()),
        "attachments" if parts.len() >= 2 => Ok(()),
        _ => Err(fail()),
    }
}

fn header_checksum(header: &[u8]) -> BackupResult<u64> {
    if header.len() != TAR_BLOCK {
        return Err(BackupError::UnsupportedArchive("bad tar header length"));
    }
    let stored = parse_octal(&header[148..156])?;
    let mut copy = [0u8; TAR_BLOCK];
    copy.copy_from_slice(header);
    copy[148..156].fill(b' ');
    let computed: u64 = copy.iter().map(|&b| b as u64).sum();
    if stored != computed {
        return Err(BackupError::UnsupportedArchive("bad tar checksum"));
    }
    Ok(computed)
}

fn read_up_to(reader: &mut impl Read, buf: &mut [u8]) -> BackupResult<usize> {
    let mut filled = 0usize;
    while filled < buf.len() {
        match reader.read(&mut buf[filled..])? {
            0 => break,
            n => filled += n,
        }
    }
    Ok(filled)
}

fn cstr(field: &[u8]) -> BackupResult<String> {
    let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
    String::from_utf8(field[..end].to_vec())
        .map_err(|_| BackupError::UnsupportedArchive("non-utf8 tar name"))
}

/// 解包到 `dest`，返回归档内路径列表（含 manifest.json）。
///
/// 所有落盘路径先经 `validate_archive_path`，再经 `safe_join` 二次确认；
/// 超预算/重复路径/非普通文件一律拒绝，且不会写任何生产目录。
/// 解包并把底层 IO 失败归一为 415，而不是暴露为 500。
fn unpack_checked(src: impl Read, dest: &Path, budget: UnpackBudget) -> BackupResult<Vec<String>> {
    unpack_archive(src, dest, budget).map_err(|e| match e {
        BackupError::Io(_) => BackupError::UnsupportedArchive("gzip/tar 解包失败"),
        other => other,
    })
}

pub fn unpack_archive(
    src: impl Read,
    dest: &Path,
    budget: UnpackBudget,
) -> BackupResult<Vec<String>> {
    fs::create_dir_all(dest)?;
    let mut decoder = GzDecoder::new(src);
    let mut seen = HashSet::new();
    let mut names = Vec::new();
    let mut written = 0u64;

    loop {
        let mut header = [0u8; TAR_BLOCK];
        let read = read_up_to(&mut decoder, &mut header)?;
        if read == 0 {
            break;
        }
        if read != TAR_BLOCK {
            return Err(BackupError::UnsupportedArchive("truncated tar header"));
        }
        if header.iter().all(|&b| b == 0) {
            break;
        }
        header_checksum(&header)?;

        let name = cstr(&header[0..100])?;
        let prefix = cstr(&header[345..500])?;
        if !prefix.is_empty() {
            return Err(BackupError::UnsupportedArchive("tar prefix is not supported"));
        }
        let size = parse_octal(&header[124..136])?;
        let typeflag = header[156];

        if typeflag == b'5' {
            // 目录条目只建目录，不写文件。
            let dir_name = name.trim_end_matches('/');
            validate_archive_path(dir_name)?;
            fs::create_dir_all(dest.join(dir_name))?;
            continue;
        }
        if typeflag != b'0' && typeflag != b'\0' {
            return Err(BackupError::UnsupportedArchive("unsupported tar entry type"));
        }
        validate_archive_path(&name)?;
        if !seen.insert(name.clone()) {
            return Err(BackupError::UnsafePath(format!("duplicate path: {name}")));
        }
        if names.len() + 1 > budget.max_entries {
            return Err(BackupError::TooLarge(budget.max_entries as u64 + 1));
        }
        if size > budget.max_uncompressed.saturating_sub(written) {
            return Err(BackupError::TooLarge(size));
        }

        if let Some(parent) = dest.join(&name).parent() {
            fs::create_dir_all(parent)?;
        }
        let full = safe_join(dest, &name)
            .map_err(|_| BackupError::UnsafePath(name.clone()))?;
        let mut file = File::create(full)?;
        let mut buf = [0u8; CHUNK];
        let mut remaining = size;
        while remaining > 0 {
            let want = remaining.min(CHUNK as u64) as usize;
            let n = decoder.read(&mut buf[..want])?;
            if n == 0 {
                return Err(BackupError::UnsupportedArchive("truncated tar data"));
            }
            file.write_all(&buf[..n])?;
            remaining -= n as u64;
            written += n as u64;
        }
        let padding = (TAR_BLOCK - (size as usize % TAR_BLOCK)) % TAR_BLOCK;
        if padding > 0 {
            let mut pad = vec![0u8; padding];
            read_up_to(&mut decoder, &mut pad)?;
        }
        names.push(name);
    }

    if !seen.contains(MANIFEST_NAME) {
        return Err(BackupError::BadManifest("归档缺少 manifest.json"));
    }
    Ok(names)
}

// ---------------------------------------------------------------------------
// manifest / staged 校验
// ---------------------------------------------------------------------------

/// 解析并全字段校验 manifest。
pub fn parse_manifest(bytes: &[u8]) -> BackupResult<BackupManifest> {
    let m: BackupManifest =
        serde_json::from_slice(bytes).map_err(|_| BackupError::BadManifest("manifest JSON 无法解析"))?;
    if m.format != BACKUP_FORMAT {
        return Err(BackupError::BadManifest("format 必须是 homeitem-backup"));
    }
    if m.format_version == 0 {
        return Err(BackupError::BadManifest("formatVersion 必须是正整数"));
    }
    if m.format_version > SUPPORTED_FORMAT_VERSION {
        return Err(BackupError::FormatTooNew(m.format_version));
    }
    if m.schema_user_version < 0 {
        return Err(BackupError::BadManifest("schemaUserVersion 不能为负"));
    }
    let _ = parse_created_at(&m.created_at)?;
    if m.app_version.trim().is_empty() {
        return Err(BackupError::BadManifest("appVersion 不能为空"));
    }
    if m.db.path != DB_ARCHIVE_PATH {
        return Err(BackupError::BadManifest("db.path 必须是 db/homeitem.db"));
    }
    if !is_sha256_hex(&m.db.sha256) {
        return Err(BackupError::BadManifest("db.sha256 格式错误"));
    }
    if m.attachments.count != m.attachments.entries.len() {
        return Err(BackupError::BadManifest("attachments.count 与 entries 不一致"));
    }
    let mut total = 0u64;
    for entry in &m.attachments.entries {
        validate_archive_path(&entry.path)?;
        if !entry.path.starts_with("attachments/") {
            return Err(BackupError::BadManifest("附件路径前缀错误"));
        }
        if !is_sha256_hex(&entry.sha256) {
            return Err(BackupError::BadManifest("附件 sha256 格式错误"));
        }
        total = total.saturating_add(entry.size_bytes);
    }
    if total != m.attachments.total_bytes {
        return Err(BackupError::BadManifest("attachments.totalBytes 与 entries 不一致"));
    }
    let counts = &m.counts;
    if [
        counts.entities,
        counts.locations,
        counts.tags,
        counts.entity_fields,
        counts.attachments,
        counts.maintenance,
        counts.notifiers,
        counts.users,
        counts.groups,
        counts.invitations,
    ]
    .iter()
    .any(|&v| v < 0)
    {
        return Err(BackupError::BadManifest("counts 含负值"));
    }
    Ok(m)
}

/// 判断备份是否来自更新的数据库 schema。
///
/// 架构裁决 C（A/B 分层）：manifest v1 仍可解析、校验和仍可验、摘要仍可展示，
/// 因此 preview 用此判定给出 `compatible=false`；import 用同一判定硬拒。
fn schema_too_new(m: &BackupManifest) -> bool {
    m.schema_user_version > migrations::count() as i64
}

/// 对 staging 中的 DB 与附件逐项复算 SHA-256，并检查 integrity_check/user_version。
pub fn validate_staged(staging: &Path, manifest: &BackupManifest) -> BackupResult<()> {
    let checked = (|| -> BackupResult<()> {
        let bytes = fs::read(staging.join(MANIFEST_NAME))?;
        let parsed = parse_manifest(&bytes)?;
        if parsed.format_version != manifest.format_version
            || parsed.schema_user_version != manifest.schema_user_version
        {
            return Err(BackupError::BadManifest("manifest 内容不一致"));
        }

        let db_path = staging.join(&parsed.db.path);
        let db_size = fs::metadata(&db_path)?.len();
        if db_size != parsed.db.size_bytes {
            return Err(BackupError::ChecksumMismatch("db size mismatch".into()));
        }
        let db_sha = sha256_file(&db_path)?;
        if db_sha != parsed.db.sha256 {
            return Err(BackupError::ChecksumMismatch("db sha256 mismatch".into()));
        }

        let conn = Connection::open(&db_path)?;
        let user_version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if user_version != parsed.schema_user_version {
            return Err(BackupError::BadManifest("schemaUserVersion 与快照库不一致"));
        }
        let integrity: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
        if integrity != "ok" {
            return Err(BackupError::BadManifest("快照库 integrity_check 未通过"));
        }
        drop(conn);

        for entry in &parsed.attachments.entries {
            validate_archive_path(&entry.path)?;
            let path = staging.join(&entry.path);
            let size = fs::metadata(&path)?.len();
            if size != entry.size_bytes {
                return Err(BackupError::ChecksumMismatch(format!("size mismatch: {}", entry.path)));
            }
            let sha = sha256_file(&path)?;
            if sha != entry.sha256 {
                return Err(BackupError::ChecksumMismatch(format!("sha256 mismatch: {}", entry.path)));
            }
        }
        Ok(())
    })();

    // staging 完全由客户端归档展开而来：缺文件/打不开/快照库损坏属于畸形包，
    // 不应被当作服务端 5xx；真正的校验不符仍走 CHECKSUM_MISMATCH。
    checked.map_err(|e| match e {
        BackupError::Io(_) => BackupError::BadManifest("包内文件缺失或不可读"),
        BackupError::Db(_) => BackupError::BadManifest("快照库无法打开或校验失败"),
        other => other,
    })
}

fn count_rows(conn: &Connection, sql: &str) -> BackupResult<i64> {
    Ok(conn.query_row(sql, [], |r| r.get(0))?)
}

/// 从快照库读取 manifest 的 10 项统计。
pub fn counts_from_db(conn: &Connection) -> BackupResult<EntityCounts> {
    Ok(EntityCounts {
        entities: count_rows(conn, "SELECT COUNT(*) FROM entities")?,
        locations: count_rows(conn, "SELECT COUNT(*) FROM entity_types WHERE is_location = 1")?,
        tags: count_rows(conn, "SELECT COUNT(*) FROM tags")?,
        entity_fields: count_rows(conn, "SELECT COUNT(*) FROM entity_fields")?,
        attachments: count_rows(conn, "SELECT COUNT(*) FROM attachments")?,
        maintenance: count_rows(conn, "SELECT COUNT(*) FROM maintenance_entries")?,
        notifiers: count_rows(conn, "SELECT COUNT(*) FROM notifiers")?,
        users: count_rows(conn, "SELECT COUNT(*) FROM users")?,
        groups: count_rows(conn, "SELECT COUNT(*) FROM groups")?,
        invitations: count_rows(conn, "SELECT COUNT(*) FROM group_invitations")?,
    })
}

/// 判断目标库是否只有 setup 播种基线。
///
/// 基线由 `users::setup_owner` + `taxonomy::seed_defaults` 决定：
/// 1 owner（is_superuser=1）、1 group、1 user_groups(role=owner)、
/// 2 个默认 entity_types；`db::init` 只建表不写 `app_settings`。
/// 任何额外成员、组、设置键或业务行都判为非空，避免邀请已消费后
/// 「看似空库」却静默覆盖成员。
fn target_is_empty(conn: &Connection) -> BackupResult<bool> {
    let rows: i64 = conn.query_row(
        "SELECT
           (SELECT COUNT(*) FROM entities) +
           (SELECT COUNT(*) FROM tags) +
           (SELECT COUNT(*) FROM attachments) +
           (SELECT COUNT(*) FROM maintenance_entries) +
           (SELECT COUNT(*) FROM notifiers) +
           (SELECT COUNT(*) FROM group_invitations) +
           ABS((SELECT COUNT(*) FROM entity_types) - 2) +
           MAX(0, (SELECT COUNT(*) FROM users) - 1) +
           MAX(0, (SELECT COUNT(*) FROM groups) - 1) +
           MAX(0, (SELECT COUNT(*) FROM user_groups) - 1) +
           (SELECT COUNT(*) FROM user_groups WHERE role <> 'owner') +
           (SELECT COUNT(*) FROM users WHERE is_superuser <> 1) +
           (SELECT COUNT(*) FROM app_settings) AS user_data_rows",
        [],
        |r| r.get(0),
    )?;
    Ok(rows == 0)
}

// ---------------------------------------------------------------------------
// 在线快照 / 目录复制 / 原子恢复
// ---------------------------------------------------------------------------

/// 用 SQLite online backup API 取得 WAL 一致快照（不使用文件复制）。
pub fn snapshot_db(pool: &Pool, dest: &Path) -> BackupResult<()> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    let src = pool.get()?;
    let mut dst = Connection::open(dest)?;
    Backup::new(&src, &mut dst)?.run_to_completion(100, Duration::from_millis(10), None)?;
    drop(dst);
    tracing::info!(path = %dest.display(), "backup snapshot completed");
    Ok(())
}

fn valid_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment != "."
        && segment != ".."
        && !segment.contains('/')
        && !segment.contains('\\')
        && !segment.contains('\0')
        && !segment.chars().any(char::is_control)
}

/// 递归复制 upload_dir，并同时记录归档内路径的 size + SHA-256。
fn collect_attachments(
    src: &Path,
    dst: &Path,
    archive_rel: &str,
    out: &mut BTreeMap<String, AttachmentChecksum>,
) -> BackupResult<()> {
    fs::create_dir_all(dst)?;
    if !src.exists() {
        return Ok(());
    }
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !valid_segment(&name) {
            return Err(BackupError::ExportFailed(format!("非法附件路径段: {name}")));
        }
        let rel = format!("{archive_rel}/{name}");
        validate_archive_path(&rel)?;
        let kind = entry.file_type()?;
        if kind.is_dir() {
            collect_attachments(&entry.path(), &dst.join(&name), &rel, out)?;
        } else if kind.is_file() {
            let target = dst.join(&name);
            fs::copy(entry.path(), &target)?;
            let size = fs::metadata(&target)?.len();
            let sha = sha256_file(&target)?;
            out.insert(rel.clone(), AttachmentChecksum {
                path: rel.clone(),
                size_bytes: size,
                sha256: sha,
            });
        }
        // 符号链接等非普通文件直接跳过，不跟随到 uploads 之外。
    }
    Ok(())
}

/// 导出端对账：快照 DB 中每个 attachment.path 必须在 staging 中存在且校验一致。
fn reconcile_attachments(staging: &Path, checksums: &BTreeMap<String, AttachmentChecksum>) -> BackupResult<()> {
    let conn = Connection::open(staging.join(DB_ARCHIVE_PATH))?;
    let mut stmt = conn.prepare("SELECT path FROM attachments")?;
    let paths = stmt
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    for rel in paths {
        let archive_path = format!("{ATTACH_DIR}/{rel}");
        validate_archive_path(&archive_path)
            .map_err(|_| BackupError::ExportFailed(format!("附件路径不合法: {rel}")))?;
        let recorded = checksums
            .get(&archive_path)
            .ok_or_else(|| BackupError::ExportFailed(format!("附件文件缺失: {rel}")))?;
        let full = staging.join(&archive_path);
        let size = fs::metadata(&full)?.len();
        let sha = sha256_file(&full)?;
        if size != recorded.size_bytes || sha != recorded.sha256 {
            return Err(BackupError::ExportFailed(format!("附件校验失败: {rel}")));
        }
    }
    Ok(())
}

fn backup_filename(app_version: &str) -> String {
    let safe_version: String = app_version
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' { c } else { '_' })
        .collect();
    format!(
        "homeitem-backup-{}-{safe_version}.tar.gz",
        Utc::now().format("%Y%m%d-%H%M%S")
    )
}

fn export_blocking(pool: &Pool, config: &Config) -> BackupResult<(PathBuf, String)> {
    let root = tmp_root(config);
    fs::create_dir_all(&root)?;
    let id = Uuid::new_v4();
    let staging = root.join(format!("export-{id}"));
    let archive = root.join(format!("export-{id}.tar.gz"));

    let result = (|| -> BackupResult<(PathBuf, String)> {
        fs::create_dir_all(staging.join(BACKUP_DIR))?;
        fs::create_dir_all(staging.join(ATTACH_DIR))?;
        let db_snapshot = staging.join(DB_ARCHIVE_PATH);
        snapshot_db(pool, &db_snapshot)?;

        let mut checksums = BTreeMap::new();
        collect_attachments(
            &config.upload_dir,
            &staging.join(ATTACH_DIR),
            ATTACH_DIR,
            &mut checksums,
        )?;
        reconcile_attachments(&staging, &checksums)?;

        let conn = Connection::open(&db_snapshot)?;
        let counts = counts_from_db(&conn)?;
        let schema_user_version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        drop(conn);

        let db_size = fs::metadata(&db_snapshot)?.len();
        let db_sha = sha256_file(&db_snapshot)?;
        let created_at = Utc::now().to_rfc3339();
        let total_bytes = checksums.values().map(|e| e.size_bytes).sum();
        let manifest = BackupManifest {
            format: BACKUP_FORMAT.to_string(),
            format_version: SUPPORTED_FORMAT_VERSION,
            created_at: created_at.clone(),
            app_version: common::APP_VERSION.to_string(),
            schema_user_version,
            db: DbFileInfo {
                path: DB_ARCHIVE_PATH.to_string(),
                size_bytes: db_size,
                sha256: db_sha,
            },
            attachments: AttachmentIndex {
                count: checksums.len(),
                total_bytes,
                entries: checksums.into_values().collect(),
            },
            counts,
        };
        fs::write(
            staging.join(MANIFEST_NAME),
            serde_json::to_vec_pretty(&manifest)?,
        )?;

        let compressed = {
            let mut file = File::create(&archive)?;
            pack_archive(&mut file, &staging, &manifest)?
        };
        let limit = mib(config.max_backup_mb);
        if compressed > limit {
            return Err(BackupError::TooLarge(compressed));
        }
        Ok((archive.clone(), backup_filename(&manifest.app_version)))
    })();

    cleanup_path(&staging);
    if result.is_err() {
        cleanup_path(&archive);
    }
    result
}

/// 按固定顺序打包：DB → attachments（按路径排序）→ manifest.json（最后）。
pub fn pack_archive(out: &mut impl Write, staging: &Path, manifest: &BackupManifest) -> BackupResult<u64> {
    let mut counter = CountingWriter::new(out);
    let mtime = parse_created_at(&manifest.created_at)
        .map(|dt| dt.timestamp().max(0) as u64)
        .unwrap_or(0);
    {
        let mut encoder = GzEncoder::new(&mut counter, Compression::default());
        write_tar_entry_from_path(&mut encoder, DB_ARCHIVE_PATH, &staging.join(DB_ARCHIVE_PATH), mtime)?;

        let mut entries = manifest.attachments.entries.clone();
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        for entry in &entries {
            validate_archive_path(&entry.path)?;
            write_tar_entry_from_path(
                &mut encoder,
                &entry.path,
                &staging.join(&entry.path),
                mtime,
            )?;
        }
        write_tar_entry(
            &mut encoder,
            MANIFEST_NAME,
            &serde_json::to_vec_pretty(manifest)?,
            mtime,
        )?;
        finish_tar(&mut encoder)?;
        encoder.finish()?;
    }
    Ok(counter.written)
}

/// 按 HTTP 状态分级记录备份操作失败：5xx 用 error，预期拒绝用 warn。
fn log_failure(op: &'static str, err: &AppError) {
    let status = err.status().as_u16();
    if status >= 500 {
        tracing::error!(op = op, code = err.code(), error = %err, "backup operation failed");
    } else {
        tracing::warn!(op = op, code = err.code(), error = %err, "backup request rejected");
    }
}

/// 导出完整备份。持有 gate 写锁，返回临时归档路径与下载文件名。
pub async fn create_backup(
    gate: &BackupGate,
    pool: &Pool,
    config: &Config,
) -> AppResult<(PathBuf, String)> {
    let _guard = try_write(gate)?;
    let pool = pool.clone();
    let config = config.clone();
    match tokio::task::spawn_blocking(move || export_blocking(&pool, &config)).await {
        Ok(Ok(result)) => Ok(result),
        Ok(Err(e)) => {
            let app = AppError::from(e);
            log_failure("backup.export", &app);
            Err(app)
        }
        Err(e) => {
            let app = AppError::Internal(format!("export task join: {e}"));
            log_failure("backup.export", &app);
            Err(app)
        }
    }
}

fn preview_blocking(config: &Config, archive: &Path) -> BackupResult<BackupPreviewOut> {
    let limits = budget(config);
    let size = fs::metadata(archive)?.len();
    if size > limits.max_compressed {
        return Err(BackupError::TooLarge(size));
    }
    let root = tmp_root(config);
    fs::create_dir_all(&root)?;
    let staging = root.join(format!("preview-{}", Uuid::new_v4()));
    let result = (|| -> BackupResult<BackupPreviewOut> {
        unpack_checked(File::open(archive)?, &staging, limits)?;
        let bytes = fs::read(staging.join(MANIFEST_NAME))?;
        let manifest = parse_manifest(&bytes)?;
        validate_staged(&staging, &manifest)?;

        let mut warnings = Vec::new();
        if manifest.app_version != common::APP_VERSION {
            warnings.push(format!(
                "备份来自不同应用版本（{} → {}），恢复后请检查数据",
                manifest.app_version,
                common::APP_VERSION
            ));
        }
        if manifest.counts.attachments != manifest.attachments.entries.len() as i64 {
            warnings.push("备份内存在未被数据库引用的附件文件，恢复后仍会保留".to_string());
        }
        if schema_too_new(&manifest) {
            warnings.push(format!(
                "备份来自更新的数据库版本（schema {} > 当前 {}），无法直接恢复",
                manifest.schema_user_version,
                migrations::count()
            ));
        }
        let compatible = !schema_too_new(&manifest);
        Ok(BackupPreviewOut {
            format: manifest.format,
            format_version: manifest.format_version,
            created_at: manifest.created_at,
            app_version: manifest.app_version,
            schema_user_version: manifest.schema_user_version,
            size_bytes: manifest.db.size_bytes.saturating_add(manifest.attachments.total_bytes),
            counts: manifest.counts,
            compatible,
            warnings,
            checksum_verified: true,
        })
    })();
    cleanup_path(&staging);
    result
}

/// 只读预览：解包、校验后立即删除临时目录，不触碰生产库/uploads，也不取闸门。
pub async fn preview_backup(config: &Config, archive: &Path) -> AppResult<BackupPreviewOut> {
    let config = config.clone();
    let archive = archive.to_path_buf();
    match tokio::task::spawn_blocking(move || preview_blocking(&config, &archive)).await {
        Ok(Ok(out)) => Ok(out),
        Ok(Err(e)) => {
            let app = AppError::from(e);
            log_failure("backup.preview", &app);
            Err(app)
        }
        Err(e) => {
            let app = AppError::Internal(format!("preview task join: {e}"));
            log_failure("backup.preview", &app);
            Err(app)
        }
    }
}

fn rename_with_retry(from: &Path, to: &Path) -> BackupResult<()> {
    let mut last = None;
    for _ in 0..3 {
        match fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last = Some(e);
                thread::sleep(Duration::from_millis(50));
            }
        }
    }
    Err(BackupError::Io(last.unwrap_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::Other, "rename failed")
    })))
}

fn rollback_uploads(config: &Config, hold_uploads: &Path) -> BackupResult<()> {
    if hold_uploads.exists() {
        if config.upload_dir.exists() {
            fs::remove_dir_all(&config.upload_dir)?;
        }
        rename_with_retry(hold_uploads, &config.upload_dir)?;
    }
    Ok(())
}

fn table_columns(conn: &Connection, schema: &str, table: &str) -> BackupResult<Vec<String>> {
    let sql = format!("PRAGMA {schema}.table_info(\"{table}\")");
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], |row| row.get::<_, String>(1))?;
    rows.collect::<Result<Vec<_>, _>>().map_err(BackupError::Db)
}

/// `ATTACH` + 单事务覆盖 14 张表；token_version +1；user_version 同事务更新。
fn restore_tables(conn: &mut Connection, staged_db: &Path, manifest: &BackupManifest) -> BackupResult<()> {
    let escaped = staged_db.to_string_lossy().replace('\'', "''");
    conn.execute_batch(&format!("ATTACH DATABASE '{escaped}' AS restore;"))?;

    let result = (|| -> BackupResult<()> {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        // 14 张表有外键与自引用；延迟约束检查到 COMMIT，避免逐表排序踩约束。
        tx.execute_batch("PRAGMA defer_foreign_keys = ON;")?;
        for table in RESTORE_TABLES {
            let main_cols = table_columns(&tx, "main", table)?;
            let restore_cols = table_columns(&tx, "restore", table)?;
            if main_cols.is_empty() || main_cols != restore_cols {
                return Err(BackupError::BadManifest("备份库表结构与当前库不一致"));
            }
            let cols = main_cols
                .iter()
                .map(|c| format!("\"{c}\""))
                .collect::<Vec<_>>()
                .join(", ");
            tx.execute(&format!("DELETE FROM main.\"{table}\""), [])?;
            tx.execute(
                &format!(
                    "INSERT INTO main.\"{table}\" ({cols}) SELECT {cols} FROM restore.\"{table}\""
                ),
                [],
            )?;
        }
        tx.execute("UPDATE main.users SET token_version = token_version + 1", [])?;
        tx.pragma_update(Some("main"), "user_version", manifest.schema_user_version)?;
        tx.commit()?;
        Ok(())
    })();

    if let Err(e) = conn.execute_batch("DETACH DATABASE restore;") {
        tracing::warn!(error = %e, "detach restore database failed");
    }
    if result.is_ok() {
        tracing::info!(op = "backup.restore", "database transaction committed");
    }
    result
}

fn restore_blocking(pool: &Pool, config: &Config, archive: &Path) -> BackupResult<BackupRestoreOut> {
    let limits = budget(config);
    let size = fs::metadata(archive)?.len();
    if size > limits.max_compressed {
        return Err(BackupError::TooLarge(size));
    }

    let root = tmp_root(config);
    fs::create_dir_all(&root)?;
    let id = Uuid::new_v4();
    let staging = root.join(format!("import-{id}"));
    let hold_dir = root.join(format!("hold-{id}"));

    let result = (|| -> BackupResult<BackupRestoreOut> {
        unpack_checked(File::open(archive)?, &staging, limits)?;
        let bytes = fs::read(staging.join(MANIFEST_NAME))?;
        let manifest = parse_manifest(&bytes)?;
        validate_staged(&staging, &manifest)?;
        // 裁决 C：preview 放宽不影响 import，未来 schema 仍硬拒。
        if schema_too_new(&manifest) {
            return Err(BackupError::SchemaTooNew(manifest.schema_user_version));
        }

        let mut conn = pool.get()?;
        if !target_is_empty(&conn)? {
            return Err(BackupError::TargetNotEmpty);
        }

        // uploads 与 DB 同盘优先（staging/hold 都建在 db_path.parent 下）。
        let hold_uploads = hold_dir.join("uploads");
        fs::create_dir_all(&hold_dir)?;
        if !config.upload_dir.exists() {
            fs::create_dir_all(&config.upload_dir)?;
        }
        rename_with_retry(&config.upload_dir, &hold_uploads)?;
        let swap_result = (|| -> BackupResult<()> {
            if let Some(parent) = config.upload_dir.parent() {
                fs::create_dir_all(parent)?;
            }
            rename_with_retry(&staging.join(ATTACH_DIR), &config.upload_dir)?;
            restore_tables(&mut conn, &staging.join(DB_ARCHIVE_PATH), &manifest)?;
            Ok(())
        })();
        if let Err(e) = swap_result {
            if let Err(rb) = rollback_uploads(config, &hold_uploads) {
                tracing::error!(error = %rb, op = "backup.restore", "uploads rollback failed");
            }
            tracing::error!(error = %e, op = "backup.restore", "restore failed, data rolled back");
            return Err(if matches!(e, BackupError::TargetNotEmpty) {
                e
            } else {
                BackupError::RestoreFailed(e.to_string())
            });
        }
        Ok(BackupRestoreOut {
            restored_at: Utc::now().to_rfc3339(),
            format_version: manifest.format_version,
            counts: manifest.counts,
            tokens_revoked: true,
            message: "恢复完成，请使用原账号密码重新登录".to_string(),
        })
    })();

    cleanup_path(&staging);
    cleanup_path(&hold_dir);
    result
}

/// 执行恢复。持有 gate 写锁；任一步失败都会回滚 uploads 与 DB 事务。
pub async fn restore_backup(
    gate: &BackupGate,
    pool: &Pool,
    config: &Config,
    archive: &Path,
) -> AppResult<BackupRestoreOut> {
    let _guard = try_write(gate)?;
    let pool = pool.clone();
    let config = config.clone();
    let archive = archive.to_path_buf();
    match tokio::task::spawn_blocking(move || restore_blocking(&pool, &config, &archive)).await {
        Ok(Ok(out)) => Ok(out),
        Ok(Err(e)) => {
            let app = AppError::from(e);
            log_failure("backup.restore", &app);
            Err(app)
        }
        Err(e) => {
            let app = AppError::Internal(format!("restore task join: {e}"));
            log_failure("backup.restore", &app);
            Err(app)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use r2d2_sqlite::SqliteConnectionManager;
    use std::io::Cursor;

    fn test_budget() -> UnpackBudget {
        UnpackBudget {
            max_compressed: 16 * 1024 * 1024,
            max_uncompressed: 32 * 1024 * 1024,
            max_entries: MAX_ENTRIES,
        }
    }

    fn make_archive(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        for (name, data) in entries {
            write_tar_entry(&mut encoder, name, data, 1_700_000_000).unwrap();
        }
        finish_tar(&mut encoder).unwrap();
        encoder.finish().unwrap()
    }

    fn test_manifest() -> BackupManifest {
        BackupManifest {
            format: BACKUP_FORMAT.to_string(),
            format_version: SUPPORTED_FORMAT_VERSION,
            created_at: "2026-12-15T08:30:00Z".to_string(),
            app_version: common::APP_VERSION.to_string(),
            schema_user_version: migrations::count() as i64,
            db: DbFileInfo {
                path: DB_ARCHIVE_PATH.to_string(),
                size_bytes: 0,
                sha256: "0".repeat(SHA_HEX_LEN),
            },
            attachments: AttachmentIndex {
                count: 0,
                total_bytes: 0,
                entries: Vec::new(),
            },
            counts: EntityCounts::default(),
        }
    }

    #[test]
    fn tar_header_checksum_is_independently_parseable() {
        let mut out = Vec::new();
        write_tar_header(&mut out, "manifest.json", 123, 1_700_000_000).unwrap();
        assert_eq!(out.len(), TAR_BLOCK);
        let mut blanked = out.clone();
        blanked[148..156].fill(b' ');
        let expected: u64 = blanked.iter().map(|&b| b as u64).sum();
        assert_eq!(parse_octal(&out[148..156]).unwrap(), expected);
        assert_eq!(header_checksum(&out).unwrap(), expected);
        assert_eq!(&out[257..263], b"ustar\0");
        assert_eq!(out[156], b'0');
        assert_eq!(&out[124..136], b"00000000173\0");
        finish_tar(&mut out).unwrap();
        assert_eq!(out.len(), TAR_BLOCK * 3);
    }

    #[test]
    fn tar_roundtrip_preserves_bytes() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("db")).unwrap();
        fs::create_dir_all(dir.path().join("attachments/ent")).unwrap();
        fs::write(dir.path().join(DB_ARCHIVE_PATH), b"fake sqlite snapshot").unwrap();
        fs::write(dir.path().join("attachments/ent/a.jpg"), vec![7u8; 1_200]).unwrap();

        let mut manifest = test_manifest();
        manifest.attachments.entries.push(AttachmentChecksum {
            path: "attachments/ent/a.jpg".to_string(),
            size_bytes: 1_200,
            sha256: sha256_hex(&vec![7u8; 1_200]),
        });
        manifest.attachments.count = 1;
        manifest.attachments.total_bytes = 1_200;
        let packed = {
            let mut out = Vec::new();
            let bytes = pack_archive(&mut out, dir.path(), &manifest).unwrap();
            assert_eq!(bytes, out.len() as u64);
            assert_eq!(&out[..2], &[0x1f, 0x8b]);
            out
        };

        let unpacked = tempfile::tempdir().unwrap();
        let names = unpack_archive(Cursor::new(packed), unpacked.path(), test_budget()).unwrap();
        assert_eq!(names.len(), 3);
        assert_eq!(names.last().unwrap(), MANIFEST_NAME);
        assert_eq!(
            fs::read(unpacked.path().join(DB_ARCHIVE_PATH)).unwrap(),
            b"fake sqlite snapshot"
        );
        assert_eq!(
            fs::read(unpacked.path().join("attachments/ent/a.jpg")).unwrap(),
            vec![7u8; 1_200]
        );
    }

    #[test]
    fn unpack_rejects_traversal_absolute_drive_duplicate_and_budget() {
        let cases: Vec<(&str, Vec<u8>)> = vec![
            ("../escape", b"x".to_vec()),
            ("/abs/path", b"x".to_vec()),
            ("C:\\x", b"x".to_vec()),
            ("attachments/a\\b", b"x".to_vec()),
        ];
        for (name, data) in cases {
            let archive = make_archive(&[(name, &data)]);
            let dir = tempfile::tempdir().unwrap();
            let err = unpack_archive(Cursor::new(archive), dir.path(), test_budget()).unwrap_err();
            assert!(matches!(err, BackupError::UnsafePath(_)), "{name}: {err}");
            assert!(!dir.path().parent().unwrap().join("escape").exists());
        }

        let data = b"x".to_vec();
        let archive = make_archive(&[
            ("manifest.json", b"{}".as_slice()),
            ("db/homeitem.db", &data),
            ("db/homeitem.db", &data),
        ]);
        let dir = tempfile::tempdir().unwrap();
        assert!(matches!(
            unpack_archive(Cursor::new(archive), dir.path(), test_budget()).unwrap_err(),
            BackupError::UnsafePath(_)
        ));

        let big = vec![9u8; 2_048];
        let archive = make_archive(&[("manifest.json", b"{}".as_slice()), ("db/homeitem.db", &big)]);
        let dir = tempfile::tempdir().unwrap();
        let tiny = UnpackBudget {
            max_compressed: 1024 * 1024,
            max_uncompressed: 1_024,
            max_entries: 10,
        };
        assert!(matches!(
            unpack_archive(Cursor::new(archive), dir.path(), tiny).unwrap_err(),
            BackupError::TooLarge(_)
        ));
    }

    fn setup_db(path: &Path) -> r2d2::Pool<SqliteConnectionManager> {
        let manager = SqliteConnectionManager::file(path).with_init(|c| {
            c.execute_batch("PRAGMA foreign_keys = ON; PRAGMA journal_mode = WAL;")
        });
        let pool = r2d2::Pool::builder().max_size(1).build(manager).unwrap();
        migrations::run(&pool).unwrap();
        pool
    }

    fn seed_all_tables(conn: &Connection) {
        conn.execute_batch(
            "INSERT INTO app_settings(key,value) VALUES('currency','CNY');
             INSERT INTO groups(id,name,currency,created_at,updated_at) VALUES('g1','家庭','CNY','2026-01-01T00:00:00Z','2026-01-01T00:00:00Z');
             INSERT INTO users(id,name,email,password_hash,is_superuser,activated_on,created_at,updated_at,token_version)
               VALUES('u1','owner','o@example.com','hash',1,'2026-01-01T00:00:00Z','2026-01-01T00:00:00Z','2026-01-01T00:00:00Z',3);
             INSERT INTO user_groups(user_id,group_id,role) VALUES('u1','g1','owner');
             INSERT INTO group_invitations(id,group_id,token,role,email,created_at,expires_at)
               VALUES('i1','g1','tok','user','a@example.com','2026-01-01T00:00:00Z',NULL);
             INSERT INTO entity_types(id,group_id,name,description,icon,is_location,created_at,updated_at)
               VALUES('t1','g1','电视','','',0,'2026-01-01T00:00:00Z','2026-01-01T00:00:00Z');
             INSERT INTO entities(id,group_id,name,entity_type_id,import_ref,created_at,updated_at)
               VALUES('e1','g1','客厅电视','t1','e1','2026-01-01T00:00:00Z','2026-01-01T00:00:00Z');
             INSERT INTO tags(id,group_id,name,created_at,updated_at)
               VALUES('tag1','g1','贵重','2026-01-01T00:00:00Z','2026-01-01T00:00:00Z');
             INSERT INTO entity_tags(entity_id,tag_id) VALUES('e1','tag1');
             INSERT INTO entity_fields(id,entity_id,name,type,text_value,time_value)
               VALUES('f1','e1','购买日','time','','2026-02-03T10:00');
             INSERT INTO attachments(id,entity_id,type,file_name,path,mime_type,size_bytes,created_at,updated_at)
               VALUES('a1','e1','photo','照片.jpg','e1/a1.jpg','image/jpeg',12,'2026-01-01T00:00:00Z','2026-01-01T00:00:00Z');
             INSERT INTO maintenance_entries(id,entity_id,name,created_at,updated_at)
               VALUES('m1','e1','保养','2026-01-01T00:00:00Z','2026-01-01T00:00:00Z');
             INSERT INTO notifiers(id,group_id,name,kind,target,created_at,updated_at)
               VALUES('n1','g1','邮件','email','a@example.com','2026-01-01T00:00:00Z','2026-01-01T00:00:00Z');
             INSERT INTO notification_log(id,notifier_id,dedupe_key,sent_at)
               VALUES('log1','n1','key','2026-01-01T00:00:00Z');",
        )
        .unwrap();
    }

    #[test]
    fn restore_roundtrip_covers_all_tables_and_increments_token_version() {
        let dir = tempfile::tempdir().unwrap();
        let staged_path = dir.path().join("staged.db");
        let main_path = dir.path().join("main.db");
        let staged_pool = setup_db(&staged_path);
        {
            let conn = staged_pool.get().unwrap();
            seed_all_tables(&conn);
        }
        drop(staged_pool);
        let main_pool = setup_db(&main_path);
        let manifest = test_manifest();

        {
            let mut conn = main_pool.get().unwrap();
            restore_tables(&mut conn, &staged_path, &manifest).unwrap();
            for table in RESTORE_TABLES {
                let expected: i64 = {
                    let staged = Connection::open(&staged_path).unwrap();
                    staged.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0)).unwrap()
                };
                let actual: i64 = conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0)).unwrap();
                assert_eq!(actual, expected, "table {table}");
            }
            let tv: i64 = conn.query_row("SELECT token_version FROM users WHERE id='u1'", [], |r| r.get(0)).unwrap();
            assert_eq!(tv, 4, "token_version must be incremented once");
            let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
            assert_eq!(version, manifest.schema_user_version);
        }
        drop(main_pool);
    }

    #[test]
    fn manifest_requires_known_format_and_rejects_future_versions() {
        let mut m = test_manifest();
        let bytes = serde_json::to_vec(&m).unwrap();
        assert_eq!(parse_manifest(&bytes).unwrap().format_version, 1);

        m.format_version = SUPPORTED_FORMAT_VERSION + 1;
        let err = parse_manifest(&serde_json::to_vec(&m).unwrap()).unwrap_err();
        assert!(matches!(err, BackupError::FormatTooNew(2)));

        m.format_version = 1;
        m.schema_user_version = migrations::count() as i64 + 1;
        let parsed = parse_manifest(&serde_json::to_vec(&m).unwrap()).unwrap();
        assert_eq!(parsed.schema_user_version, migrations::count() as i64 + 1);
        assert!(schema_too_new(&parsed));
    }
}
