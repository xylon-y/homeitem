//! CSV / TSV import & export routes (HomeBox-compatible `HB.*` columns).

use salvo::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE};
use salvo::http::ParseError;
use salvo::writing::Json;
use salvo::Response;

use crate::auth::guard::require_user;
use crate::db::repo::csvio::{self, ExportRow, ImportRow};
use crate::db::{with_read, with_write};
use crate::error::{AppError, AppResult};
use crate::router;

/// multipart 边界、字段头等额外开销，避免 Salvo 默认 64 KiB 限制 CSV 导入。
const MULTIPART_OVERHEAD: usize = 1024 * 1024;

/// Standard export columns (order matters for the file layout).
///
/// 列名以上游**代码**为准（`io_row.go` 的 csv tag + `io_sheet.go` 的
/// `primaryCSVTag`）：日期写 canonical `HB.purchase_date` / `HB.sold_date`，
/// 并携带 `HB.archived` 与 `HB.parent_import_ref`。标签列写 `HB.tags`
/// （上游 `TagString.String()` 用 `"; "`）；导入侧仍兼容旧 `HB.labels`、
/// 上游文档口径的 `HB.label` 与旧日期列名 `HB.purchase_time` / `HB.sold_time`。
const STD_COLS: &[&str] = &[
    "HB.import_ref", "HB.name", "HB.description", "HB.quantity", "HB.min_quantity",
    "HB.asset_id", "HB.insured", "HB.serial_number", "HB.model_number", "HB.manufacturer",
    "HB.notes", "HB.purchase_from", "HB.purchase_price", "HB.purchase_date",
    "HB.lifetime_warranty", "HB.warranty_expires", "HB.warranty_details",
    "HB.sold_to", "HB.sold_price", "HB.sold_date", "HB.sold_notes", "HB.location", "HB.tags",
    "HB.archived", "HB.parent_import_ref",
];

/// UTF-8 BOM so Excel opens the export with the right encoding (中文不乱码)。
/// 与上游导出行为一致；导入侧本就剥 BOM，往返不受影响。
pub(crate) const UTF8_BOM: &[u8] = &[0xEF, 0xBB, 0xBF];

fn date_only(ts: Option<&str>) -> String {
    ts.map(|s| s.chars().take(10).collect::<String>()).unwrap_or_default()
}

/// Guard spreadsheet consumers (Excel / WPS / LibreOffice) against CSV
/// formula injection (CWE-1236, OWASP CSV Injection): a text cell starting
/// with `=`, `+`, `-`, `@`, TAB or CR is written with a leading `'` so the
/// cell is read as literal text. 导入侧 `restore_formula` 对称还原。
///
/// 判定兼容性以上游**代码**为准（`csv_formula.go`）：其 `csvNeedsNeutralizing`
/// 先 `TrimLeft(s, "'")` 剥掉所有前导引号再判触发符，所以用户手打的
/// `'=1+1` 也要补一层引号（`''=1+1`）才能往返无损。上游官方文档页滞后于代码。
/// 只用于文本列；数字列（quantity / price / asset_id）直接走 `to_string`，
/// 因此 `-5` 这类负数金额不会被误伤（与上游 csv_formula 防护口径一致）。
fn escape_formula(value: &str) -> String {
    let trimmed = value.trim_start_matches('\'');
    let dangerous = matches!(
        trimmed.chars().next(),
        Some('=' | '+' | '-' | '@' | '\t' | '\r')
    );
    if dangerous {
        format!("'{value}")
    } else {
        value.to_string()
    }
}

/// Reverse of `escape_formula`：与上游 `restoreCSVCell` 等价 —— 仅当剥掉一层
/// 前导 `'` 后的剩余串（再剥掉所有前导 `'`）仍以触发符开头时，才剥掉一层引号。
/// 于是 `''=1+1` → `'=1+1`，而用户手打的 `'普通文本` 保持不变，往返无损。
fn restore_formula(value: &str) -> String {
    if value.len() > 1 && value.starts_with('\'') {
        let rest = &value[1..];
        let trimmed = rest.trim_start_matches('\'');
        if matches!(
            trimmed.chars().next(),
            Some('=' | '+' | '-' | '@' | '\t' | '\r')
        ) {
            return rest.to_string();
        }
    }
    value.to_string()
}

