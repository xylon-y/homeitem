//! 附件上传（multipart）、下载与删除路由。

use salvo::http::ParseError;
use salvo::writing::Json;

use common::dto::ItemAttachment;

use crate::auth::guard::require_user;
use crate::auth::jwt::AuthUser;
use crate::config::Config;
use crate::db::repo::attachments as repo;
use crate::db::{with_read, with_write};
use crate::error::{AppError, AppResult};
use crate::router;

/// multipart 边界、字段头等额外开销，避免 Salvo 默认 64 KiB 限制真实照片。
const MULTIPART_OVERHEAD: usize = 1024 * 1024;

/// Extensions that can carry active browser content. Never accept them.
const DANGEROUS_EXTS: &[&str] = &[
    "html", "htm", "xhtml", "svg", "svgz", "js", "mjs", "cjs", "vbs", "htaccess",
];
/// Fixed, inert MIME types for common attachment extensions. The client's
/// declared `Content-Type` is untrusted and is never stored verbatim.
const SAFE_MIME_BY_EXT: &[(&str, &str)] = &[
    ("png", "image/png"),
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("gif", "image/gif"),
    ("webp", "image/webp"),
    ("bmp", "image/bmp"),
    ("avif", "image/avif"),
    ("pdf", "application/pdf"),
    ("txt", "text/plain"),
    ("md", "text/plain"),
    ("log", "text/plain"),
    ("csv", "text/csv"),
    ("json", "application/json"),
];
/// Declared MIME types that must be rejected outright even for an unknown
/// extension (defence in depth against active content).
const DANGEROUS_MIMES: &[&str] = &[
    "text/html",
    "application/xhtml+xml",
    "image/svg+xml",
    "application/javascript",
    "text/javascript",
    "application/ecmascript",
    "text/vbscript",
];

/// Normalise a client-declared MIME to a fixed safe value based on the file
/// extension. Unknown extensions become `application/octet-stream`; active
/// content is rejected. This prevents stored-XSS via a crafted MIME type.
fn sanitize_upload_mime(file_name: &str, declared: &str) -> AppResult<String> {
    let ext = std::path::Path::new(file_name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if DANGEROUS_EXTS.contains(&ext.as_str()) {
        return Err(AppError::BadRequest("不支持上传该类型文件".into()));
    }
    // A known-safe extension fixes the stored MIME regardless of what the
    // client claimed; the declared type is irrelevant for those bytes.
    if let Some((_, safe)) = SAFE_MIME_BY_EXT.iter().find(|(e, _)| *e == ext) {
        return Ok((*safe).to_string());
    }
    let base = declared.split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
    if DANGEROUS_MIMES.contains(&base.as_str()) {
        return Err(AppError::BadRequest("不支持上传该类型文件".into()));
    }
    Ok("application/octet-stream".to_string())
}

/// Resolve a stored MIME for download. Legacy rows may contain an unsafe
/// value; map anything not on the allow-list to `application/octet-stream`.
fn safe_download_mime(file_name: &str, stored: &str) -> String {
    let ext = std::path::Path::new(file_name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if let Some((_, safe)) = SAFE_MIME_BY_EXT.iter().find(|(e, _)| *e == ext) {
        return (*safe).to_string();
    }
    let base = stored.split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
    if SAFE_MIME_BY_EXT.iter().any(|(_, m)| *m == base) {
        return base;
    }
    "application/octet-stream".to_string()
}

/// POST /api/v1/entities/{id}/attachments — multipart upload.
///
/// Fields: `file` (binary), `type` (photo|manual|warranty|attachment|receipt),
/// `title` (optional text).
///
/// # Errors
/// `NotFound` when the entity is missing; `PayloadTooLarge` over the limit.
#[salvo::handler]
pub async fn upload(
    depot: &mut salvo::Depot,
    req: &mut salvo::Request,
    res: &mut salvo::Response,
) -> Result<(), crate::error::AppError> {
    let pool = router::pool(depot).clone();
    let config = router::config(depot).clone();
    let auth = require_user(req, &config)?;
    // 导出/导入写锁期间不得移动 uploads 目录；非阻塞冲突返回 409。
    let _gate_guard = crate::db::backup::try_read(router::gate(depot))?;
    let entity_id = req.param::<String>("id").unwrap_or_default();

    // Verify entity ownership BEFORE touching the filesystem, so a foreign or
    // non-existent entity cannot leave orphan files or create out-of-tree dirs.
    let (gid, eid) = (auth.group_id.clone(), entity_id.clone());
    let owned = with_read(&pool, move |conn| {
        crate::db::repo::entities::entity_exists(conn, &gid, &eid)
    })
    .await?;
    if !owned {
        return Err(AppError::NotFound("物品不存在".into()));
    }

    let max_bytes: usize = usize::try_from(
        config.max_upload_mb.saturating_mul(1024).saturating_mul(1024),
    )
    .unwrap_or(usize::MAX);
    let form = req
        .form_data_max_size(max_bytes.saturating_add(MULTIPART_OVERHEAD))
        .await
        .map_err(|e| {
            if matches!(e, ParseError::PayloadTooLarge) {
                AppError::PayloadTooLarge(format!("文件超过 {} MB 上限", config.max_upload_mb))
            } else {
                AppError::BadRequest(format!("multipart 解析失败: {e}"))
            }
        })?;

    let file = form
        .files
        .get("file")
        .cloned()
        .ok_or_else(|| AppError::BadRequest("缺少 file 字段".into()))?;
    if file.size() > max_bytes as u64 {
        return Err(AppError::PayloadTooLarge(format!(
            "文件超过 {} MB 上限",
            config.max_upload_mb
        )));
    }
    let kind = form
        .fields
        .get("type")
        .cloned()
        .unwrap_or_else(|| "attachment".into());
    let title = form.fields.get("title").cloned().unwrap_or_default();
    let original_name = file.name().unwrap_or("upload.bin").to_string();
    // Never trust the multipart Content-Type: normalise to a fixed safe MIME
    // derived from the extension, and reject active content outright.
    let declared = file
        .content_type()
        .map(|m| m.to_string())
        .unwrap_or_else(|| "application/octet-stream".into());
    let mime = sanitize_upload_mime(&original_name, &declared)?;

    // move the temp file into our upload dir: {entity_id}/{attachment_id}{ext}
    let attachment_id = uuid::Uuid::new_v4().to_string();
    let ext = std::path::Path::new(&original_name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| format!(".{e}"))
        .unwrap_or_default();
    let rel = format!("{entity_id}/{attachment_id}{ext}");

    // create the entity's upload dir first so safe_join can canonicalize it
    let base = config.upload_dir.join(&entity_id);
    std::fs::create_dir_all(&base)
        .map_err(|e| AppError::Internal(format!("create upload dir: {e}")))?;
    let dst = crate::db::safe_join(&config.upload_dir, &rel)?;
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| AppError::Internal(format!("create upload dir: {e}")))?;
    }
    let is_primary = kind == "photo";
    let size = file.size() as i64;
    std::fs::rename(file.path(), &dst)
        .or_else(|_| std::fs::copy(file.path(), &dst).map(|_| ()))
        .map_err(|e| AppError::Internal(format!("save upload: {e}")))?;

    let (eid, aid, rel2) = (entity_id.clone(), attachment_id.clone(), rel.clone());
    let (kind2, title2, mime2) = (kind.clone(), title.clone(), mime.clone());
    let out = with_write(&pool, move |conn| {
        repo::insert(conn, &aid, &eid, &kind2, &title2, &original_name, &rel2, &mime2, size, is_primary)?;
        repo::find(conn, &eid, &aid)?.ok_or_else(|| AppError::Internal("attachment vanished".into()))
    })
    .await?;
    res.render(Json(out));
    Ok(())
}

