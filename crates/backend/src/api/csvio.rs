//! CSV / TSV import & export routes (HomeBox-compatible `HB.*` columns).

use salvo::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE};
use salvo::writing::Json;
use salvo::Response;

use crate::auth::guard::require_user;
use crate::db::repo::csvio::{self, ExportRow, ImportRow};
use crate::db::{with_read, with_write};
use crate::error::{AppError, AppResult};
use crate::router;

/// Standard export columns (order matters for the file layout).
///
/// 标签列写 `HB.tags`（上游 #1192 起的现行口径，分号分隔）；导入侧仍
/// 兼容旧 `HB.labels` 与本项目历史 `HB.label` 列名。
const STD_COLS: &[&str] = &[
    "HB.import_ref", "HB.name", "HB.description", "HB.quantity", "HB.min_quantity",
    "HB.asset_id", "HB.insured", "HB.serial_number", "HB.model_number", "HB.manufacturer",
    "HB.notes", "HB.purchase_from", "HB.purchase_price", "HB.purchase_time",
    "HB.lifetime_warranty", "HB.warranty_expires", "HB.warranty_details",
    "HB.sold_to", "HB.sold_price", "HB.sold_time", "HB.sold_notes", "HB.location", "HB.tags",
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
/// 只用于文本列；数字列（quantity / price / asset_id）直接走 `to_string`，
/// 因此 `-5` 这类负数金额不会被误伤（与上游 csv_formula 防护口径一致）。
fn escape_formula(value: &str) -> String {
    let dangerous = matches!(
        value.chars().next(),
        Some('=' | '+' | '-' | '@' | '\t' | '\r')
    );
    if dangerous {
        format!("'{value}")
    } else {
        value.to_string()
    }
}

/// Reverse of `escape_formula` (mirrors upstream `restoreCSVCell`): strips
/// the neutralizing quote when — and only when — the rest still looks like a
/// formula trigger. A user-typed `'text` without a trigger stays untouched,
/// and every value survives an export/import round trip unchanged.
fn restore_formula(value: &str) -> String {
    if value.len() > 1 && value.starts_with('\'') {
        let rest = &value[1..];
        if matches!(
            rest.chars().next(),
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
    // Emit a companion `#type` column per field so number/boolean/time
    // values are not flattened to text on a round-trip.
    for name in &field_names {
        header.push(format!("HB.field.{name}"));
        header.push(format!("HB.field.{name}#type"));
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
        ];
        for name in &field_names {
            match fields.get(name.as_str()) {
                Some((kind, value)) => {
                    rec.push(escape_formula(value));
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

fn parse_f64(s: &str) -> f64 {
    s.trim().parse().unwrap_or(0.0)
}

fn parse_asset_id(s: &str) -> i64 {
    let cleaned = s.trim().replace('-', "");
    cleaned.parse().unwrap_or(0)
}

/// Split a tag-list cell. 上游用分号（`TagString`），本项目历史导出用
/// 逗号；两种分隔符都接受，段内去除首尾空白并丢弃空段。
/// 标签名本身含逗号时上游也会误切，本函数与上游行为一致，不做转义。
fn split_tag_list(v: &str) -> Vec<String> {
    v.split([';', ','])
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

    let mut rows = Vec::new();
    let mut warnings = Vec::new();
    for (idx, record) in rdr.records().enumerate() {
        let record = record.map_err(|e| AppError::BadRequest(format!("第 {} 行解析失败: {e}", idx + 2)))?;
        let mut row = ImportRow::default();
        let mut field_types: std::collections::HashMap<String, String> = std::collections::HashMap::new();
        for (col, value) in headers.iter().zip(record.iter()) {
            let v = value.trim();
            match col.as_str() {
                "HB.import_ref" => row.import_ref = restore_formula(v).chars().take(100).collect(),
                "HB.name" => row.name = restore_formula(v),
                "HB.description" => row.description = restore_formula(v),
                "HB.quantity" => row.quantity = parse_f64(v),
                "HB.min_quantity" => row.min_quantity = parse_f64(v),
                "HB.asset_id" => row.asset_id = parse_asset_id(v),
                "HB.insured" => row.insured = parse_bool(v),
                "HB.serial_number" => row.serial_number = restore_formula(v),
                "HB.model_number" => row.model_number = restore_formula(v),
                "HB.manufacturer" => row.manufacturer = restore_formula(v),
                "HB.notes" => row.notes = restore_formula(v).chars().take(1000).collect(),
                "HB.purchase_from" => row.purchase_from = restore_formula(v),
                "HB.purchase_price" => row.purchase_price = parse_f64(v),
                "HB.purchase_time" => row.purchase_date = parse_date(v),
                "HB.lifetime_warranty" => row.lifetime_warranty = parse_bool(v),
                "HB.warranty_expires" => row.warranty_expires = parse_date(v),
                "HB.warranty_details" => row.warranty_details = restore_formula(v),
                "HB.sold_to" => row.sold_to = restore_formula(v),
                "HB.sold_price" => row.sold_price = parse_f64(v),
                "HB.sold_time" => row.sold_date = parse_date(v),
                "HB.sold_notes" => row.sold_notes = restore_formula(v).chars().take(1000).collect(),
                "HB.location" => row.location_path = restore_formula(v),
                // 上游 #1192 读 `HB.tags|HB.labels`（分号分隔）；本项目历史
                // 文件用 `HB.label`（逗号分隔）。三种列名、两种分隔符全兼容。
                "HB.tags" | "HB.labels" | "HB.label" => {
                    row.tags = split_tag_list(&restore_formula(v));
                }
                _ if col.starts_with("HB.field.") => {
                    let rest = col.trim_start_matches("HB.field.").trim();
                    if let Some(name) = rest.strip_suffix("#type") {
                        // Companion type column exported by `build_csv`.
                        field_types.insert(name.trim().to_string(), v.to_ascii_lowercase());
                    } else if !rest.is_empty() && !v.is_empty() {
                        row.fields.push((rest.to_string(), "text".to_string(), restore_formula(v)));
                    }
                }
                _ => {}
            }
        }
        // `#type` may appear after the value column, so apply hints in a
        // second pass. Unknown types fall back to text.
        for field in &mut row.fields {
            if let Some(kind) = field_types.get(&field.0) {
                if matches!(kind.as_str(), "text" | "number" | "boolean" | "time") {
                    field.1 = kind.clone();
                }
            }
        }
        if row.name.trim().is_empty() {
            warnings.push(format!("第 {} 行缺少 HB.name，已跳过", idx + 2));
            continue;
        }
        if row.quantity <= 0.0 {
            row.quantity = 1.0;
        }
        rows.push(row);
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
        .form_data()
        .await
        .map_err(|e| AppError::BadRequest(format!("multipart 解析失败: {e}")))?;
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
    let (rows, warnings) = parse_rows(&bytes)?;
    let gid = auth.group_id.clone();

    let result = with_write(pool, move |conn| {
        let mut created = 0usize;
        let mut updated = 0usize;
        let mut errors = Vec::new();
        for (idx, row) in rows.iter().enumerate() {
            match csvio::upsert_row(conn, &gid, row) {
                Ok((_, was_created)) => {
                    if was_created { created += 1 } else { updated += 1 }
                }
                Err(e) => errors.push(format!("第 {} 行 ({}): {}", idx + 2, row.name, e)),
            }
        }
        Ok::<_, crate::error::AppError>((created, updated, errors))
    })
    .await?;

    let (created, updated, errors) = result;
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
        // 现行口径写 HB.tags（分号分隔），不再写 HB.label。
        assert!(header.contains("HB.tags"), "{header}");
        assert!(!header.contains("HB.label"), "{header}");
        assert!(header.contains("HB.purchase_time"));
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
}
