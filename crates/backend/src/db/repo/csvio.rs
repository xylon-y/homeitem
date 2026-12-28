//! CSV import/export data access.
//!
//! Wire columns mirror upstream HomeBox (`HB.*` prefix) so exports can be
//! re-imported there and vice versa.

use std::collections::{HashMap, HashSet};

use rusqlite::{params, Connection};

use super::{bool_sql, from_bool, query_all, query_optional, text};
use crate::error::AppResult;

/// One exported row: the entity's scalar columns plus its tags and custom fields.
pub struct ExportRow {
    pub id: String,
    pub import_ref: String,
    pub name: String,
    pub description: String,
    pub quantity: f64,
    pub min_quantity: f64,
    pub asset_id: i64,
    pub insured: bool,
    pub serial_number: String,
    pub model_number: String,
    pub manufacturer: String,
    pub notes: String,
    pub purchase_from: String,
    pub purchase_price: f64,
    pub purchase_date: Option<String>,
    pub lifetime_warranty: bool,
    pub warranty_expires: Option<String>,
    pub warranty_details: String,
    pub sold_to: String,
    pub sold_price: f64,
    pub sold_date: Option<String>,
    pub sold_notes: String,
    pub location_name: String,
    pub tags: Vec<String>,
    pub archived: bool,
    /// 父物品的 import_ref（仅物品→物品；上游 `HB.parent_import_ref`）。
    pub parent_import_ref: String,
    /// (name, type, value) — type is one of text|number|boolean|time.
    pub fields: Vec<(String, String, String)>,
}

/// Full `root / child / leaf` paths for every entity in a group.
///
/// The old export wrote only the leaf location name, so `Home / Office / Desk`
/// collapsed into a single top-level `Desk` on re-import.
fn location_paths(conn: &Connection, group_id: &str) -> AppResult<HashMap<String, String>> {
    let rows = query_all(
        conn,
        "SELECT id, name, parent_id FROM entities WHERE group_id = ?1",
        params![group_id],
        |r| Ok::<_, rusqlite::Error>((text(r, 0)?, text(r, 1)?, r.get::<_, Option<String>>(2)?)),
    )?;
    let mut names: HashMap<String, String> = HashMap::new();
    let mut parents: HashMap<String, Option<String>> = HashMap::new();
    for (id, name, parent) in rows {
        names.insert(id.clone(), name);
        parents.insert(id, parent);
    }
    let mut out = HashMap::new();
    for id in names.keys() {
        let mut parts = Vec::new();
        let mut cur: Option<String> = Some(id.clone());
        let mut seen: HashSet<String> = HashSet::new();
        while let Some(c) = cur {
            if !seen.insert(c.clone()) {
                break; // cycle guard
            }
            if let Some(name) = names.get(&c) {
                parts.push(name.clone());
            }
            cur = parents.get(&c).cloned().flatten();
        }
        parts.reverse();
        out.insert(id.clone(), parts.join(" / "));
    }
    Ok(out)
}

const EXPORT_COLS: &str = "e.id, e.import_ref, e.name, e.description, e.quantity, e.min_quantity,
    e.asset_id, e.insured, e.serial_number, e.model_number, e.manufacturer, e.notes,
    e.purchase_from, e.purchase_price, e.purchase_date, e.lifetime_warranty,
    e.warranty_expires, e.warranty_details, e.sold_to, e.sold_price, e.sold_date, e.sold_notes,
    e.archived,
    COALESCE((SELECT CASE WHEN p.import_ref <> '' THEN p.import_ref ELSE p.id END
                FROM entities p JOIN entity_types pt ON pt.id = p.entity_type_id
               WHERE p.id = e.parent_id AND pt.is_location = 0), '')";