/// GET /api/v1/entities/{id}/attachments — list.
///
/// # Errors
/// `Unauthorized`/`NotFound`.
#[salvo::handler]
pub async fn list(
    depot: &mut salvo::Depot,
    req: &mut salvo::Request,
) -> AppResult<Json<Vec<ItemAttachment>>> {
    let pool = router::pool(depot);
    let config = router::config(depot).clone();
    let auth = require_user(req, &config)?;
    let entity_id = req.param::<String>("id").unwrap_or_default();
    let eid = entity_id.clone();
    let exists = with_read(pool, move |conn| {
        crate::db::repo::entities::entity_exists(conn, &auth.group_id, &eid)
    })
    .await?;
    if !exists {
        return Err(AppError::NotFound("物品不存在".into()));
    }
    let list = with_read(pool, move |conn| repo::list(conn, &entity_id)).await?;
    Ok(Json(list))
}

/// GET /api/v1/entities/{id}/attachments/{aid} — download bytes.
///
/// Accepts either a user token or an attachment token (media embedding).
///
/// # Errors
/// `NotFound`/`Unauthorized`.
#[salvo::handler]
pub async fn download(
    depot: &mut salvo::Depot,
    req: &mut salvo::Request,
    res: &mut salvo::Response,
) -> Result<(), crate::error::AppError> {
    let pool = router::pool(depot).clone();
    let config = router::config(depot).clone();
    let auth = require_media(&config, req)?;
    let _gate_guard = crate::db::backup::try_read(router::gate(depot))?;
    let entity_id = req.param::<String>("id").unwrap_or_default();
    let attachment_id = req.param::<String>("aid").unwrap_or_default();

    // Ownership check applies to BOTH token scopes. Attachment (media) tokens
    // carry a signed `gid`; skipping this check allowed cross-tenant IDOR.
    // Also verify *live* membership: a removed member's still-valid token must
    // not keep reading the old group's attachments (download runs on the
    // public router, outside AuthMiddleware's membership check).
    let (gid, uid, eid2, aid2) = (
        auth.group_id.clone(),
        auth.user_id.clone(),
        entity_id.clone(),
        attachment_id.clone(),
    );
    let claimed_tv = auth.token_version;
    let att = with_read(&pool, move |conn| {
        let still_member = crate::db::repo::users::member_role(conn, &gid, &uid)?.is_some();
        let tv_ok = crate::db::repo::users::token_version(conn, &uid)? == claimed_tv;
        if !still_member || !tv_ok || !crate::db::repo::entities::entity_exists(conn, &gid, &eid2)? {
            return Ok(None);
        }
        repo::find(conn, &eid2, &aid2)
    })
    .await?
    .ok_or_else(|| AppError::NotFound("附件不存在".into()))?;

    let full = crate::db::safe_join(&config.upload_dir, &att.path)?;
    let bytes = std::fs::read(&full)
        .map_err(|_| AppError::NotFound("附件文件不可用".into()))?;
    // Serve only fixed, inert MIME types; legacy rows with an unsafe stored
    // value are downgraded to octet-stream rather than rendered as HTML/JS.
    let mime = safe_download_mime(&att.file_name, &att.mime_type);
    // Images render inline in the gallery; every other type is forced to a
    // download so a browser can never execute it in the app's origin.
    let disposition = if mime.starts_with("image/") {
        "inline"
    } else {
        "attachment"
    };
    res.headers_mut().insert(
        salvo::http::header::CONTENT_TYPE,
        mime.parse().map_err(|_| AppError::Internal("bad mime".into()))?,
    );
    res.headers_mut().insert(
        salvo::http::header::CONTENT_DISPOSITION,
        format!("{disposition}; filename=\"{}\"", att.file_name.replace('"', "_"))
            .parse()
            .map_err(|_| AppError::Internal("bad disposition".into()))?,
    );
    res.headers_mut().insert(
        salvo::http::header::X_CONTENT_TYPE_OPTIONS,
        salvo::http::HeaderValue::from_static("nosniff"),
    );
    res.body(salvo::http::body::ResBody::Once(salvo::hyper::body::Bytes::from(bytes)));
    Ok(())
}