fn build_csv(rows: &[ExportRow]) -> AppResult<Vec<u8>> {
    // Collect all custom field names so every row has the same columns.
    let mut field_names: Vec<String> = Vec::new();
    for row in rows {
        for (name, _, _) in &row.fields {
            if !field_names.contains(name) {
                field_names.push(name.clone());
            }
        }
    }
    field_names.sort();

    let mut wtr = csv::WriterBuilder::new().from_writer(Vec::new());
    let mut header: Vec<String> = STD_COLS.iter().map(|s| s.to_string()).collect();
    // 类型提示列改用 `HB.type.<name>`：上游 `indexHeaders` 以
    // `HasPrefix(h, "HB.field")`（注意无点号）判定自定义字段，任何
    // `HB.field.*#type` 都会在上游生成垃圾字段；`HB.type.` 不在该前缀内。
    // 值列仍是上游 canonical `HB.field.<name>`（名字本身可含 `#type`）。
    for name in &field_names {
        header.push(format!("HB.field.{name}"));
        header.push(format!("HB.type.{name}"));
    }
    wtr.write_record(&header)
        .map_err(|e| AppError::Internal(format!("csv header: {e}")))?;

    for row in rows {
        let fields: std::collections::HashMap<&str, (&str, &str)> = row
            .fields
            .iter()
            .map(|(k, t, v)| (k.as_str(), (t.as_str(), v.as_str())))
            .collect();
        let mut rec: Vec<String> = vec![
            escape_formula(&if row.import_ref.is_empty() { row.id.clone() } else { row.import_ref.clone() }),
            escape_formula(&row.name),
            escape_formula(&row.description),
            row.quantity.to_string(),
            row.min_quantity.to_string(),
            row.asset_id.to_string(),
            row.insured.to_string(),
            escape_formula(&row.serial_number),
            escape_formula(&row.model_number),
            escape_formula(&row.manufacturer),
            escape_formula(&row.notes),
            escape_formula(&row.purchase_from),
            row.purchase_price.to_string(),
            date_only(row.purchase_date.as_deref()),
            row.lifetime_warranty.to_string(),
            date_only(row.warranty_expires.as_deref()),
            escape_formula(&row.warranty_details),
            escape_formula(&row.sold_to),
            row.sold_price.to_string(),
            date_only(row.sold_date.as_deref()),
            escape_formula(&row.sold_notes),
            escape_formula(&row.location_name),
            escape_formula(&row.tags.join("; ")),
            row.archived.to_string(),
            escape_formula(&row.parent_import_ref),
        ];
        for name in &field_names {
            match fields.get(name.as_str()) {
                Some((kind, value)) => {
                    // 数字/布尔字段值是字面量，不加 `'` 前缀（与标准数字列一致）。
                    if matches!(*kind, "number" | "boolean") {
                        rec.push((*value).to_string());
                    } else {
                        rec.push(escape_formula(value));
                    }
                    rec.push((*kind).to_string());
                }
                None => {
                    rec.push(String::new());
                    rec.push(String::new());
                }
            }
        }
        wtr.write_record(&rec)
            .map_err(|e| AppError::Internal(format!("csv row: {e}")))?;
    }
    let mut out = wtr.into_inner().map_err(|e| AppError::Internal(format!("csv flush: {e}")))?;
    let mut bytes = Vec::with_capacity(out.len() + UTF8_BOM.len());
    bytes.extend_from_slice(UTF8_BOM);
    bytes.append(&mut out);
    Ok(bytes)
}

/// GET /api/v1/entities/export — download all items as HomeBox-compatible CSV.
#[salvo::handler]
pub async fn export(
    depot: &mut salvo::Depot,
    req: &mut salvo::Request,
    res: &mut Response,
) -> AppResult<()> {
    let pool = router::pool(depot);
    let config = router::config(depot);
    let auth = require_user(req, config)?;
    let gid = auth.group_id.clone();
    let rows = with_read(pool, move |conn| csvio::export_rows(conn, &gid)).await?;
    let bytes = build_csv(&rows)?;
    res.headers_mut().insert(
        CONTENT_TYPE,
        "text/csv; charset=utf-8".parse().map_err(|_| AppError::Internal("bad mime".into()))?,
    );
    res.headers_mut().insert(
        CONTENT_DISPOSITION,
        "attachment; filename=\"homeitem-export.csv\""
            .parse()
            .map_err(|_| AppError::Internal("bad disposition".into()))?,
    );
    res.body(salvo::http::body::ResBody::Once(salvo::hyper::body::Bytes::from(bytes)));
    Ok(())
}

/// Detect delimiter by counting commas vs tabs in the first line.
fn detect_delimiter(bytes: &[u8]) -> u8 {
    let first_line = bytes
        .iter()
        .take_while(|&&b| b != b'\n')
        .copied()
        .collect::<Vec<_>>();
    let commas = first_line.iter().filter(|&&b| b == b',').count();
    let tabs = first_line.iter().filter(|&&b| b == b'\t').count();
    if tabs > commas { b'\t' } else { b',' }
}

fn parse_bool(s: &str) -> bool {
    matches!(
        s.trim().to_ascii_lowercase().as_str(),
        "true" | "yes" | "1" | "y" | "t"
    )
}

/// Parse a date cell, accepting the same formats as upstream HomeBox
/// `types.Date`：ISO `YYYY-MM-DD`、美式 `MM/DD/YYYY`、斜杠 `YYYY/MM/DD`
/// 与 RFC3339 时间戳；统一归一化为 RFC3339 存库。歧义格式（美式）的
/// 风险与上游保持一致，不做 locale 区分。
fn parse_date(s: &str) -> Option<String> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    let normalize = |d: chrono::NaiveDate| {
        d.and_hms_opt(0, 0, 0).map(|dt| {
            chrono::DateTime::<chrono::Utc>::from_naive_utc_and_offset(dt, chrono::Utc).to_rfc3339()
        })
    };
    // ISO 时间戳（带时区）优先按 RFC3339 解析。
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(s) {
        return Some(dt.with_timezone(&chrono::Utc).to_rfc3339());
    }
    // 依次尝试三种日期格式；某一种解析失败只影响该格式本身，
    // 不提前返回（`parse_from_str` 要求整串完全匹配）。
    for fmt in ["%Y-%m-%d", "%m/%d/%Y", "%Y/%m/%d"] {
        if let Ok(d) = chrono::NaiveDate::parse_from_str(s, fmt) {
            if let Some(v) = normalize(d) {
                return Some(v);
            }
        }
    }
    None
}

/// 解析浮点列；原值非空但无法解析时产生一条 warning（返回 failed=true）。
fn parse_f64_checked(
    s: &str,
    col: &str,
    row_no: usize,
    warnings: &mut Vec<String>,
) -> (f64, bool) {
    let t = s.trim();
    match t.parse::<f64>() {
        Ok(v) => (v, false),
        Err(_) => {
            let failed = !t.is_empty();
            if failed {
                warnings.push(format!("第 {} 行 {} 无法解析: {t}", row_no + 2, col));
            }
            (0.0, failed)
        }
    }
}