/// All non-location items of a group for export.
pub fn export_rows(conn: &Connection, group_id: &str) -> AppResult<Vec<ExportRow>> {
    let rows = query_all(
        conn,
        &format!(
            "SELECT {EXPORT_COLS}, COALESCE(loc.name, '')
               FROM entities e
               JOIN entity_types et ON et.id = e.entity_type_id
               LEFT JOIN entities loc ON loc.id = e.location_id
              WHERE e.group_id = ?1 AND et.is_location = 0
              ORDER BY e.name COLLATE NOCASE"
        ),
        params![group_id],
        |r| {
            Ok::<_, rusqlite::Error>((
                text(r, 0)?, text(r, 1)?, text(r, 2)?, text(r, 3)?,
                r.get::<_, f64>(4)?, r.get::<_, f64>(5)?, r.get::<_, i64>(6)?,
                from_bool(r.get(7)?),
                text(r, 8)?, text(r, 9)?, text(r, 10)?, text(r, 11)?,
                text(r, 12)?, r.get::<_, f64>(13)?,
                r.get::<_, Option<String>>(14)?, from_bool(r.get(15)?),
                r.get::<_, Option<String>>(16)?, text(r, 17)?,
                text(r, 18)?, r.get::<_, f64>(19)?,
                r.get::<_, Option<String>>(20)?, text(r, 21)?,
                from_bool(r.get(22)?), text(r, 23)?,
                text(r, 24)?,
            ))
        },
    )?;

    // Resolve effective locations and export the full hierarchical path.
    let entity_ids: Vec<String> = rows.iter().map(|r| r.0.clone()).collect();
    let effective = super::entities::resolve_effective_locations(conn, group_id, &entity_ids)?;
    let paths = location_paths(conn, group_id)?;

    // tags and custom fields, batched (avoid N+1)
    let mut tags: HashMap<String, Vec<String>> = HashMap::new();
    let tag_rows = query_all(
        conn,
        "SELECT et.entity_id, t.name FROM entity_tags et
           JOIN tags t ON t.id = et.tag_id
           JOIN entities e ON e.id = et.entity_id
          WHERE e.group_id = ?1 ORDER BY t.name",
        params![group_id],
        |r| Ok::<_, rusqlite::Error>((text(r, 0)?, text(r, 1)?)),
    )?;
    for (eid, name) in tag_rows {
        tags.entry(eid).or_default().push(name);
    }

    let mut fields: HashMap<String, Vec<(String, String, String)>> = HashMap::new();
    let field_rows = query_all(
        conn,
        "SELECT ef.entity_id, ef.name, ef.type, ef.text_value, ef.number_value,
                ef.boolean_value, ef.time_value
           FROM entity_fields ef
           JOIN entities e ON e.id = ef.entity_id
          WHERE e.group_id = ?1 ORDER BY ef.name",
        params![group_id],
        |r| {
            Ok::<_, rusqlite::Error>((
                text(r, 0)?, text(r, 1)?, text(r, 2)?, text(r, 3)?,
                r.get::<_, f64>(4)?, from_bool(r.get(5)?), text(r, 6)?,
            ))
        },
    )?;
    for (eid, name, kind, text_v, num_v, bool_v, time_v) in field_rows {
        // Keep the declared type and the exact value: `0`, `false` and empty
        // text must survive an export/import round-trip.
        let value = match kind.as_str() {
            "number" => num_v.to_string(),
            "boolean" => bool_v.to_string(),
            "time" => time_v,
            _ => text_v,
        };
        fields.entry(eid).or_default().push((name, kind, value));
    }

    Ok(rows
        .into_iter()
        .map(|r| {
            let id = r.0.clone();
            ExportRow {
            id: r.0,
            import_ref: r.1,
            name: r.2,
            description: r.3,
            quantity: r.4,
            min_quantity: r.5,
            asset_id: r.6,
            insured: r.7,
            serial_number: r.8,
            model_number: r.9,
            manufacturer: r.10,
            notes: r.11,
            purchase_from: r.12,
            purchase_price: r.13,
            purchase_date: r.14,
            lifetime_warranty: r.15,
            warranty_expires: r.16,
            warranty_details: r.17,
            sold_to: r.18,
            sold_price: r.19,
            sold_date: r.20,
            sold_notes: r.21,
            location_name: effective
                .get(&id)
                .and_then(|(loc_id, _)| paths.get(loc_id))
                .cloned()
                .unwrap_or_default(),
            tags: tags.remove(&id).unwrap_or_default(),
            archived: r.22,
            parent_import_ref: r.23,
            fields: fields.remove(&id).unwrap_or_default(),
            }
        })
        .collect())
}