/// DELETE /api/v1/entities/{id}/attachments/{aid}.
///
/// # Errors
/// `NotFound`/`Unauthorized`.
#[salvo::handler]
pub async fn delete(
    depot: &mut salvo::Depot,
    req: &mut salvo::Request,
) -> AppResult<Json<serde_json::Value>> {
    let pool = router::pool(depot);
    let config = router::config(depot).clone();
    let auth = require_user(req, &config)?;
    let _gate_guard = crate::db::backup::try_read(router::gate(depot))?;
    let entity_id = req.param::<String>("id").unwrap_or_default();
    let attachment_id = req.param::<String>("aid").unwrap_or_default();

    let (eid, aid) = (entity_id.clone(), attachment_id.clone());
    let rel = with_write(pool, move |conn| {
        if !crate::db::repo::entities::entity_exists(conn, &auth.group_id, &eid)? {
            return Err(AppError::NotFound("物品不存在".into()));
        }
        repo::delete(conn, &eid, &aid)
    })
    .await?;
    let full = crate::db::safe_join(&config.upload_dir, &rel)?;
    if full.exists() {
        let _ = std::fs::remove_file(&full);
    }
    Ok(Json(serde_json::json!({ "ok": true })))
}

/// Media guard helper (attachment token or user token).
fn require_media(config: &Config, req: &salvo::Request) -> AppResult<AuthUser> {
    crate::auth::guard::require_media(req, config)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upload_mime_is_normalised() {
        assert_eq!(sanitize_upload_mime("photo.PNG", "text/html").unwrap(), "image/png");
        assert_eq!(sanitize_upload_mime("manual.pdf", "application/pdf").unwrap(), "application/pdf");
        // Unknown extension is always inert.
        assert!(sanitize_upload_mime("blob.bin", "text/html; charset=utf-8").is_err());
        assert_eq!(sanitize_upload_mime("blob.bin", "image/png").unwrap(), "application/octet-stream");
    }

    #[test]
    fn upload_rejects_active_content() {
        assert!(sanitize_upload_mime("evil.html", "text/plain").is_err());
        assert!(sanitize_upload_mime("evil.svg", "image/png").is_err());
        // A safe extension pins the stored MIME, so a lying client header
        // cannot turn the file into executable content.
        assert_eq!(sanitize_upload_mime("note.txt", "application/javascript").unwrap(), "text/plain");
    }

    #[test]
    fn download_mime_never_returns_html() {
        assert_eq!(safe_download_mime("evil.html", "text/html"), "application/octet-stream");
        assert_eq!(safe_download_mime("a.txt", "text/html"), "text/plain");
        assert_eq!(safe_download_mime("a.png", "application/octet-stream"), "image/png");
    }
}
