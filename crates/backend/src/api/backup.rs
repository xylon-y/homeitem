//! 备份导出 / 预览 / 恢复路由。三个端点均仅 owner 可访问。

use std::path::PathBuf;

use common::dto::{BackupPreviewOut, BackupRestoreOut};
use common::GroupRole;
use salvo::http::body::ResBody;
use salvo::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE};
use salvo::http::{ParseError, StatusCode};
use salvo::writing::Json;
use uuid::Uuid;

use crate::auth::guard::require_user;
use crate::auth::jwt::AuthUser;
use crate::config::Config;
use crate::db::backup as core;
use crate::error::{AppError, AppResult};
use crate::router;

/// multipart 边界、字段头等额外开销；与文件体积上限分开计算。
const MULTIPART_OVERHEAD: u64 = 1024 * 1024;

/// Salvo 默认 64 KiB secure_max_size 会卡死真实备份；按配置显式放大请求级上限。
fn multipart_limit(max_backup_mb: u64) -> usize {
    let bytes = max_backup_mb
        .saturating_mul(1024)
        .saturating_mul(1024)
        .saturating_add(MULTIPART_OVERHEAD);
    usize::try_from(bytes).unwrap_or(usize::MAX)
}

/// multipart 解析错误分级：体积超限 413，其余格式错误 400。
fn map_form_error(err: ParseError, max_backup_mb: u64) -> AppError {
    if matches!(err, ParseError::PayloadTooLarge) {
        AppError::coded(
            StatusCode::PAYLOAD_TOO_LARGE,
            "BACKUP_TOO_LARGE",
            format!(
                "请求体超过 {} MB 上限（含 1 MiB multipart 开销），未进行解包",
                max_backup_mb.saturating_add(1)
            ),
        )
    } else {
        AppError::coded(
            StatusCode::BAD_REQUEST,
            "INVALID_MULTIPART",
            format!("multipart 解析失败: {err}"),
        )
    }
}

/// 与 notifiers.rs 相同的 owner 口径，但使用 PRD 约定的 OWNER_REQUIRED 码。
pub fn require_owner(auth: &AuthUser) -> AppResult<()> {
    if auth.role != GroupRole::Owner {
        return Err(AppError::coded(
            StatusCode::FORBIDDEN,
            "OWNER_REQUIRED",
            "需要组管理员权限",
        ));
    }
    Ok(())
}

fn tmp_root(config: &Config) -> PathBuf {
    config
        .db_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| std::path::Path::new("."))
        .join(".backup-tmp")
}

/// 读取 multipart 的 `file` 字段到服务端临时文件。
///
/// 大小上限在解包之前检查；FormData 的临时文件在返回时会被销毁，
/// 因此这里先复制到自己的临时目录，确保后续异步解包期间文件仍然有效。
async fn read_upload(
    req: &mut salvo::Request,
    config: &Config,
    require_confirm: bool,
) -> AppResult<PathBuf> {
    let form = req
        .form_data_max_size(multipart_limit(config.max_backup_mb))
        .await
        .map_err(|e| map_form_error(e, config.max_backup_mb))?;
    let file = form.files.get("file").cloned().ok_or_else(|| {
        AppError::coded(StatusCode::BAD_REQUEST, "INVALID_MULTIPART", "缺少 file 字段")
    })?;
    let max_bytes = config.max_backup_mb.saturating_mul(1024).saturating_mul(1024);
    if file.size() > max_bytes {
        return Err(AppError::coded(
            StatusCode::PAYLOAD_TOO_LARGE,
            "BACKUP_TOO_LARGE",
            format!("备份文件超过 {} MB 上限，未进行解包", config.max_backup_mb),
        ));
    }
    if require_confirm {
        let confirm = form.fields.get("confirm").map(String::as_str).unwrap_or_default();
        if confirm != "RESTORE" {
            return Err(AppError::coded(
                StatusCode::BAD_REQUEST,
                "INVALID_MULTIPART",
                "请勾选二次确认后再恢复",
            ));
        }
    }
    let root = tmp_root(config);
    tokio::fs::create_dir_all(&root)
        .await
        .map_err(|e| AppError::Internal(format!("create backup tmp dir: {e}")))?;
    let dest = root.join(format!("upload-{}.tar.gz", Uuid::new_v4()));
    tokio::fs::copy(file.path(), &dest)
        .await
        .map_err(|e| AppError::Internal(format!("save uploaded backup: {e}")))?;
    Ok(dest)
}

/// GET /api/v1/backup/export — 返回 application/gzip 二进制流。
#[salvo::handler]
pub async fn export(
    depot: &mut salvo::Depot,
    req: &mut salvo::Request,
    res: &mut salvo::Response,
) -> Result<(), AppError> {
    let pool = router::pool(depot).clone();
    let config = router::config(depot).clone();
    let auth = require_user(req, &config)?;
    require_owner(&auth)?;

    let (path, filename) = core::create_backup(router::gate(depot), &pool, &config).await?;
    // 不论读取是否成功，都清理临时归档。
    let bytes = tokio::fs::read(&path).await;
    let _ = tokio::fs::remove_file(&path).await;
    let bytes = bytes.map_err(|e| AppError::Internal(format!("read backup archive: {e}")))?;
    let size = bytes.len();

    res.headers_mut().insert(
        CONTENT_TYPE,
        "application/gzip".parse().map_err(|_| AppError::Internal("bad content type".into()))?,
    );
    res.headers_mut().insert(
        CONTENT_DISPOSITION,
        format!("attachment; filename=\"{filename}\"")
            .parse()
            .map_err(|_| AppError::Internal("bad disposition".into()))?,
    );
    res.body(ResBody::Once(salvo::hyper::body::Bytes::from(bytes)));
    tracing::info!(op = "backup.export", user_id = %auth.user_id, bytes = size, result = "ok");
    Ok(())
}

/// POST /api/v1/backup/import/preview — 只读校验并返回摘要。
#[salvo::handler]
pub async fn import_preview(
    depot: &mut salvo::Depot,
    req: &mut salvo::Request,
) -> AppResult<Json<BackupPreviewOut>> {
    let config = router::config(depot).clone();
    let auth = require_user(req, &config)?;
    require_owner(&auth)?;
    // 只读预览也纳入闸门：导出/导入写锁期间返回 409，不并发解包。
    let _gate_guard = core::try_read(router::gate(depot))?;

    let uploaded = read_upload(req, &config, false).await?;
    let result = core::preview_backup(&config, &uploaded).await;
    let _ = tokio::fs::remove_file(&uploaded).await;
    let out = result?;
    tracing::info!(op = "backup.preview", user_id = %auth.user_id, compatible = out.compatible, result = "ok");
    Ok(Json(out))
}

/// POST /api/v1/backup/import — 独立重校验后原子恢复。
#[salvo::handler]
pub async fn import(
    depot: &mut salvo::Depot,
    req: &mut salvo::Request,
) -> AppResult<Json<BackupRestoreOut>> {
    let pool = router::pool(depot).clone();
    let config = router::config(depot).clone();
    let auth = require_user(req, &config)?;
    require_owner(&auth)?;

    let uploaded = read_upload(req, &config, true).await?;
    let result = core::restore_backup(router::gate(depot), &pool, &config, &uploaded).await;
    let _ = tokio::fs::remove_file(&uploaded).await;
    let out = result?;
    tracing::info!(op = "backup.restore", user_id = %auth.user_id, counts = ?out.counts, result = "ok");
    Ok(Json(out))
}