/// Resolve or create a location from a path like `Home / Office / Desk`.
/// Returns the leaf location entity id.
pub fn resolve_location_path(
    conn: &Connection,
    group_id: &str,
    path: &str,
) -> AppResult<Option<String>> {
    let path = path.trim();
    if path.is_empty() {
        return Ok(None);
    }
    // Lazy seed: default types may have been deleted before any entity used
    // them. `ensure_default_types` never returns QueryReturnedNoRows.
    let (location_type, _) = super::taxonomy::ensure_default_types(conn, group_id)?;
    let now = super::now();
    let mut parent: Option<String> = None;
    let mut leaf = String::new();
    for segment in path.split('/').map(str::trim).filter(|s| !s.is_empty()) {
        let found: Option<String> = query_optional(
            conn,
            "SELECT id FROM entities
              WHERE group_id = ?1 AND name = ?2 COLLATE NOCASE
                AND entity_type_id = ?3
                AND parent_id IS ?4
              LIMIT 1",
            &[&group_id, &segment, &location_type, &parent],
            |r| text(r, 0),
        )?;
        leaf = match found {
            Some(id) => id,
            None => {
                let id = uuid::Uuid::new_v4().to_string();
                conn.execute(
                    "INSERT INTO entities
                       (id, group_id, name, quantity, min_quantity, entity_type_id, parent_id, import_ref, created_at, updated_at)
                     VALUES (?1, ?2, ?3, 1, 0, ?4, ?5, ?1, ?6, ?6)",
                    params![id, group_id, segment, location_type, parent, now],
                )?;
                id
            }
        };
        parent = Some(leaf.clone());
    }
    Ok(if leaf.is_empty() { None } else { Some(leaf) })
}

/// Resolve or create a tag by name; returns its id.
pub fn resolve_tag(conn: &Connection, group_id: &str, name: &str) -> AppResult<String> {
    let name = name.trim();
    let found: Option<String> = query_optional(
        conn,
        "SELECT id FROM tags WHERE group_id = ?1 AND name = ?2 COLLATE NOCASE LIMIT 1",
        &[&group_id, &name],
        |r| text(r, 0),
    )?;
    if let Some(id) = found {
        return Ok(id);
    }
    let id = uuid::Uuid::new_v4().to_string();
    let now = super::now();
    conn.execute(
        "INSERT INTO tags (id, group_id, name, description, color, icon, created_at, updated_at)
         VALUES (?1, ?2, ?3, '', '', '', ?4, ?4)",
        params![id, group_id, name, now],
    )?;
    Ok(id)
}

/// A row parsed from CSV, ready to upsert.
#[derive(Debug)]
pub struct ImportRow {
    pub import_ref: String,
    pub name: String,
    pub description: String,
    pub quantity: f64,
    pub min_quantity: f64,
    pub asset_id: i64,
    pub insured: bool,
    pub serial_number: String,
    pub model_number: String,
    pub manufacturer: String,
    pub notes: String,
    pub purchase_from: String,
    pub purchase_price: f64,
    pub purchase_date: Option<String>,
    pub lifetime_warranty: bool,
    pub warranty_expires: Option<String>,
    pub warranty_details: String,
    pub sold_to: String,
    pub sold_price: f64,
    pub sold_date: Option<String>,
    pub sold_notes: String,
    pub location_path: String,
    pub tags: Vec<String>,
    /// `None` = 导出的 CSV 没有该列（更新时保留 DB 原值）；`Some(v)` = 显式覆盖。
    pub archived: Option<bool>,
    /// 上游 `HB.parent_import_ref`：批次内全部行 upsert 后再两阶段回填 parent_id。
    pub parent_import_ref: String,
    /// 「列出现」标志：区分「列缺失 = 保留原值」与「列出现但为空 = 清空」。
    pub has_location: bool,
    pub has_tags: bool,
    pub has_fields: bool,
    /// (name, type, value), 类型来自 `HB.type.<name>`（兼容旧 `HB.field.<name>#type`）。
    pub fields: Vec<(String, String, String)>,
}

impl Default for ImportRow {
    fn default() -> Self {
        Self {
            import_ref: String::new(), name: String::new(), description: String::new(),
            quantity: 1.0, min_quantity: 0.0, asset_id: 0, insured: false,
            serial_number: String::new(), model_number: String::new(),
            manufacturer: String::new(), notes: String::new(),
            purchase_from: String::new(), purchase_price: 0.0, purchase_date: None,
            lifetime_warranty: false, warranty_expires: None, warranty_details: String::new(),
            sold_to: String::new(), sold_price: 0.0, sold_date: None, sold_notes: String::new(),
            location_path: String::new(), tags: Vec::new(),
            archived: None, parent_import_ref: String::new(),
            has_location: false, has_tags: false, has_fields: false,
            fields: Vec::new(),
        }
    }
}