/// 解析资产 ID（允许千分位里的 `-`）；失败时同样产生 warning。
fn parse_asset_id_checked(s: &str, row_no: usize, warnings: &mut Vec<String>) -> i64 {
    let t = s.trim();
    let cleaned = t.replace('-', "");
    match cleaned.parse::<i64>() {
        Ok(v) => v,
        Err(_) => {
            if !t.is_empty() {
                warnings.push(format!("第 {} 行 HB.asset_id 无法解析: {t}", row_no + 2));
            }
            0
        }
    }
}

/// 解析日期列；原值非空但不属于上游四种格式时产生 warning。
fn parse_date_checked(
    s: &str,
    col: &str,
    row_no: usize,
    warnings: &mut Vec<String>,
) -> Option<String> {
    let t = s.trim();
    let parsed = parse_date(t);
    if parsed.is_none() && !t.is_empty() {
        warnings.push(format!("第 {} 行 {} 无法解析: {t}", row_no + 2, col));
    }
    parsed
}

/// 按指定分隔符切标签列表：段内去首尾空白、丢弃空段。
///
/// 上游代码 `parseTagString` → `parseSeparatedString(s, ";")` **只按分号切**，
/// 所以 `HB.tags` / `HB.labels` 必须与之一致（标签名本身可含逗号）。
/// 上游官方文档页仍写逗号，本项目历史导出列 `HB.label` 因此按逗号切，
/// 作为历史文件方言兼容面保留。含分号的标签名上游同样会误切，此处不做转义。
fn split_tag_list_by(v: &str, sep: char) -> Vec<String> {
    v.split(sep)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

/// Parse CSV/TSV bytes into import rows. Returns (rows, warnings).
fn parse_rows(bytes: &[u8]) -> AppResult<(Vec<ImportRow>, Vec<String>)> {
    // Excel's "CSV UTF-8" export prefixes a BOM; without stripping it the
    // first header (`HB.import_ref`) never matches and upsert silently turns
    // into duplicate inserts on every re-import.
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let delim = detect_delimiter(bytes);
    let mut rdr = csv::ReaderBuilder::new()
        .delimiter(delim)
        .flexible(true)
        .from_reader(bytes);
    let headers = rdr
        .headers()
        .map_err(|e| AppError::BadRequest(format!("CSV 表头解析失败: {e}")))?
        .iter()
        // Rust's `trim()` does not remove U+FEFF, so strip it explicitly as
        // a fallback for files where the BOM survived an earlier transform.
        .map(|s| s.trim().trim_start_matches('\u{FEFF}').trim().to_string())
        .collect::<Vec<_>>();

    // 实际出现过的字段名：用于区分「列出现但为空」与「列缺失」，以及识别旧
    // `HB.field.<名>#type` 伴随列（值必须恰为合法类型关键字且同名值列存在）。
    let present_field_names: std::collections::HashSet<String> = headers
        .iter()
        .filter_map(|h| h.strip_prefix("HB.field.").map(|s| s.trim().to_string()))
        .collect();
    let present_typed_names: std::collections::HashSet<String> = headers
        .iter()
        .filter_map(|h| h.strip_prefix("HB.type.").map(|s| s.trim().to_string()))
        .collect();
    let mut unknown_cols: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();

    let mut rows = Vec::new();
    let mut warnings = Vec::new();
    for (idx, record) in rdr.records().enumerate() {
        let record = record.map_err(|e| AppError::BadRequest(format!("第 {} 行解析失败: {e}", idx + 2)))?;
        let mut row = ImportRow::default();
        let mut legacy_types: std::collections::HashMap<String, String> = std::collections::HashMap::new();
        let mut typed_types: std::collections::HashMap<String, String> = std::collections::HashMap::new();
        let mut quantity_raw = String::new();
        let mut quantity_parse_failed = false;
        for (col, value) in headers.iter().zip(record.iter()) {
            let v = value.trim();
            match col.as_str() {
                "HB.import_ref" => row.import_ref = restore_formula(v).chars().take(100).collect(),
                "HB.name" => row.name = restore_formula(v),
                "HB.description" => row.description = restore_formula(v),
                "HB.quantity" => {
                    quantity_raw = v.to_string();
                    let (parsed, failed) = parse_f64_checked(v, "HB.quantity", idx, &mut warnings);
                    row.quantity = parsed;
                    quantity_parse_failed = failed;
                }
                "HB.min_quantity" => {
                    row.min_quantity = parse_f64_checked(v, "HB.min_quantity", idx, &mut warnings).0;
                }
                "HB.asset_id" => row.asset_id = parse_asset_id_checked(v, idx, &mut warnings),
                "HB.insured" => row.insured = parse_bool(v),
                "HB.serial_number" => row.serial_number = restore_formula(v),
                "HB.model_number" => row.model_number = restore_formula(v),
                "HB.manufacturer" => row.manufacturer = restore_formula(v),
                "HB.notes" => row.notes = restore_formula(v).chars().take(1000).collect(),
                "HB.purchase_from" => row.purchase_from = restore_formula(v),
                "HB.purchase_price" => {
                    row.purchase_price = parse_f64_checked(v, "HB.purchase_price", idx, &mut warnings).0;
                }
                // 上游 canonical 列名与其历史别名都接受（io_row.go:
                // `csv:"HB.purchase_date|HB.purchase_time"`）。
                "HB.purchase_date" | "HB.purchase_time" => {
                    row.purchase_date = parse_date_checked(v, col, idx, &mut warnings);
                }
                "HB.lifetime_warranty" => row.lifetime_warranty = parse_bool(v),
                "HB.warranty_expires" => {
                    row.warranty_expires = parse_date_checked(v, col, idx, &mut warnings);
                }
                "HB.warranty_details" => row.warranty_details = restore_formula(v),
                "HB.sold_to" => row.sold_to = restore_formula(v),
                "HB.sold_price" => {
                    row.sold_price = parse_f64_checked(v, "HB.sold_price", idx, &mut warnings).0;
                }
                "HB.sold_date" | "HB.sold_time" => {
                    row.sold_date = parse_date_checked(v, col, idx, &mut warnings);
                }
                "HB.sold_notes" => row.sold_notes = restore_formula(v).chars().take(1000).collect(),
                "HB.location" => {
                    row.has_location = true;
                    row.location_path = restore_formula(v);
                }
                // 上游代码 `HB.tags|HB.labels` 只按分号切；上游文档口径的
                // 历史列 `HB.label` 按逗号切。含逗号的标签名不得被误切。
                "HB.tags" | "HB.labels" => {
                    row.has_tags = true;
                    row.tags = split_tag_list_by(&restore_formula(v), ';');
                }
                "HB.label" => {
                    row.has_tags = true;
                    row.tags = split_tag_list_by(&restore_formula(v), ',');
                }
                "HB.archived" => row.archived = Some(parse_bool(v)),
                "HB.parent_import_ref" => row.parent_import_ref = restore_formula(v),
                // 上游导航元数据（实例内 URL），本项目无对应概念：明确忽略且不告警。
                "HB.url" => {}
                // 新安全命名空间的类型提示列；不以 HB.field 开头，不会污染上游。
                _ if col.starts_with("HB.type.") => {
                    let name = col.trim_start_matches("HB.type.").trim();
                    if !name.is_empty() {
                        row.has_fields = true;
                        let kind = v.trim().to_ascii_lowercase();
                        if matches!(kind.as_str(), "text" | "number" | "boolean" | "time") {
                            typed_types.insert(name.to_string(), kind);
                        }
                    }
                }
                _ if col.starts_with("HB.field.") => {
                    let rest = col.trim_start_matches("HB.field.").trim();
                    if rest.is_empty() {
                        continue;
                    }
                    row.has_fields = true;
                    let kind = v.trim().to_ascii_lowercase();
                    if let Some(base) = rest.strip_suffix("#type") {
                        let base = base.trim();
                        // 旧伴随列只在「值恰为合法类型关键字」且「同名值列存在」
                        // 时才当类型提示；否则按上游语义是名为 `X#type` 的字段值列。
                        if matches!(kind.as_str(), "text" | "number" | "boolean" | "time")
                            && (present_field_names.contains(base) || present_typed_names.contains(base))
                        {
                            legacy_types.insert(base.to_string(), kind);
                            continue;
                        }
                    }
                    if !v.is_empty() {
                        row.fields.push((rest.to_string(), "text".to_string(), restore_formula(v)));
                    }
                }
                // 未识别的列不再静默丢弃：收集后统一告警，让用户可自查。
                _ => {
                    unknown_cols.insert(col.clone());
                }
            }
        }
        // 类型提示列可能出现在值列之后，故第二遍应用；新命名空间 `HB.type.`
        // 优先于旧 `#type` 伴随列。非法类型回落 text。
        for field in &mut row.fields {
            if let Some(kind) = typed_types
                .get(&field.0)
                .or_else(|| legacy_types.get(&field.0))
            {
                field.1 = kind.clone();
            }
        }
        if row.name.trim().is_empty() {
            warnings.push(format!("第 {} 行缺少 HB.name，已跳过", idx + 2));
            continue;
        }
        if row.quantity <= 0.0 {
            // 保留既有的 `<=0 → 1.0` 掩盖逻辑，但显式告警（解析失败已单独告警）。
            if !quantity_parse_failed && !quantity_raw.is_empty() {
                warnings.push(format!(
                    "第 {} 行 HB.quantity 为 {}（非正数），已按 1.0 处理",
                    idx + 2, quantity_raw
                ));
            }
            row.quantity = 1.0;
        }
        rows.push(row);
    }
    for col in &unknown_cols {
        warnings.push(format!("已忽略未知列: {col}"));
    }
    if !rows.is_empty() && rows.iter().all(|r| r.import_ref.is_empty()) {
        warnings.push("未检测到 HB.import_ref：重复导入会新建物品而不是更新".into());
    }
    Ok((rows, warnings))
}

/// Read the uploaded file bytes from a multipart request.
async fn read_upload(req: &mut salvo::Request, max_bytes: usize) -> AppResult<Vec<u8>> {
    use std::io::Read;
    let form = req
        .form_data_max_size(max_bytes.saturating_add(MULTIPART_OVERHEAD))
        .await
        .map_err(|e| {
            if matches!(e, ParseError::PayloadTooLarge) {
                AppError::PayloadTooLarge("文件超过上限".into())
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
        return Err(AppError::PayloadTooLarge("文件超过上限".into()));
    }
    let mut bytes = Vec::new();
    std::fs::File::open(file.path())
        .and_then(|mut f| f.read_to_end(&mut bytes))
        .map_err(|e| AppError::Internal(format!("读取上传文件: {e}")))?;
    Ok(bytes)
}

/// POST /api/v1/entities/import/preview — parse and preview without writing.
#[salvo::handler]
pub async fn preview(
    depot: &mut salvo::Depot,
    req: &mut salvo::Request,
) -> AppResult<Json<serde_json::Value>> {
    let config = router::config(depot).clone();
    require_user(req, &config)?;
    let bytes = read_upload(req, (config.max_upload_mb as usize) * 1024 * 1024).await?;
    let (rows, warnings) = parse_rows(&bytes)?;
    let preview: Vec<serde_json::Value> = rows
        .iter()
        .take(50)
        .map(|r| serde_json::json!({
            "importRef": r.import_ref,
            "name": r.name,
            "quantity": r.quantity,
            "location": r.location_path,
            "labels": r.tags,
            "purchasePrice": r.purchase_price,
        }))
        .collect();
    Ok(Json(serde_json::json!({
        "total": rows.len(),
        "warnings": warnings,
        "preview": preview,
    })))
}

/// POST /api/v1/entities/import — import CSV/TSV with upsert by HB.import_ref.
#[salvo::handler]
pub async fn import(
    depot: &mut salvo::Depot,
    req: &mut salvo::Request,
) -> AppResult<Json<serde_json::Value>> {
    let pool = router::pool(depot);
    let config = router::config(depot).clone();
    let auth = require_user(req, &config)?;
    let bytes = read_upload(req, (config.max_upload_mb as usize) * 1024 * 1024).await?;
    let (rows, mut warnings) = parse_rows(&bytes)?;
    let gid = auth.group_id.clone();

    let result = with_write(pool, move |conn| {
        let mut created = 0usize;
        let mut updated = 0usize;
        let mut errors = Vec::new();
        let mut ids: Vec<Option<String>> = Vec::new();
        for (idx, row) in rows.iter().enumerate() {
            match csvio::upsert_row(conn, &gid, row) {
                Ok((id, was_created)) => {
                    if was_created { created += 1 } else { updated += 1 }
                    ids.push(Some(id));
                }
                Err(e) => {
                    errors.push(format!("第 {} 行 ({}): {}", idx + 2, row.name, e));
                    ids.push(None);
                }
            }
        }
        // 两阶段回填 `HB.parent_import_ref`：父物品可能在本批次稍后才创建，
        // 因此必须等所有行 upsert 完再按 ref 解析并挂接。解析不到的引用
        // 只记 warning，不回滚整批导入。
        let mut link_warnings = Vec::new();
        for (idx, (row, id)) in rows.iter().zip(ids.iter()).enumerate() {
            let (row, id) = (row, id);
            if row.parent_import_ref.is_empty() {
                continue;
            }
            let Some(id) = id else { continue };
            match crate::db::repo::entities::link_import_parent(conn, &gid, id, &row.parent_import_ref) {
                Ok(true) => {}
                Ok(false) => link_warnings.push(format!(
                    "第 {} 行 HB.parent_import_ref={} 未找到对应物品，已忽略",
                    idx + 2, row.parent_import_ref
                )),
                Err(e) => link_warnings.push(format!(
                    "第 {} 行 HB.parent_import_ref={} 无法挂接: {e}",
                    idx + 2, row.parent_import_ref
                )),
            }
        }
        Ok::<_, crate::error::AppError>((created, updated, errors, link_warnings))
    })
    .await?;

    let (created, updated, errors, link_warnings) = result;
    warnings.extend(link_warnings);
    Ok(Json(serde_json::json!({
        "created": created,
        "updated": updated,
        "skipped": errors.len(),
        "warnings": warnings,
        "errors": errors,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_csv_and_tsv() {
        assert_eq!(detect_delimiter(b"HB.name,HB.quantity\nItem A,2\n"), b',');
        assert_eq!(detect_delimiter(b"HB.name\tHB.quantity\nItem A\t2\n"), b'\t');
    }

    #[test]
    fn parse_bool_variants() {
        assert!(parse_bool("true"));
        assert!(parse_bool("YES"));
        assert!(parse_bool("1"));
        assert!(!parse_bool("false"));
        assert!(!parse_bool("no"));
        assert!(!parse_bool("0"));
    }

    #[test]
    fn parse_csv_with_all_columns() {
        let csv = b"HB.import_ref,HB.name,HB.quantity,HB.location,HB.label,HB.purchase_time,HB.field.Serial Number\nref-1,MacBook,2,Home / Office,laptop,2025-06-15,SN123\n";
        let (rows, warnings) = parse_rows(csv).unwrap();
        assert!(warnings.is_empty());
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].import_ref, "ref-1");
        assert_eq!(rows[0].name, "MacBook");
        assert_eq!(rows[0].quantity, 2.0);
        assert_eq!(rows[0].location_path, "Home / Office");
        assert_eq!(rows[0].tags, vec!["laptop"]);
        assert_eq!(rows[0].purchase_date.as_deref(), Some("2025-06-15T00:00:00+00:00"));
        assert_eq!(rows[0].fields[0].0, "Serial Number");
        assert_eq!(rows[0].fields[0].2, "SN123");
    }

    #[test]
    fn parse_csv_with_utf8_bom() {
        let csv = b"\xEF\xBB\xBFHB.import_ref,HB.name\nref-1,MacBook\n";
        let (rows, warnings) = parse_rows(csv).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].import_ref, "ref-1");
        assert!(warnings.is_empty());
    }

    #[test]
    fn parse_tsv_flexible() {
        let tsv = b"HB.name\tHB.price\nWidget\t9.99\n"; // unknown column ignored
        let (rows, _) = parse_rows(tsv).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "Widget");
    }

    #[test]
    fn skips_rows_without_name() {
        let csv = b"HB.name,HB.quantity\n,2\nNamed,1\n";
        let (rows, warnings) = parse_rows(csv).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "Named");
        assert!(warnings.iter().any(|w| w.contains("缺少 HB.name")));
    }

    #[test]
    fn parses_field_type_hints() {
        let csv = b"HB.name,HB.field.Count,HB.field.Count#type,HB.field.Active,HB.field.Active#type\nX,0,number,false,boolean\n";
        let (rows, _) = parse_rows(csv).unwrap();
        assert_eq!(rows[0].fields[0].1, "number");
        assert_eq!(rows[0].fields[0].2, "0");
        assert_eq!(rows[0].fields[1].1, "boolean");
        assert_eq!(rows[0].fields[1].2, "false");
    }

    #[test]
    fn parse_date_accepts_four_formats() {
        // ISO 日期 / 美式 / 斜杠 / RFC3339，统一归一化为 RFC3339。
        assert_eq!(parse_date("2025-06-15").as_deref(), Some("2025-06-15T00:00:00+00:00"));
        assert_eq!(parse_date("06/15/2025").as_deref(), Some("2025-06-15T00:00:00+00:00"));
        assert_eq!(parse_date("2025/06/15").as_deref(), Some("2025-06-15T00:00:00+00:00"));
        assert_eq!(parse_date("2025-06-15T12:30:00Z").as_deref(), Some("2025-06-15T12:30:00+00:00"));
        // 无效输入返回 None（上游 DateFromString 的零值行为在导入侧等价于跳过）。
        assert_eq!(parse_date(""), None);
        assert_eq!(parse_date("not-a-date"), None);
    }

    #[test]
    fn tags_parse_three_column_names_and_both_delimiters() {
        let semicolon = b"HB.name,HB.tags\nX,L1; L2 ; L3\n";
        let (rows, _) = parse_rows(semicolon).unwrap();
        assert_eq!(rows[0].tags, vec!["L1", "L2", "L3"]);

        let labels = b"HB.name,HB.labels\nX,L1;L2\n";
        let (rows, _) = parse_rows(labels).unwrap();
        assert_eq!(rows[0].tags, vec!["L1", "L2"]);

        let legacy_comma = b"HB.name,HB.label\nX,\"laptop, phone\"\n";
        let (rows, _) = parse_rows(legacy_comma).unwrap();
        assert_eq!(rows[0].tags, vec!["laptop", "phone"]);
    }

    #[test]
    fn export_escapes_formula_injection() {
        let mk = |name: &str, desc: &str, notes: &str, serial: &str, price: f64| ExportRow {
            id: "id-1".into(),
            import_ref: String::new(),
            name: name.into(),
            description: desc.into(),
            quantity: 1.0,
            min_quantity: 0.0,
            asset_id: 0,
            insured: false,
            serial_number: serial.into(),
            model_number: String::new(),
            manufacturer: String::new(),
            notes: notes.into(),
            purchase_from: String::new(),
            purchase_price: price,
            purchase_date: None,
            lifetime_warranty: false,
            warranty_expires: None,
            warranty_details: String::new(),
            sold_to: String::new(),
            sold_price: 0.0,
            sold_date: None,
            sold_notes: String::new(),
            location_name: String::new(),
            tags: Vec::new(),
            archived: false,
            parent_import_ref: String::new(),
            fields: Vec::new(),
        };
        let rows = vec![
            mk("=1+1", "@SUM(A1:A9)", "-20°C Freezer", "=HYPERLINK(\"x\")", -5.0),
            mk("正常文本", "+plus", "tabs\there", "SN-001", 0.0),
        ];
        let bytes = build_csv(&rows).unwrap();
        let body = String::from_utf8(bytes[UTF8_BOM.len()..].to_vec()).unwrap();
        // 危险文本列加 `'` 前缀。
        assert!(body.contains("'=1+1"), "{body}");
        assert!(body.contains("'@SUM(A1:A9)"), "{body}");
        assert!(body.contains("'-20°C Freezer"), "{body}");
        assert!(body.contains("'=HYPERLINK"), "{body}");
        assert!(body.contains("'+plus"), "{body}");
        // 正常文本不受影响（无前缀）。
        assert!(body.contains("正常文本"), "{body}");
        assert!(body.contains("SN-001"), "{body}");
        assert!(body.contains("tabs\there"), "{body}");
        // 数字列的负数金额不得被转义。
        assert!(body.contains(",-5,"), "{body}");
    }

    #[test]
    fn export_prefixes_utf8_bom() {
        let bytes = build_csv(&[]).unwrap();
        assert!(bytes.starts_with(UTF8_BOM), "导出必须以 UTF-8 BOM 开头");
    }

    #[test]
    fn export_header_matches_upstream() {
        let bytes = build_csv(&[]).unwrap();
        let header = String::from_utf8(bytes[UTF8_BOM.len()..].to_vec()).unwrap();
        assert!(header.contains("HB.import_ref"));
        assert!(header.contains("HB.name"));
        assert!(header.contains("HB.location"));
        // 上游代码口径：HB.tags 分号分隔、canonical 日期列名与归档列。
        assert!(header.contains("HB.tags"), "{header}");
        assert!(!header.contains("HB.label"), "{header}");
        assert!(header.contains("HB.purchase_date"), "{header}");
        assert!(header.contains("HB.sold_date"), "{header}");
        assert!(header.contains("HB.archived"), "{header}");
    }

    #[test]
    fn export_import_roundtrip_preserves_tags_and_updates() {
        // 导出 → 原样导入：parse_rows 能解析 build_csv 的输出（含 BOM、
        // 分号标签与公式转义），标签与 ref 原样往返。
        let row = ExportRow {
            id: "e-1".into(),
            import_ref: String::new(), // 走 id 兜底路径
            name: "笔记本".into(),
            description: "=公式风险文本".into(),
            quantity: 2.0,
            min_quantity: 0.0,
            asset_id: 0,
            insured: false,
            serial_number: String::new(),
            model_number: String::new(),
            manufacturer: String::new(),
            notes: String::new(),
            purchase_from: String::new(),
            purchase_price: 100.0,
            purchase_date: None,
            lifetime_warranty: false,
            warranty_expires: None,
            warranty_details: String::new(),
            sold_to: String::new(),
            sold_price: 0.0,
            sold_date: None,
            sold_notes: String::new(),
            location_name: String::new(),
            tags: vec!["电子".into(), "办公".into()],
            archived: false,
            parent_import_ref: String::new(),
            fields: Vec::new(),
        };
        let bytes = build_csv(&[row]).unwrap();
        let (rows, warnings) = parse_rows(&bytes).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].import_ref, "e-1");
        assert_eq!(rows[0].name, "笔记本");
        assert_eq!(rows[0].description, "=公式风险文本", "转义前缀必须在导入侧还原");
        assert_eq!(rows[0].tags, vec!["电子", "办公"]);
    }

    #[test]
    fn restore_formula_reverses_escape_formula() {
        // 转义值被还原；用户手打的 `'` 前缀（后无触发符）保持原样；
        // 不带触发符的普通值不变。
        assert_eq!(restore_formula("'=1+1"), "=1+1");
        assert_eq!(restore_formula("'@SUM(A1)"), "@SUM(A1)");
        assert_eq!(restore_formula("'普通文本"), "'普通文本");
        assert_eq!(restore_formula("普通文本"), "普通文本");
        assert_eq!(restore_formula(""), "");
        assert_eq!(restore_formula("'"), "'");
    }

    #[test]
    fn import_reads_escaped_formula_cells_back() {
        // 导出时加 `'` 前缀的单元格，导入侧按上游 restoreCSVCell 行为还原；
        // 带 import_ref 列避免触发「未检测到 ref」警告。
        let csv = b"HB.import_ref,HB.name,HB.description\nref-9,'=1+1,'@SUM(A1:A9)\n";
        let (rows, warnings) = parse_rows(csv).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(rows[0].import_ref, "ref-9");
        assert_eq!(rows[0].name, "=1+1");
        assert_eq!(rows[0].description, "@SUM(A1:A9)");
    }

    // ---- 上游契约夹具（fixture）-----------------------------------------
    // 以下两组测试把上游 HomeBox 真实导出的字节格式固化为验收标准。
    // 判定口径以上游代码为准：io_row.go 的 csv tag、io_sheet.go 的
    // primaryCSVTag/indexHeaders、value_parsers.go 的 parseSeparatedString(s, ";")、
    // csv_formula.go 的 csvNeedsNeutralizing（TrimLeft("'")）。

    /// 模拟上游导出的 CSV：canonical 列名 + 含逗号的标签名 + 名为 `X#type` 的字段。
    const UPSTREAM_FIXTURE: &str = "HB.import_ref,HB.name,HB.purchase_date,HB.sold_date,HB.archived,HB.parent_import_ref,HB.location,HB.tags,HB.field.Serial Number,HB.field.X#type,HB.field.X#type#type\nup-1,上游件,2025-06-15,2024-01-02,true,ref-parent,Home / Office,\"笔记本, 备用; 家电\",SN123,真实字段值,text\n";

    #[test]
    fn upstream_contract_import_fixture() {
        let (rows, warnings) = parse_rows(UPSTREAM_FIXTURE.as_bytes()).unwrap();
        assert_eq!(rows.len(), 1);
        let r = &rows[0];
        assert_eq!(r.import_ref, "up-1");
        assert_eq!(r.name, "上游件");
        // canonical 日期列名必须被识别（上游导出写 purchase_date/sold_date）。
        assert_eq!(r.purchase_date.as_deref(), Some("2025-06-15T00:00:00+00:00"), "{r:?}");
        assert_eq!(r.sold_date.as_deref(), Some("2024-01-02T00:00:00+00:00"), "{r:?}");
        // 上游只按分号切标签，标签名本身可含逗号。
        assert_eq!(r.tags, vec!["笔记本, 备用", "家电"], "{r:?}");
        assert_eq!(r.location_path, "Home / Office");
        // 名为 `X#type` 的自定义字段不得被误吞成类型提示列。
        let x = r.fields.iter().find(|f| f.0 == "X#type").expect("字段 X#type 必须存在");
        assert_eq!(x.2, "真实字段值", "字段 X#type 的值不得丢失");
        assert_eq!(r.fields.iter().find(|f| f.0 == "Serial Number").unwrap().2, "SN123");
        // 夹具内所有列都是上游合法列，不应产生「未知列」告警。
        assert!(warnings.iter().all(|w| !w.contains("已忽略未知列")), "{warnings:?}");
    }

    #[test]
    fn upstream_contract_export_fixture() {
        let bytes = build_csv(&[]).unwrap();
        let body = String::from_utf8(bytes[UTF8_BOM.len()..].to_vec()).unwrap();
        let header: Vec<&str> = body.lines().next().unwrap_or_default().split(',').collect();
        for canonical in [
            "HB.import_ref", "HB.name", "HB.purchase_date", "HB.sold_date",
            "HB.archived", "HB.parent_import_ref", "HB.location", "HB.tags",
        ] {
            assert!(header.contains(&canonical), "导出缺少上游 canonical 列 {canonical}: {header:?}");
        }
        // 类型提示列不得使用会污染上游的 `HB.field.*#type` 命名空间。
        assert!(!header.iter().any(|h| h.contains("#type")), "类型提示列不得再以 #type 命名: {header:?}");
        assert!(!header.iter().any(|h| h.starts_with("HB.fieldtype")), "类型提示列不得与 HB.field 冲突: {header:?}");
    }

    #[test]
    fn export_roundtrip_preserves_field_named_hash_type() {
        // P1-4 回归：字段集合 {X, X#type} 往返后两个字段及其值都必须存在，
        // 且导出表头不得出现重复列。
        let mut row = ExportRow {
            id: "e-hash".into(),
            import_ref: "e-hash".into(),
            name: "字段碰撞测试".into(),
            description: String::new(),
            quantity: 1.0,
            min_quantity: 0.0,
            asset_id: 0,
            insured: false,
            serial_number: String::new(),
            model_number: String::new(),
            manufacturer: String::new(),
            notes: String::new(),
            purchase_from: String::new(),
            purchase_price: 0.0,
            purchase_date: None,
            lifetime_warranty: false,
            warranty_expires: None,
            warranty_details: String::new(),
            sold_to: String::new(),
            sold_price: 0.0,
            sold_date: None,
            sold_notes: String::new(),
            location_name: String::new(),
            tags: Vec::new(),
            archived: false,
            parent_import_ref: String::new(),
            fields: Vec::new(),
        };
        row.fields.push(("X".into(), "text".into(), "另一个字段".into()));
        row.fields.push(("X#type".into(), "text".into(), "真实字段值".into()));
        let bytes = build_csv(&[row]).unwrap();
        let body = String::from_utf8(bytes[UTF8_BOM.len()..].to_vec()).unwrap();
        let header: Vec<&str> = body.lines().next().unwrap_or_default().split(',').collect();
        let mut seen = std::collections::HashSet::new();
        for h in &header {
            assert!(seen.insert(*h), "导出表头不得重复: {h}");
        }
        assert!(header.contains(&"HB.type.X"), "类型提示列应使用 HB.type. 命名空间: {header:?}");
        let (rows, _) = parse_rows(&bytes).unwrap();
        assert_eq!(rows.len(), 1);
        let fields = &rows[0].fields;
        assert_eq!(fields.len(), 2, "往返后两个字段都必须存在: {fields:?}");
        assert_eq!(fields.iter().find(|f| f.0 == "X").unwrap().2, "另一个字段");
        assert_eq!(fields.iter().find(|f| f.0 == "X#type").unwrap().2, "真实字段值");
    }

    #[test]
    fn upstream_contract_import_fixture_flags_and_metadata() {
        let (rows, _) = parse_rows(UPSTREAM_FIXTURE.as_bytes()).unwrap();
        let r = &rows[0];
        // Option 区分「列缺失」与「值为 false」；本夹具显式给出 true。
        assert_eq!(r.archived, Some(true), "{r:?}");
        assert_eq!(r.parent_import_ref, "ref-parent", "{r:?}");
        assert!(r.has_location && r.has_tags && r.has_fields, "{r:?}");
    }

    #[test]
    fn escape_formula_matches_upstream_trim_leading_quotes() {
        // P2-1 回归：上游 csvNeedsNeutralizing 先剥掉所有前导引号再判触发符。
        assert_eq!(escape_formula("'=1+1"), "''=1+1");
        assert_eq!(restore_formula("''=1+1"), "'=1+1");
        for original in [
            "=1+1", "'=1+1", "-20C", "'-20C", "@SUM(A1)", "'@SUM(A1)",
            "+plus", "'+plus", "'普通文本", "普通文本", "a'b",
        ] {
            assert_eq!(restore_formula(&escape_formula(original)), original, "值 {original} 往返必须无损");
        }
    }

    #[test]
    fn unknown_columns_and_known_ignored_url() {
        let csv = "HB.import_ref,HB.name,HB.url,HB.foo,HB.bar\nref-1,物品,/item/1,x,y\n";
        let (rows, warnings) = parse_rows(csv.as_bytes()).unwrap();
        assert_eq!(rows.len(), 1);
        assert!(warnings.iter().any(|w| w == "已忽略未知列: HB.foo"), "{warnings:?}");
        assert!(warnings.iter().any(|w| w == "已忽略未知列: HB.bar"), "{warnings:?}");
        assert!(!warnings.iter().any(|w| w.contains("HB.url")), "HB.url 是已知但忽略的列: {warnings:?}");
    }

    #[test]
    fn parse_failures_produce_warnings() {
        let csv = "HB.import_ref,HB.name,HB.quantity,HB.purchase_price,HB.purchase_time,HB.asset_id\nref-1,坏数据,3台,\"1,299.00\",not-a-date,xx\n";
        let (rows, warnings) = parse_rows(csv.as_bytes()).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].quantity, 1.0, "非正数/解析失败仍按 1.0 处理");
        assert!(warnings.iter().any(|w| w.contains("HB.quantity") && w.contains("无法解析")), "{warnings:?}");
        assert!(warnings.iter().any(|w| w.contains("HB.purchase_price") && w.contains("无法解析")), "{warnings:?}");
        assert!(warnings.iter().any(|w| w.contains("HB.purchase_time") && w.contains("无法解析")), "{warnings:?}");
        assert!(warnings.iter().any(|w| w.contains("HB.asset_id") && w.contains("无法解析")), "{warnings:?}");
    }

    #[test]
    fn present_but_empty_tags_and_location_are_tracked() {
        let csv = "HB.import_ref,HB.name,HB.location,HB.tags\nref-1,物品,,\n";
        let (rows, warnings) = parse_rows(csv.as_bytes()).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(rows[0].has_location && rows[0].has_tags);
        assert!(rows[0].tags.is_empty());
    }
}