/// Upsert one imported row. Returns (id, created) where created=true for new items.
pub fn upsert_row(
    conn: &Connection,
    group_id: &str,
    row: &ImportRow,
) -> AppResult<(String, bool)> {
    let now = super::now();
    // 迁移 004 已把存量 `import_ref=''` 的行回填为自身 id，`find_by_import_ref`
    // 也移除了按 id 兜底，因此这里恢复为纯 ref 匹配：不再有「CSV 的 ref 恰好
    // 等于某实体主键就静默整行覆盖」的路径。
    let existing = super::entities::find_by_import_ref(conn, group_id, &row.import_ref)?;
    // CSV rows are items. Never let an id/import_ref collision retarget a
    // location row: the UPDATE below would write `location_id` onto a
    // location entity, which the entity API forbids.
    if let Some(existing_id) = existing.as_deref() {
        let existing_is_location: Option<i64> = query_optional(
            conn,
            "SELECT et.is_location FROM entities e
               JOIN entity_types et ON et.id = e.entity_type_id
              WHERE e.id = ?1 AND e.group_id = ?2",
            &[&existing_id, &group_id],
            |r| r.get(0),
        )?;
        if existing_is_location == Some(1) {
            return Err(crate::error::AppError::Validation(
                "该导入引用对应位置实体，不能作为物品导入".into(),
            ));
        }
    }
    let location_id = super::csvio::resolve_location_path(conn, group_id, &row.location_path)?;
    let tag_ids: Vec<String> = row
        .tags
        .iter()
        .map(|t| super::csvio::resolve_tag(conn, group_id, t))
        .collect::<AppResult<Vec<_>>>()?;

    let (id, created) = match existing.as_deref() {
        Some(id) => (id.to_string(), false),
        None => (uuid::Uuid::new_v4().to_string(), true),
    };

    // All items import as the group's default "Item" type; recreate the seed
    // if a user deleted it while the group had no items.
    let (_, item_type) = super::taxonomy::ensure_default_types(conn, group_id)?;
    // Route imports through the same reference invariants as the entity API:
    // the resolved location must be a location entity, and updates must keep
    // whatever is being written valid for the existing row.
    super::entities::validate_refs(
        conn,
        group_id,
        &item_type,
        &None,
        &location_id,
        &tag_ids,
        if created { None } else { existing.as_deref() },
    )?;

    if created {
        conn.execute(
            "INSERT INTO entities
               (id, group_id, name, description, quantity, min_quantity, asset_id, archived, insured,
                serial_number, model_number, manufacturer, notes, entity_type_id, location_id,
                purchase_from, purchase_price, purchase_date, lifetime_warranty,
                warranty_expires, warranty_details, sold_to, sold_price, sold_date, sold_notes,
                import_ref, created_at, updated_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,
                     ?19,?20,?21,?22,?23,?24,?25,?26,?27,?27)",
            params![
                id, group_id, row.name, row.description, row.quantity, row.min_quantity,
                row.asset_id, bool_sql(row.archived.unwrap_or(false)), bool_sql(row.insured),
                row.serial_number, row.model_number, row.manufacturer, row.notes, item_type, location_id,
                row.purchase_from, row.purchase_price, row.purchase_date, bool_sql(row.lifetime_warranty),
                row.warranty_expires, row.warranty_details, row.sold_to, row.sold_price,
                row.sold_date, row.sold_notes, row.import_ref, now
            ],
        )?;
    } else {
        // 列缺失（has_*=false）时用 CASE 保留 DB 原值；列出现但为空时写 NULL /
        // 清空关联数据。`archived` 用 Option 区分同样的两种语义。
        conn.execute(
            "UPDATE entities SET
                name=?1, description=?2, quantity=?3, min_quantity=?4, asset_id=?5, insured=?6,
                serial_number=?7, model_number=?8, manufacturer=?9, notes=?10,
                location_id=CASE WHEN ?11 THEN ?12 ELSE location_id END,
                purchase_from=?13, purchase_price=?14, purchase_date=?15, lifetime_warranty=?16,
                warranty_expires=?17, warranty_details=?18, sold_to=?19, sold_price=?20,
                sold_date=?21, sold_notes=?22, import_ref=?23,
                archived=CASE WHEN ?24 THEN ?25 ELSE archived END,
                updated_at=?26
              WHERE id=?27 AND group_id=?28",
            params![
                row.name, row.description, row.quantity, row.min_quantity, row.asset_id,
                bool_sql(row.insured), row.serial_number, row.model_number, row.manufacturer,
                row.notes, bool_sql(row.has_location), location_id,
                row.purchase_from, row.purchase_price, row.purchase_date,
                bool_sql(row.lifetime_warranty), row.warranty_expires, row.warranty_details,
                row.sold_to, row.sold_price, row.sold_date, row.sold_notes, row.import_ref,
                bool_sql(row.archived.is_some()), bool_sql(row.archived.unwrap_or(false)),
                now, id, group_id
            ],
        )?;
    }

    // 缺 HB.tags 列 = 保留既有标签；列出现（哪怕为空）= 整体替换。
    if row.has_tags || created {
        super::taxonomy::set_entity_tags(conn, &id, &tag_ids)?;
    }

    // 缺 HB.field.* 列 = 保留既有字段；列出现（哪怕全空）= 整体替换。
    if row.has_fields || created {
        conn.execute("DELETE FROM entity_fields WHERE entity_id = ?1", params![id])?;
    }
    for (name, kind, value) in &row.fields {
        let kind = match kind.as_str() {
            "number" | "boolean" | "time" => kind.as_str(),
            _ => "text",
        };
        let (text_v, num_v, bool_v, time_v) = match kind {
            "number" => (
                String::new(),
                value.trim().parse::<f64>().unwrap_or(0.0),
                false,
                String::new(),
            ),
            "boolean" => (
                String::new(),
                0.0,
                matches!(value.trim().to_ascii_lowercase().as_str(), "true" | "1" | "yes"),
                String::new(),
            ),
            "time" => (String::new(), 0.0, false, value.clone()),
            _ => (value.clone(), 0.0, false, String::new()),
        };
        conn.execute(
            "INSERT INTO entity_fields
                (id, entity_id, name, type, text_value, number_value, boolean_value, time_value)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                uuid::Uuid::new_v4().to_string(), id, name, kind,
                text_v, num_v, bool_sql(bool_v), time_v
            ],
        )?;
    }

    Ok((id, created))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::migrations;

    fn mem_conn() -> r2d2::PooledConnection<r2d2_sqlite::SqliteConnectionManager> {
        let manager = r2d2_sqlite::SqliteConnectionManager::memory();
        let pool = r2d2::Pool::builder().max_size(1).build(manager).unwrap();
        migrations::run(&pool).unwrap();
        let conn = pool.get().unwrap();
        conn.execute(
            "INSERT INTO groups (id, name, currency, created_at, updated_at)
             VALUES ('g1', 'H', 'CNY', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
            [],
        )
        .unwrap();
        conn
    }

    fn seed_item(conn: &Connection, id: &str, name: &str, import_ref: &str) {
        let (_, item_type) = super::super::taxonomy::seed_defaults(conn, "g1").unwrap();
        conn.execute(
            "INSERT INTO entities (id, group_id, name, entity_type_id, import_ref, created_at, updated_at)
             VALUES (?1, 'g1', ?2, ?3, ?4, '2026-01-02T00:00:00Z', '2026-01-02T00:00:00Z')",
            params![id, name, item_type, import_ref],
        )
        .unwrap();
    }

    #[test]
    fn upsert_matches_backfilled_ref_then_persists() {
        let conn = mem_conn();
        // 迁移 004 已把存量行的空 ref 回填为自身 id（id = "legacy-1"）。
        seed_item(&conn, "legacy-1", "旧物品", "legacy-1");
        let row = ImportRow {
            import_ref: "legacy-1".into(),
            name: "旧物品(导入)".into(),
            ..Default::default()
        };
        let (id, created) = upsert_row(&conn, "g1", &row).unwrap();
        assert!(!created, "ref 直查命中迁移回填的行，不得新建");
        assert_eq!(id, "legacy-1");
        let stored: String = conn
            .query_row("SELECT import_ref FROM entities WHERE id = 'legacy-1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(stored, "legacy-1");
        let again = upsert_row(&conn, "g1", &row).unwrap();
        assert!(!again.1, "二次导入仍然命中更新");
    }

    #[test]
    fn upsert_ref_miss_does_not_fall_back_to_id() {
        let conn = mem_conn();
        // ref 列存的是另一个值，但行 id 与导入 ref 相同 —— 不得按 id 兜底覆盖。
        seed_item(&conn, "row-1", "物品一", "other-ref");
        let row = ImportRow { import_ref: "row-1".into(), name: "被覆盖的名字".into(), ..Default::default() };
        let (id, created) = upsert_row(&conn, "g1", &row).unwrap();
        assert!(created, "无 id 兜底：未知 ref 必须新建");
        assert_ne!(id, "row-1");
        let original: String = conn
            .query_row("SELECT name FROM entities WHERE id = 'row-1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(original, "物品一", "既有实体不得被静默改写");
    }

    #[test]
    fn upsert_unknown_ref_creates_row() {
        let conn = mem_conn();
        seed_item(&conn, "row-1", "物品一", "other-ref");
        let row = ImportRow { import_ref: "brand-new".into(), name: "新物品".into(), ..Default::default() };
        let (id, created) = upsert_row(&conn, "g1", &row).unwrap();
        assert!(created);
        assert_ne!(id, "row-1");
    }

    #[test]
    fn empty_import_ref_always_creates() {
        let conn = mem_conn();
        seed_item(&conn, "row-1", "物品一", "other-ref");
        let row = ImportRow { import_ref: String::new(), name: "无锚点".into(), ..Default::default() };
        let (_, created) = upsert_row(&conn, "g1", &row).unwrap();
        assert!(created, "空 ref 不允许按 id 兜底（ref 就是 id 的极端自匹配）");
    }

    #[test]
    fn csv_import_builds_location_hierarchy_without_location_refs_on_locations() {
        let conn = mem_conn();
        let (loc_type, item_type) = super::super::taxonomy::seed_defaults(&conn, "g1").unwrap();
        // A plain item sharing the path segment's name must not be mistaken for a location.
        conn.execute(
            "INSERT INTO entities (id, group_id, name, entity_type_id, created_at, updated_at)
             VALUES ('same-name', 'g1', '书房', ?1, '2026-01-02T00:00:00Z', '2026-01-02T00:00:00Z')",
            params![item_type],
        )
        .unwrap();
        let row = ImportRow {
            import_ref: "imp-1".into(),
            name: "台灯".into(),
            location_path: "书房 / 书柜 / 上层".into(),
            tags: vec!["照明".into()],
            ..Default::default()
        };
        let (id, created) = upsert_row(&conn, "g1", &row).unwrap();
        assert!(created);

        // Every path segment is a location entity linked only through parent_id.
        let mut parent: Option<String> = None;
        for name in ["书房", "书柜", "上层"] {
            let (loc_id, loc_parent, loc_location, is_loc): (String, Option<String>, Option<String>, i64) = conn
                .query_row(
                    "SELECT e.id, e.parent_id, e.location_id, et.is_location
                       FROM entities e JOIN entity_types et ON et.id = e.entity_type_id
                      WHERE e.group_id = 'g1' AND e.name = ?1 AND et.is_location = 1",
                    params![name],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .unwrap();
            assert_eq!(is_loc, 1);
            assert_eq!(loc_parent, parent, "{name} parent chain");
            assert_eq!(loc_location, None, "locations express hierarchy via parent_id only");
            parent = Some(loc_id);
        }
        // The imported item uses the default Item type and points at the leaf location.
        let (row_type, loc_id): (String, Option<String>) = conn
            .query_row(
                "SELECT entity_type_id, location_id FROM entities WHERE id = ?1",
                params![id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(row_type, item_type);
        assert_eq!(loc_id, parent);
        assert_ne!(row_type, loc_type);
        // Re-importing the same path is idempotent and still validates.
        let (again_id, again_created) = upsert_row(&conn, "g1", &row).unwrap();
        assert_eq!(again_id, id);
        assert!(!again_created);
        let locations: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM entities e JOIN entity_types et ON et.id = e.entity_type_id
                  WHERE e.group_id = 'g1' AND et.is_location = 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(locations, 3, "no duplicate locations on re-import");
    }

    #[test]
    fn csv_import_rejects_reference_colliding_with_location_entity() {
        let conn = mem_conn();
        let loc_id = resolve_location_path(&conn, "g1", "厨房").unwrap().unwrap();
        let row = ImportRow {
            import_ref: loc_id.clone(),
            name: "误撞位置".into(),
            location_path: "厨房".into(),
            ..Default::default()
        };
        let err = upsert_row(&conn, "g1", &row).unwrap_err();
        assert!(matches!(err, crate::error::AppError::Validation(ref m) if m.contains("位置实体")), "unexpected: {err:?}");
        // The location row must stay untouched: no name overwrite, no location_id,
        // and its own import anchor (its id, seeded on creation) must survive.
        let (name, parent, location, import_ref): (String, Option<String>, Option<String>, String) = conn
            .query_row(
                "SELECT name, parent_id, location_id, import_ref FROM entities WHERE id = ?1",
                params![loc_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(name, "厨房");
        assert_eq!(parent, None);
        assert_eq!(location, None);
        assert_eq!(import_ref, loc_id);
    }

    fn seed_with_location_tags_and_field(conn: &Connection) -> (String, String) {
        seed_item(conn, "row-1", "物品一", "ref-1");
        let loc = super::resolve_location_path(conn, "g1", "Home / Office").unwrap().unwrap();
        let tag = super::resolve_tag(conn, "g1", "家电").unwrap();
        conn.execute(
            "UPDATE entities SET location_id = ?1 WHERE id = 'row-1'",
            params![loc],
        ).unwrap();
        conn.execute(
            "INSERT INTO entity_tags (entity_id, tag_id) VALUES ('row-1', ?1)",
            params![tag],
        ).unwrap();
        conn.execute(
            "INSERT INTO entity_fields (id, entity_id, name, type, text_value)
             VALUES ('f-1', 'row-1', '备注', 'text', '原值')",
            [],
        ).unwrap();
        (loc, tag)
    }

    #[test]
    fn upsert_missing_columns_keep_location_tags_and_fields() {
        let conn = mem_conn();
        let (loc, _) = seed_with_location_tags_and_field(&conn);
        let row = ImportRow {
            import_ref: "ref-1".into(),
            name: "改名".into(),
            ..Default::default()
        };
        upsert_row(&conn, "g1", &row).unwrap();
        let stored: Option<String> = conn
            .query_row("SELECT location_id FROM entities WHERE id = 'row-1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(stored, Some(loc), "缺 HB.location 列必须保留原位置");
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM entity_tags WHERE entity_id = 'row-1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1, "缺 HB.tags 列必须保留原标签");
        let f: String = conn
            .query_row("SELECT text_value FROM entity_fields WHERE entity_id = 'row-1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(f, "原值", "缺 HB.field.* 列必须保留原字段");
    }

    #[test]
    fn upsert_present_empty_columns_clear_location_tags_and_fields() {
        let conn = mem_conn();
        seed_with_location_tags_and_field(&conn);
        let row = ImportRow {
            import_ref: "ref-1".into(),
            name: "改名".into(),
            has_location: true,
            has_tags: true,
            has_fields: true,
            ..Default::default()
        };
        upsert_row(&conn, "g1", &row).unwrap();
        let stored: Option<String> = conn
            .query_row("SELECT location_id FROM entities WHERE id = 'row-1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(stored, None, "列出现但为空 = 清空位置");
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM entity_tags WHERE entity_id = 'row-1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0, "列出现但为空 = 清空标签");
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM entity_fields WHERE entity_id = 'row-1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0, "列出现但为空 = 清空字段");
    }

    #[test]
    fn upsert_archived_respects_column_presence() {
        let conn = mem_conn();
        seed_item(&conn, "row-1", "物品一", "ref-1");
        let archived = |conn: &Connection| -> i64 {
            conn.query_row("SELECT archived FROM entities WHERE id = 'row-1'", [], |r| r.get(0)).unwrap()
        };
        upsert_row(&conn, "g1", &ImportRow {
            import_ref: "ref-1".into(), name: "物品一".into(), archived: Some(true),
            ..Default::default()
        }).unwrap();
        assert_eq!(archived(&conn), 1, "显式 HB.archived=true 必须落库");
        upsert_row(&conn, "g1", &ImportRow {
            import_ref: "ref-1".into(), name: "物品一".into(), archived: None,
            ..Default::default()
        }).unwrap();
        assert_eq!(archived(&conn), 1, "缺 HB.archived 列必须保留原值");
        upsert_row(&conn, "g1", &ImportRow {
            import_ref: "ref-1".into(), name: "物品一".into(), archived: Some(false),
            ..Default::default()
        }).unwrap();
        assert_eq!(archived(&conn), 0, "显式 false 必须覆盖，不能用 Option 丢语义");
    }
}
