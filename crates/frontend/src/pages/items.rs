//! 物品列表 / 新建编辑表单 / 物品详情页。位置管理见 locations 模块。

use leptos::ev;
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::hooks::use_params_map;
use wasm_bindgen_futures::JsFuture;

use common::dto::{
    EntityCreate, EntityFieldData, EntityOut, EntityPatch, EntityTypeOut, EntityUpdate,
    ItemAttachment, TagSummary, TreeItem,
};

use crate::api;
use crate::pages::locations::{is_low_stock, loc_icon};

type Ts = chrono::DateTime<chrono::Utc>;

/// 将 input[type=date] 的 "YYYY-MM-DD" 解析为 UTC 时间。
fn parse_date(s: &str) -> Option<Ts> {
    chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d")
        .ok()
        .and_then(|d| d.and_hms_opt(0, 0, 0))
        .map(|dt| chrono::DateTime::from_naive_utc_and_offset(dt, chrono::Utc))
}

/// 时间格式化为 date input 需要的 "YYYY-MM-DD"。
fn fmt_date(d: Option<Ts>) -> String {
    d.map(|dt| dt.format("%Y-%m-%d").to_string()).unwrap_or_default()
}

/// 页面展示用日期（空值显示破折号）。
fn show_date(d: Option<Ts>) -> String {
    d.map(|dt| dt.format("%Y-%m-%d").to_string()).unwrap_or_else(|| "—".to_string())
}


fn or_dash(s: &str) -> String {
    if s.trim().is_empty() { "—".to_string() } else { s.to_string() }
}

/// 浏览器整页跳转。
fn goto(path: &str) {
    if let Some(w) = web_sys::window() {
        let _ = w.location().set_href(path);
    }
}

/// 扁平化位置树，返回 (id, 带缩进的名称)。
fn flatten_locations(items: &[TreeItem], depth: usize, out: &mut Vec<(String, String)>) {
    for item in items {
        let label = if depth == 0 { item.name.clone() } else { format!("{}└ {}", "　".repeat(depth), item.name) };
        out.push((item.id.clone(), label));
        flatten_locations(&item.children, depth + 1, out);
    }
}

fn tag_color(t: &TagSummary) -> String {
    let c = t.color.trim();
    if c.is_empty() { "#3b82f6".to_string() } else { c.to_string() }
}

/// 自定义字段值展示。
fn field_display(f: &EntityFieldData) -> String {
    match f.kind.as_str() {
        "number" => f.number_value.to_string(),
        "boolean" => if f.boolean_value { "是".into() } else { "否".into() },
        "time" => if f.time_value.trim().is_empty() { "—".into() } else { f.time_value.clone() },
        _ => if f.text_value.trim().is_empty() { "—".into() } else { f.text_value.clone() },
    }
}

fn field_kind_label(kind: &str) -> &'static str {
    match kind {
        "number" => "数字",
        "boolean" => "布尔",
        "time" => "时间",
        _ => "文本",
    }
}

fn attachment_kind_label(kind: &str) -> &'static str {
    match kind {
        "photo" => "照片",
        "document" => "文档",
        "manual" => "说明书",
        "receipt" => "票据",
        _ => "附件",
    }
}

fn attachment_icon(kind: &str) -> &'static str {
    match kind {
        "document" => "📄",
        "manual" => "📘",
        "receipt" => "🧾",
        _ => "📎",
    }
}

fn human_size(bytes: i64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

/// 物品列表页（搜索 + 筛选 + 排序 + 分页）。固定只查询物品（is_location=false）。
#[component]
pub fn ItemsPage() -> impl IntoView {
    let query = RwSignal::new(String::new());
    let page = RwSignal::new(1i64);
    // Structured filter controls (backend already supports all of these).
    let tag_filter = RwSignal::new(String::new());
    let type_filter = RwSignal::new(String::new());
    let location_filter = RwSignal::new(String::new());
    let only_photo = RwSignal::new(false);
    let only_without_photo = RwSignal::new(false);
    let negate_tags = RwSignal::new(false);
    let match_all_tags = RwSignal::new(false);
    let low_stock = RwSignal::new(false);
    let include_archived = RwSignal::new(false);
    let order_by = RwSignal::new("name".to_string());
    let order_direction = RwSignal::new("asc".to_string());
    let tag_options = LocalResource::new(|| async move { api::tags().await });
    let type_options = LocalResource::new(|| async move { api::entity_types().await });
    let location_tree = LocalResource::new(|| async move { api::locations_tree().await });
    let results = LocalResource::new(move || {
        let (q, p) = (query.get(), page.get());
        let (tag, typ, loc) = (tag_filter.get(), type_filter.get(), location_filter.get());
        let (photo, no_photo, stock, archived) = (only_photo.get(), only_without_photo.get(), low_stock.get(), include_archived.get());
        let (neg, all_tags) = (negate_tags.get(), match_all_tags.get());
        let (order, direction) = (order_by.get(), order_direction.get());
        async move {
            let mut opts = api::EntityQuery::default();
            opts.q = q.trim().to_string();
            opts.page = p.max(1);
            opts.page_size = 25;
            opts.is_location = Some(false);
            opts.include_archived = archived;
            if !tag.is_empty() {
                opts.tag_ids.push(tag);
            }
            if !typ.is_empty() {
                opts.entity_type_ids.push(typ);
            }
            if !loc.is_empty() {
                opts.parent_ids.push(loc);
            }
            opts.only_with_photo = photo;
            opts.only_without_photo = no_photo;
            let has_tag_filter = !opts.tag_ids.is_empty();
            opts.negate_tags = neg && has_tag_filter;
            opts.match_all_tags = all_tags && has_tag_filter;
            opts.low_stock = stock;
            opts.order_by = order;
            opts.order_direction = direction;
            api::entities_query(&opts).await
        }
    });
    let has_active_filter = move || {
        !query.get().trim().is_empty()
            || !tag_filter.get().is_empty()
            || !type_filter.get().is_empty()
            || !location_filter.get().is_empty()
            || only_photo.get()
            || only_without_photo.get()
            || negate_tags.get()
            || match_all_tags.get()
            || low_stock.get()
            || include_archived.get()
    };
    let reset_filters = move |_| {
        query.set(String::new());
        tag_filter.set(String::new());
        type_filter.set(String::new());
        location_filter.set(String::new());
        only_photo.set(false);
        only_without_photo.set(false);
        negate_tags.set(false);
        match_all_tags.set(false);
        low_stock.set(false);
        include_archived.set(false);
        order_by.set("name".into());
        order_direction.set("asc".into());
        page.set(1);
        results.refetch();
    };
    let refresh = move || {
        page.set(1);
        results.refetch();
    };

    view! {
        <div class="page">
            <div class="page-header">
                <div class="page-heading">
                    <h1 class="page-title">"物品"</h1>
                    <p class="page-subtitle">"管理所有物品的库存、位置、价格与标签；位置实体请到「位置管理」维护。"</p>
                </div>
                <div class="page-actions">
                    <a class="btn btn-primary" href="/items/new">"＋ 新建物品"</a>
                </div>
            </div>

            <div class="card">
                <form class="search-bar" role="search" on:submit=move |ev: ev::SubmitEvent| {
                    ev.prevent_default();
                    refresh();
                }>
                    <input type="search" placeholder="搜索名称、描述、序列号、备注…" aria-label="搜索物品" bind:value=query />
                    <button type="submit" class="btn btn-primary">"搜索"</button>
                    <button type="button" class="btn btn-secondary" on:click=reset_filters>"重置"</button>
                </form>

                <div class="filters" style="margin-top:14px">
                    <label class="filter-field">"标签"
                        <select on:change=move |ev: ev::Event| { tag_filter.set(event_target_value(&ev)); refresh(); }>
                            <option value="">"全部标签"</option>
                            {move || match tag_options.get() {
                                Some(Ok(list)) => list.into_iter().map(|t| {
                                    let tid = t.id.clone();
                                    view! { <option value=tid>{t.name}</option> }
                                }).collect_view().into_any(),
                                Some(Err(e)) => view! { <option value="" disabled>{format!("标签加载失败：{}", e.message)}</option> }.into_any(),
                                None => view! { <option value="" disabled>"标签加载中…"</option> }.into_any(),
                            }}
                        </select>
                    </label>
                    <label class="filter-field">"类型"
                        <select on:change=move |ev: ev::Event| { type_filter.set(event_target_value(&ev)); refresh(); }>
                            <option value="">"全部类型"</option>
                            {move || match type_options.get() {
                                Some(Ok(list)) => list.into_iter().filter(|t| !t.is_location).map(|t| {
                                    let tid = t.id.clone();
                                    view! { <option value=tid>{t.name}</option> }
                                }).collect_view().into_any(),
                                Some(Err(e)) => view! { <option value="" disabled>{format!("类型加载失败：{}", e.message)}</option> }.into_any(),
                                None => view! { <option value="" disabled>"类型加载中…"</option> }.into_any(),
                            }}
                        </select>
                    </label>
                    <label class="filter-field">"位置"
                        <select on:change=move |ev: ev::Event| { location_filter.set(event_target_value(&ev)); refresh(); }>
                            <option value="">"全部位置"</option>
                            {move || match location_tree.get() {
                                Some(Ok(tree)) => {
                                    let mut opts: Vec<(String, String)> = Vec::new();
                                    flatten_locations(&tree, 0, &mut opts);
                                    opts.into_iter().map(|(lid, lname)| {
                                        view! { <option value=lid>{lname}</option> }
                                    }).collect_view().into_any()
                                }
                                Some(Err(e)) => view! { <option value="" disabled>{format!("位置加载失败：{}", e.message)}</option> }.into_any(),
                                None => view! { <option value="" disabled>"位置加载中…"</option> }.into_any(),
                            }}
                        </select>
                    </label>
                    <label class="filter-field">"排序"
                        <select on:change=move |ev: ev::Event| { order_by.set(event_target_value(&ev)); refresh(); }>
                            <option value="name" selected>"名称"</option>
                            <option value="updatedAt">"更新时间"</option>
                            <option value="createdAt">"创建时间"</option>
                            <option value="purchasePrice">"价格"</option>
                            <option value="quantity">"数量"</option>
                        </select>
                    </label>
                    <label class="filter-field">"方向"
                        <select on:change=move |ev: ev::Event| { order_direction.set(event_target_value(&ev)); refresh(); }>
                            <option value="asc" selected>"升序"</option>
                            <option value="desc">"降序"</option>
                        </select>
                    </label>
                    <div class="filter-checks">
                        <label class="checkbox">
                            <input type="checkbox" bind:checked=only_photo on:change=move |_| { if only_photo.get_untracked() { only_without_photo.set(false); } refresh(); } />
                            "仅带照片"
                        </label>
                        <label class="checkbox">
                            <input type="checkbox" bind:checked=only_without_photo on:change=move |_| { if only_without_photo.get_untracked() { only_photo.set(false); } refresh(); } />
                            "仅无照片"
                        </label>
                        <label class="checkbox" title="所选标签需全部匹配（默认任一匹配）">
                            <input type="checkbox" bind:checked=match_all_tags on:change=move |_| { if match_all_tags.get_untracked() { negate_tags.set(false); } refresh(); } />
                            "匹配全部标签"
                        </label>
                        <label class="checkbox" title="排除带有任一所选标签的物品（与「匹配全部标签」互斥）">
                            <input type="checkbox" bind:checked=negate_tags on:change=move |_| { if negate_tags.get_untracked() { match_all_tags.set(false); } refresh(); } />
                            "排除所选标签"
                        </label>
                        <label class="checkbox">
                            <input type="checkbox" bind:checked=low_stock on:change=move |_| refresh() />
                            "低库存"
                        </label>
                        <label class="checkbox">
                            <input type="checkbox" bind:checked=include_archived on:change=move |_| refresh() />
                            "含已归档"
                        </label>
                    </div>
                </div>
            </div>

            <Suspense fallback={|| view! { <div class="card"><p class="loading-text" role="status">"正在加载物品…"</p></div> }}>
                {move || Suspend::new(async move {
                    match results.get() {
                        None => view! { <div class="card"><p class="loading-text">"正在加载物品…"</p></div> }.into_any(),
                        Some(Err(err)) => view! {
                            <div class="notice notice-error" role="alert">
                                <div>
                                    <strong>"物品加载失败"</strong>
                                    <div>{err.message}</div>
                                    <div class="notice-actions">
                                        <button type="button" class="btn btn-secondary btn-sm" on:click=move |_| results.refetch()>"重试"</button>
                                    </div>
                                </div>
                            </div>
                        }.into_any(),
                        Some(Ok(page_data)) => {
                            let total = page_data.total;
                            let cur = page_data.page;
                            let page_size = page_data.page_size.max(1);
                            // 空结果时也保证至少有一页，避免越界后无法返回。
                            let pages = ((total + page_size - 1) / page_size).max(1);
                            if page_data.items.is_empty() {
                                let filtered = has_active_filter();
                                return view! {
                                    <div class="empty-state">
                                        <span class="empty-icon">"📦"</span>
                                        <span class="empty-title">{if filtered { "没有符合条件的物品" } else { "还没有物品" }}</span>
                                        <span class="empty-text">{if filtered { "试试调整或重置筛选条件，也可以新建物品。" } else { "创建第一件物品，记录数量、价格、位置与保修信息。" }}</span>
                                        <div class="page-actions">
                                            {filtered.then(|| view! { <button type="button" class="btn btn-secondary" on:click=reset_filters>"重置筛选"</button> })}
                                            <a class="btn btn-primary" href="/items/new">"＋ 新建物品"</a>
                                        </div>
                                    </div>
                                    <div class="pager">
                                        <span>{format!("第 {cur} / {pages} 页 · 共 {total} 件")}</span>
                                        <div class="pager-controls">
                                            <button type="button" class="btn btn-secondary btn-sm" disabled=cur <= 1 on:click=move |_| page.update(|p| *p = (*p - 1).max(1))>"← 上一页"</button>
                                            <button type="button" class="btn btn-secondary btn-sm" disabled=cur >= pages on:click=move |_| page.update(|p| *p += 1)>"下一页 →"</button>
                                        </div>
                                    </div>
                                }.into_any();
                            }
                            view! {
                                <div class="card">
                                    <div class="card-header">
                                        <div>
                                            <h2 class="card-title">"物品清单"</h2>
                                            <p class="card-subtitle">{format!("共 {total} 件物品 · 点击名称查看详情；数量不超过最低数量时标记为低库存。")}</p>
                                        </div>
                                        <div class="card-header-actions">
                                            <span class="badge badge-muted">{format!("第 {cur} / {pages} 页")}</span>
                                        </div>
                                    </div>
                                    <div class="table-wrap">
                                        <table class="table items-table">
                                            <thead>
                                                <tr>
                                                    <th>"物品"</th>
                                                    <th>"类型"</th>
                                                    <th>"数量"</th>
                                                    <th>"购买价格"</th>
                                                    <th>"总价"</th>
                                                    <th>"位置"</th>
                                                    <th>"更新时间"</th>
                                                    <th>"标签"</th>
                                                </tr>
                                            </thead>
                                            <tbody>
                                                {page_data.items.into_iter().map(|it| {
                                                    let iid = it.id.clone();
                                                    let low = is_low_stock(&it);
                                                    let thumb = it.thumbnail_id.clone().map(|tid| api::attachment_url(&iid, &tid));
                                                    let loc = it.location.as_ref().map(|l| l.name.clone()).unwrap_or_else(|| "未设置".into());
                                                    let upd = it.updated_at.format("%Y-%m-%d").to_string();
                                                    let type_name = it.entity_type.as_ref().map(|t| t.name.clone()).unwrap_or_else(|| "—".into());
                                                    let archived = it.archived;
                                                    let tags = it.tags.clone();
                                                    let min_q = it.min_quantity;
                                                    let name = it.name.clone();
                                                    let alt = format!("{name} 缩略图");
                                                    view! {
                                                        <tr>
                                                            <td>
                                                                <div class="cell-item">
                                                                    {match thumb {
                                                                        Some(src) => view! { <img class="thumb" src=src alt=alt loading="lazy" /> }.into_any(),
                                                                        None => view! { <span class="thumb thumb-placeholder" aria-hidden="true">"📦"</span> }.into_any(),
                                                                    }}
                                                                    <div class="cell-item-text">
                                                                        <a class="cell-primary" href=format!("/items/{iid}")>{name}</a>
                                                                        <div class="cell-sub">
                                                                            {archived.then(|| view! { <span class="badge badge-muted">"已归档"</span> })}
                                                                            {(low).then(|| view! { <span class="badge badge-danger">"低库存"</span> })}
                                                                        </div>
                                                                    </div>
                                                                </div>
                                                            </td>
                                                            <td><span class="badge badge-muted">{type_name}</span></td>
                                                            <td class=if low { "qty-low" } else { "qty-ok" }>
                                                                {it.quantity}
                                                                <div class="cell-sub">{format!("最低 {min_q}")}</div>
                                                            </td>
                                                            <td class="price-cell">{format!("¥{:.2}", it.purchase_price)}</td>
                                                            <td class="price-cell">{format!("¥{:.2}", it.total_price)}</td>
                                                            <td>{loc}</td>
                                                            <td class="nowrap">{upd}</td>
                                                            <td>
                                                                {if tags.is_empty() {
                                                                    view! { <span class="muted">"—"</span> }.into_any()
                                                                } else {
                                                                    view! {
                                                                        <div class="tag-list">
                                                                            {tags.into_iter().take(3).map(|t| {
                                                                                let color = tag_color(&t);
                                                                                view! { <span class="tag"><span class="tag-dot" style=format!("background-color: {color};")></span>{t.name}</span> }
                                                                            }).collect_view()}
                                                                        </div>
                                                                    }.into_any()
                                                                }}
                                                            </td>
                                                        </tr>
                                                    }
                                                }).collect_view()}
                                            </tbody>
                                        </table>
                                    </div>
                                    <div class="pager" style="margin-top:12px">
                                        <span>{format!("第 {cur} / {pages} 页，共 {total} 件")}</span>
                                        <div class="pager-controls">
                                            <button type="button" class="btn btn-secondary btn-sm" disabled=cur <= 1 on:click=move |_| page.update(|p| *p = (*p - 1).max(1))>"← 上一页"</button>
                                            <button type="button" class="btn btn-secondary btn-sm" disabled=cur >= pages on:click=move |_| page.update(|p| *p += 1)>"下一页 →"</button>
                                        </div>
                                    </div>
                                </div>
                            }.into_any()
                        }
                    }
                })}
            </Suspense>
        </div>
    }
}
// 位置管理（位置列表与位置详情）独立维护在 pages/locations.rs，并在本模块再导出以保持路由引用稳定。
pub use crate::pages::locations::{LocationDetailPage, LocationsPage};

fn parse_num_field(raw: &str, label: &str, default: f64) -> Result<f64, String> {
    let t = raw.trim();
    if t.is_empty() {
        return Ok(default);
    }
    match t.parse::<f64>() {
        Ok(v) if v.is_finite() => Ok(v),
        _ => Err(format!("{label}必须是有效数字")),
    }
}

/// 物品新建 / 编辑页。
#[component]
pub fn ItemFormPage() -> impl IntoView {
    let params = use_params_map();
    // 路由带 id 即编辑，否则新建。
    let id = move || params.get().get("id").filter(|s| !s.is_empty());

    // 编辑模式下加载原实体（新建时直接返回 Ok(None)）。
    let entity_res = LocalResource::new(move || {
        let edit_id = id();
        async move {
            match edit_id {
                None => Ok(None),
                Some(iid) => api::entity(&iid).await.map(Some),
            }
        }
    });
    let types = LocalResource::new(move || api::entity_types());
    let locations = LocalResource::new(move || api::locations_tree());
    let tag_options = LocalResource::new(move || api::tags());

    // 表单信号：数字字段用 String 信号 + 校验解析。
    let name = RwSignal::new(String::new());
    let description = RwSignal::new(String::new());
    let entity_type_id = RwSignal::new(String::new());
    let location_id = RwSignal::new(String::new());
    let quantity = RwSignal::new("1".to_string());
    let min_quantity = RwSignal::new("0".to_string());
    let manufacturer = RwSignal::new(String::new());
    let model_number = RwSignal::new(String::new());
    let serial_number = RwSignal::new(String::new());
    let purchase_price = RwSignal::new("0".to_string());
    let purchase_date = RwSignal::new(String::new());
    let purchase_from = RwSignal::new(String::new());
    let warranty_expires = RwSignal::new(String::new());
    let notes = RwSignal::new(String::new());
    let selected_tags = RwSignal::new(Vec::<String>::new());
    // 自定义字段编辑器：名称 / 类型 / 值，提交时整体替换。
    let custom_fields = RwSignal::new(Vec::<EntityFieldData>::new());
    let new_field_name = RwSignal::new(String::new());
    let new_field_value = RwSignal::new(String::new());
    let new_field_kind = RwSignal::new("text".to_string());
    let field_seq = RwSignal::new(0usize);
    let field_error = RwSignal::new(None::<String>);
    // 编辑时保留原实体，提交时复制表单未覆盖的全部字段。
    let loaded = RwSignal::new(None::<EntityOut>);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);

    // 实体加载完成后预填表单。
    Effect::new(move |_| {
        if let Some(Ok(Some(e))) = entity_res.get() {
            name.set(e.summary.name.clone());
            description.set(e.summary.description.clone());
            entity_type_id.set(
                e.summary
                    .entity_type
                    .as_ref()
                    .map(|t| t.id.clone())
                    .unwrap_or_default(),
            );
            location_id.set(e.summary.location_id.clone().unwrap_or_default());
            quantity.set(e.summary.quantity.to_string());
            min_quantity.set(e.summary.min_quantity.to_string());
            purchase_price.set(e.summary.purchase_price.to_string());
            purchase_date.set(fmt_date(e.purchase_date));
            warranty_expires.set(fmt_date(e.summary.warranty_expires));
            manufacturer.set(e.manufacturer.clone());
            model_number.set(e.model_number.clone());
            serial_number.set(e.serial_number.clone());
            purchase_from.set(e.purchase_from.clone());
            notes.set(e.notes.clone());
            custom_fields.set(e.fields.clone());
            selected_tags.set(e.summary.tags.iter().map(|t| t.id.clone()).collect());
            loaded.set(Some(e));
        }
    });

    let add_field = move |_| {
        let field_name = new_field_name.get().trim().to_string();
        if field_name.is_empty() {
            field_error.set(Some("请先填写自定义字段名".to_string()));
            return;
        }
        let kind = new_field_kind.get();
        let value = new_field_value.get();
        let number = if kind == "number" {
            match value.trim().parse::<f64>() {
                Ok(n) if n.is_finite() => n,
                _ => {
                    if value.trim().is_empty() { 0.0 } else {
                        field_error.set(Some("数字类型自定义字段的值必须是数字".to_string()));
                        return;
                    }
                }
            }
        } else {
            0.0
        };
        if custom_fields.get_untracked().iter().any(|f| f.name == field_name) {
            field_error.set(Some(format!("已存在名为「{field_name}」的自定义字段")));
            return;
        }
        let seq = field_seq.get();
        field_seq.set(seq + 1);
        custom_fields.update(|fs| fs.push(EntityFieldData {
            id: format!("tmp-{seq}"),
            name: field_name,
            text_value: if kind == "text" { value.clone() } else { String::new() },
            number_value: number,
            boolean_value: kind == "boolean" && (value == "true" || value == "1"),
            time_value: if kind == "time" { value.clone() } else { String::new() },
            kind,
        }));
        new_field_name.set(String::new());
        new_field_value.set(String::new());
        field_error.set(None);
    };

    let on_submit = move |ev: ev::SubmitEvent| {
        ev.prevent_default();
        if busy.get_untracked() {
            return;
        }
        let n = name.get().trim().to_string();
        if n.is_empty() {
            error.set(Some("名称不能为空".to_string()));
            return;
        }
        let et = entity_type_id.get();
        if et.is_empty() {
            error.set(Some("请选择物品类型".to_string()));
            return;
        }
        let d = description.get();
        let loc = location_id.get();
        let location = if loc.is_empty() { None } else { Some(loc) };
        let qty = match parse_num_field(&quantity.get(), "数量", 1.0) {
            Ok(v) => v,
            Err(m) => { error.set(Some(m)); return; }
        };
        let min_qty = match parse_num_field(&min_quantity.get(), "最低数量", 0.0) {
            Ok(v) => v,
            Err(m) => { error.set(Some(m)); return; }
        };
        let price = match parse_num_field(&purchase_price.get(), "购买价格", 0.0) {
            Ok(v) => v,
            Err(m) => { error.set(Some(m)); return; }
        };
        if qty < 0.0 || min_qty < 0.0 || price < 0.0 {
            error.set(Some("数量、最低数量和购买价格不能为负数".to_string()));
            return;
        }
        let pd = parse_date(&purchase_date.get());
        let we = parse_date(&warranty_expires.get());
        let man = manufacturer.get();
        let model = model_number.get();
        let serial = serial_number.get();
        let from = purchase_from.get();
        let note = notes.get();
        let tag_ids = selected_tags.get();
        let edit_id = id();
        let base = loaded.get();
        let field_values = custom_fields.get();
        error.set(None);
        busy.set(true);

        spawn_local(async move {
            let result = match (edit_id, base) {
                (Some(iid), Some(e)) => {
                    let parent_id = e.summary.parent.as_ref().map(|p| p.id.clone());
                    let req = EntityUpdate {
                        name: n,
                        description: d,
                        entity_type_id: et,
                        parent_id,
                        location_id: location,
                        quantity: qty,
                        min_quantity: min_qty,
                        tag_ids,
                        archived: e.summary.archived,
                        insured: e.summary.insured,
                        asset_id: e.summary.asset_id,
                        manufacturer: man,
                        model_number: model,
                        serial_number: serial,
                        notes: note,
                        lifetime_warranty: e.lifetime_warranty,
                        warranty_expires: we,
                        warranty_details: e.warranty_details.clone(),
                        purchase_date: pd,
                        purchase_from: from,
                        purchase_price: price,
                        sold_date: e.summary.sold_date,
                        sold_to: e.sold_to.clone(),
                        sold_price: e.summary.sold_price,
                        sold_notes: e.sold_notes.clone(),
                        reminder_date: e.summary.reminder_date,
                        reminder_note: e.reminder_note.clone(),
                        sync_child_entity_locations: e.sync_child_entity_locations,
                        fields: field_values.clone(),
                    };
                    match serde_json::to_value(req) {
                        Ok(body) => api::update_entity(&iid, &body).await.map(|out| out.summary.id),
                        Err(_) => Err(api::ApiError { code: "ENCODE".into(), message: "提交数据编码失败".into() }),
                    }
                }
                (Some(_), None) => Err(api::ApiError {
                    code: "NOT_LOADED".into(),
                    message: "物品数据尚未加载完成，请稍后重试".into(),
                }),
                (None, _) => {
                    let req = EntityCreate {
                        name: n,
                        description: d,
                        entity_type_id: et,
                        parent_id: None,
                        location_id: location,
                        quantity: qty,
                        min_quantity: min_qty,
                        tag_ids,
                        manufacturer: man,
                        model_number: model,
                        serial_number: serial,
                        notes: note,
                        purchase_price: price,
                        purchase_date: pd,
                        purchase_from: from,
                        warranty_expires: we,
                        fields: field_values,
                    };
                    api::create_entity(&req).await.map(|out| out.summary.id)
                }
            };
            busy.set(false);
            match result {
                Ok(new_id) => goto(&format!("/items/{new_id}")),
                Err(e) => error.set(Some(e.message)),
            }
        });
    };

    let form_view = move || {
        let editing_entity = loaded.get();
        let cancel_href = match id() {
            Some(iid) => format!("/items/{iid}"),
            None => "/items".to_string(),
        };
        view! {
            <div class="section-stack">
                <div class="notice notice-info">
                    <div>"编辑物品时会保留原有归档状态、投保标记、资产编号、出售信息、提醒、备注、保养与字段配置；此处只需更新下方表单内容。"</div>
                </div>
                <form class="section-stack" on:submit=on_submit>
                    <section class="card form-section">
                        <div class="card-header">
                            <div>
                                <h2 class="card-title">"基本信息"</h2>
                                <p class="card-subtitle">"名称与类型为必填项；数量、最低数量用于低库存提醒。"</p>
                            </div>
                        </div>
                        <div class="form-grid">
                            <label class="field">
                                <span class="field-label">"名称"<span class="field-required">" *"</span></span>
                                <input type="text" required placeholder="例如：机械键盘" bind:value=name />
                            </label>
                            <label class="field">
                                <span class="field-label">"类型"<span class="field-required">" *"</span></span>
                                <Suspense fallback=|| view! { <select disabled><option>"加载中…"</option></select> }>
                                    {move || Suspend::new(async move {
                                        match types.get() {
                                            Some(Ok(all)) => {
                                                let opts: Vec<EntityTypeOut> = all.into_iter().filter(|t| !t.is_location).collect();
                                                if opts.is_empty() {
                                                    return view! {
                                                        <div class="field-hint">
                                                            "尚未配置物品类型，请先到 "<a href="/types">"类型管理"</a>" 创建。"
                                                        </div>
                                                    }.into_any();
                                                }
                                                view! {
                                                    <select on:change=move |ev: ev::Event| entity_type_id.set(event_target_value(&ev))>
                                                        <option value="" prop:selected=move || entity_type_id.get().is_empty()>"请选择物品类型"</option>
                                                        {opts.into_iter().map(|t| {
                                                            let tid = t.id.clone();
                                                            let selected_id = tid.clone();
                                                            view! {
                                                                <option value=tid prop:selected=move || entity_type_id.get() == selected_id>{t.name}</option>
                                                            }
                                                        }).collect_view()}
                                                    </select>
                                                }.into_any()
                                            }
                                            Some(Err(e)) => view! {
                                                <div class="notice notice-error"><div>
                                                    {format!("类型加载失败：{}", e.message)}
                                                    <div class="notice-actions"><button type="button" class="btn btn-secondary btn-sm" on:click=move |_| types.refetch()>"重试"</button></div>
                                                </div></div>
                                            }.into_any(),
                                            None => view! { <select disabled><option>"加载中…"</option></select> }.into_any(),
                                        }
                                    })}
                                </Suspense>
                            </label>
                            <label class="field field-full">
                                <span class="field-label">"描述"</span>
                                <input type="text" placeholder="简短描述物品用途或特征" bind:value=description />
                            </label>
                            <label class="field">
                                <span class="field-label">"位置"</span>
                                <Suspense fallback=|| view! { <select disabled><option>"加载中…"</option></select> }>
                                    {move || Suspend::new(async move {
                                        match locations.get() {
                                            Some(Ok(tree)) => {
                                                let mut opts: Vec<(String, String)> = Vec::new();
                                                flatten_locations(&tree, 0, &mut opts);
                                                view! {
                                                    <select on:change=move |ev: ev::Event| location_id.set(event_target_value(&ev))>
                                                        <option value="" prop:selected=move || location_id.get().is_empty()>"无位置"</option>
                                                        {opts.into_iter().map(|(lid, lname)| {
                                                            let selected_id = lid.clone();
                                                            view! {
                                                                <option value=lid prop:selected=move || location_id.get() == selected_id>{lname}</option>
                                                            }
                                                        }).collect_view()}
                                                    </select>
                                                }.into_any()
                                            }
                                            Some(Err(e)) => view! {
                                                <div class="field-hint">
                                                    {format!("位置加载失败：{} ", e.message)}
                                                    <button type="button" class="btn btn-ghost btn-sm" on:click=move |_| locations.refetch()>"重试"</button>
                                                </div>
                                            }.into_any(),
                                            None => view! { <select disabled><option>"加载中…"</option></select> }.into_any(),
                                        }
                                    })}
                                </Suspense>
                                <span class="field-hint">"可到 "<a href="/locations">"位置管理"</a>" 新建或调整位置树。"</span>
                            </label>
                            <label class="field">
                                <span class="field-label">"数量"</span>
                                <input type="number" step="any" min="0" bind:value=quantity />
                            </label>
                            <label class="field">
                                <span class="field-label">"最低数量"</span>
                                <input type="number" step="any" min="0" bind:value=min_quantity />
                                <span class="field-hint">"当数量不高于该值（且大于 0）时标记为低库存。"</span>
                            </label>
                            <div class="field field-full">
                                <span class="field-label">"标签"</span>
                                <div class="tag-picker">
                                    {move || match tag_options.get() {
                                        Some(Ok(list)) if list.is_empty() => view! {
                                            <div class="field-hint">"还没有标签，可先到 "<a href="/tags">"标签管理"</a>" 创建。"</div>
                                        }.into_any(),
                                        Some(Ok(list)) => list.into_iter().map(|t| {
                                            let tid = t.id.clone();
                                            let color = tag_color(&t);
                                            let tid_change = tid.clone();
                                            view! {
                                                <label class="tag-option" class:selected=move || selected_tags.get().contains(&tid)>
                                                    <input type="checkbox"
                                                        checked=move || selected_tags.get().contains(&tid_change)
                                                        on:change=move |ev: ev::Event| {
                                                            let on = event_target_checked(&ev);
                                                            let id = event_target_value(&ev);
                                                            selected_tags.update(|v| {
                                                                if on { if !v.contains(&id) { v.push(id); } }
                                                                else { v.retain(|x| x != &id); }
                                                            });
                                                        }
                                                        value=tid.clone() />
                                                    <span class="tag-dot" style=format!("background-color: {color};")></span>
                                                    <span>{t.name}</span>
                                                </label>
                                            }
                                        }).collect_view().into_any(),
                                        Some(Err(e)) => view! {
                                            <div class="notice notice-error"><div>
                                                {format!("标签加载失败：{}", e.message)}
                                                <div class="notice-actions"><button type="button" class="btn btn-secondary btn-sm" on:click=move |_| tag_options.refetch()>"重试"</button></div>
                                            </div></div>
                                        }.into_any(),
                                        None => view! { <span class="loading-text">"标签加载中…"</span> }.into_any(),
                                    }}
                                </div>
                            </div>
                        </div>
                    </section>

                    <section class="card form-section">
                        <div class="card-header">
                            <div>
                                <h2 class="card-title">"采购与保修"</h2>
                                <p class="card-subtitle">"记录制造商、型号、序列号、采购价格与保修期限（选填）。"</p>
                            </div>
                        </div>
                        <div class="form-grid">
                            <label class="field">
                                <span class="field-label">"制造商"</span>
                                <input type="text" bind:value=manufacturer />
                            </label>
                            <label class="field">
                                <span class="field-label">"型号"</span>
                                <input type="text" bind:value=model_number />
                            </label>
                            <label class="field">
                                <span class="field-label">"序列号"</span>
                                <input type="text" bind:value=serial_number />
                            </label>
                            <label class="field">
                                <span class="field-label">"购买渠道"</span>
                                <input type="text" placeholder="例如：官方商城 / 线下门店" bind:value=purchase_from />
                            </label>
                            <label class="field">
                                <span class="field-label">"购买价格"</span>
                                <input type="number" step="0.01" min="0" bind:value=purchase_price />
                            </label>
                            <label class="field">
                                <span class="field-label">"购买日期"</span>
                                <input type="date" bind:value=purchase_date />
                            </label>
                            <label class="field">
                                <span class="field-label">"保修到期"</span>
                                <input type="date" bind:value=warranty_expires />
                            </label>
                            {editing_entity.as_ref().map(|e| view! {
                                <div class="field">
                                    <span class="field-label">"已保存的补充信息"</span>
                                    <div class="field-hint">
                                        {format!(
                                            "资产编号 #{} · {} · {}",
                                            e.summary.asset_id,
                                            if e.summary.archived { "已归档" } else { "在用" },
                                            if e.lifetime_warranty { "终身保修" } else { "标准保修" },
                                        )}
                                    </div>
                                </div>
                            })}
                        </div>
                    </section>

                    <section class="card form-section">
                        <div class="card-header">
                            <div>
                                <h2 class="card-title">"备注"</h2>
                                <p class="card-subtitle">"补充使用说明、存放注意事项等。"</p>
                            </div>
                        </div>
                        <div class="form-grid">
                            <label class="field field-full">
                                <span class="field-label">"备注内容"</span>
                                <textarea rows="4" bind:value=notes></textarea>
                            </label>
                        </div>
                    </section>

                    <section class="card form-section">
                        <div class="card-header">
                            <div>
                                <h2 class="card-title">"自定义字段"</h2>
                                <p class="card-subtitle">"可保存文本、数字、布尔或时间类型的附加属性；类型决定提交时使用哪个字段值。"</p>
                            </div>
                        </div>
                        <div class="field-list">
                            {move || custom_fields.get().into_iter().enumerate().map(|(i, f)| {
                                let fname = f.name.clone();
                                let fkind = f.kind.clone();
                                let fvalue = match f.kind.as_str() {
                                    "number" => f.number_value.to_string(),
                                    "boolean" => f.boolean_value.to_string(),
                                    "time" => f.time_value.clone(),
                                    _ => f.text_value.clone(),
                                };
                                view! {
                                    <div class="field-row">
                                        <input type="text" aria-label="字段名" value=fname
                                            on:change=move |ev| {
                                                let v = event_target_value(&ev);
                                                custom_fields.update(|fs| fs[i].name = v);
                                            } />
                                        <select aria-label="字段类型" on:change=move |ev| {
                                            let v = event_target_value(&ev);
                                            custom_fields.update(|fs| fs[i].kind = v);
                                        }>
                                            <option value="text" selected=fkind == "text">"文本"</option>
                                            <option value="number" selected=fkind == "number">"数字"</option>
                                            <option value="boolean" selected=fkind == "boolean">"布尔"</option>
                                            <option value="time" selected=fkind == "time">"时间"</option>
                                        </select>
                                        <input type="text" aria-label="字段值" value=fvalue
                                            on:change=move |ev| {
                                                let v = event_target_value(&ev);
                                                custom_fields.update(|fs| {
                                                    let field = &mut fs[i];
                                                    match field.kind.as_str() {
                                                        "number" => field.number_value = v.parse().unwrap_or(0.0),
                                                        "boolean" => field.boolean_value = v.eq_ignore_ascii_case("true") || v == "1",
                                                        "time" => field.time_value = v,
                                                        _ => field.text_value = v,
                                                    }
                                                });
                                            } />
                                        <button type="button" class="btn btn-danger-ghost btn-sm" on:click=move |_| {
                                            custom_fields.update(|fs| { if i < fs.len() { fs.remove(i); } });
                                        }>"删除"</button>
                                    </div>
                                }
                            }).collect_view()}
                            <Show when=move || custom_fields.get().is_empty()>
                                <p class="field-hint">"暂无自定义字段。"</p>
                            </Show>
                        </div>
                        <div class="field-row">
                            <input type="text" placeholder="字段名（如：保修电话）" aria-label="新字段名" bind:value=new_field_name />
                            <select aria-label="新字段类型" bind:value=new_field_kind>
                                <option value="text">"文本"</option>
                                <option value="number">"数字"</option>
                                <option value="boolean">"布尔"</option>
                                <option value="time">"时间"</option>
                            </select>
                            <input type="text" placeholder="值（布尔填 true / false）" aria-label="新字段值" bind:value=new_field_value />
                            <button type="button" class="btn btn-secondary" on:click=add_field>"添加字段"</button>
                        </div>
                        <Show when=move || field_error.get().is_some()>
                            <p class="inline-error" role="alert">{move || field_error.get()}</p>
                        </Show>
                    </section>

                    <Show when=move || error.get().is_some()>
                        <div class="notice notice-error" role="alert"><div>{move || error.get()}</div></div>
                    </Show>
                    <div class="form-actions">
                        <button type="submit" class="btn btn-primary" disabled=move || busy.get()>
                            {move || if busy.get() { "保存中…" } else { "保存" }}
                        </button>
                        <a class="btn btn-secondary" href=cancel_href.clone()>"取消"</a>
                    </div>
                </form>
            </div>
        }.into_any()
    };

    view! {
        <div class="page">
            <nav class="breadcrumb" aria-label="面包屑">
                <a href="/items">"物品"</a>
                <span class="crumb-sep">"/"</span>
                <span class="crumb-current">{move || if id().is_some() { "编辑物品" } else { "新建物品" }}</span>
            </nav>
            <div class="page-header">
                <div class="page-heading">
                    <h1 class="page-title">{move || if id().is_some() { "编辑物品" } else { "新建物品" }}</h1>
                    <p class="page-subtitle">{move || if id().is_some() { "更新物品信息、类型、位置与标签。" } else { "登记一件新物品，记录数量、位置与价值。" }}</p>
                </div>
            </div>
            <Suspense fallback=|| view! { <div class="card"><p class="loading-text" role="status">"正在加载表单数据…"</p></div> }>
                {move || Suspend::new(async move {
                    match entity_res.get() {
                        None => view! { <div class="card"><p class="loading-text">"正在加载…"</p></div> }.into_any(),
                        Some(Err(e)) => view! {
                            <div class="notice notice-error" role="alert"><div>
                                <strong>"物品加载失败"</strong>
                                <div>{e.message}</div>
                                <div class="notice-actions">
                                    <button type="button" class="btn btn-secondary btn-sm" on:click=move |_| entity_res.refetch()>"重试"</button>
                                    <a class="btn btn-secondary btn-sm" href="/items">"返回物品列表"</a>
                                </div>
                            </div></div>
                        }.into_any(),
                        Some(Ok(Some(e))) if e.summary.entity_type.as_ref().map(|t| t.is_location).unwrap_or(false) => {
                            let eid = e.summary.id.clone();
                            view! {
                                <div class="notice notice-warning" role="status"><div>
                                    <strong>"这是一个位置实体"</strong>
                                    <div>"「" {e.summary.name.clone()} "」属于位置类型，请在「位置管理」中通过位置表单编辑其名称、类型与上级位置。"</div>
                                    <div class="notice-actions">
                                        <a class="btn btn-primary btn-sm" href=format!("/locations?edit={eid}")>"前往位置管理编辑"</a>
                                        <a class="btn btn-secondary btn-sm" href=format!("/locations/{eid}")>"查看位置详情"</a>
                                    </div>
                                </div></div>
                            }.into_any()
                        }
                        Some(Ok(_)) => form_view().into_any(),
                    }
                })}
            </Suspense>
        </div>
    }
}

/// 物品详情页：头部操作 + 分区信息卡 + 附件管理。
#[component]
pub fn ItemDetailPage() -> impl IntoView {
    let params = use_params_map();
    let id = move || params.get().get("id").filter(|s| !s.is_empty()).unwrap_or_default();

    let entity_res = LocalResource::new(move || {
        let iid = id();
        async move {
            if iid.is_empty() {
                Err(api::ApiError { code: "BAD_ID".into(), message: "缺少物品编号".into() })
            } else {
                api::entity(&iid).await
            }
        }
    });
    let path_res = LocalResource::new(move || {
        let iid = id();
        async move { if iid.is_empty() { Ok(Vec::new()) } else { api::entity_path(&iid).await } }
    });
    let attachments_res = LocalResource::new(move || {
        let iid = id();
        async move { if iid.is_empty() { Ok(Vec::new()) } else { api::attachments(&iid).await } }
    });

    let upload_kind = RwSignal::new("photo".to_string());
    let upload_title = RwSignal::new(String::new());
    let selected_file = RwSignal::new(None::<web_sys::File>);
    let upload_error = RwSignal::new(None::<String>);
    let upload_busy = RwSignal::new(false);
    let action_error = RwSignal::new(None::<String>);
    let action_notice = RwSignal::new(None::<String>);
    let action_busy = RwSignal::new(false);
    let attachment_error = RwSignal::new(None::<String>);
    let attachment_notice = RwSignal::new(None::<String>);
    let attachment_busy = RwSignal::new(false);
    let pending_delete = RwSignal::new(None::<(String, String)>);
    let delete_error = RwSignal::new(None::<String>);

    let on_file_change = move |ev: ev::Event| {
        let input = event_target::<web_sys::HtmlInputElement>(&ev);
        selected_file.set(input.files().and_then(|list| list.get(0)));
        upload_error.set(None);
    };

    let on_upload = move |_| {
        if upload_busy.get_untracked() {
            return;
        }
        let file = match selected_file.get() {
            Some(f) => f,
            None => {
                upload_error.set(Some("请先选择要上传的文件".to_string()));
                return;
            }
        };
        let kind = upload_kind.get();
        let title = upload_title.get();
        let eid = id();
        upload_error.set(None);
        upload_busy.set(true);
        spawn_local(async move {
            let array_buffer = match JsFuture::from(file.array_buffer()).await {
                Ok(v) => v,
                Err(_) => {
                    upload_busy.set(false);
                    upload_error.set(Some("读取文件失败".to_string()));
                    return;
                }
            };
            let bytes = js_sys::Uint8Array::new(&array_buffer).to_vec();
            let result = api::upload_attachment(&eid, bytes, &file.name(), &file.type_(), &kind, &title).await;
            upload_busy.set(false);
            match result {
                Ok(_) => {
                    upload_error.set(None);
                    selected_file.set(None);
                    upload_title.set(String::new());
                    attachment_notice.set(Some("附件已上传".into()));
                    attachments_res.refetch();
                    entity_res.refetch();
                }
                Err(e) => upload_error.set(Some(e.message)),
            }
        });
    };

    view! {
        <div class="page">
            <nav class="breadcrumb" aria-label="面包屑">
                <a href="/items">"物品"</a>
                <Suspense fallback=|| view! { <span class="crumb-sep">"/"</span> }>
                    {move || Suspend::new(async move {
                        match path_res.get() {
                            Some(Ok(paths)) => paths.into_iter().map(|p| {
                                let href = format!("/items/{}", p.id);
                                view! {
                                    <span class="crumb-sep">"/"</span>
                                    <a href=href>{p.name}</a>
                                }
                            }).collect_view().into_any(),
                            _ => view! { <span class="crumb-sep">"/"</span> }.into_any(),
                        }
                    })}
                </Suspense>
            </nav>

            {move || action_notice.get().map(|msg| view! {
                <div class="notice notice-success" role="status"><div>{msg}</div></div>
            })}
            {move || action_error.get().map(|msg| view! {
                <div class="notice notice-error" role="alert"><div>
                    <strong>"操作失败"</strong>
                    <div>{msg}</div>
                </div></div>
            })}

            <Suspense fallback=|| view! { <div class="card"><p class="loading-text" role="status">"正在加载物品详情…"</p></div> }>
                {move || Suspend::new(async move {
                    match entity_res.get() {
                        None => view! { <div class="card"><p class="loading-text">"正在加载…"</p></div> }.into_any(),
                        Some(Err(e)) => view! {
                            <div class="notice notice-error" role="alert"><div>
                                <strong>"物品加载失败"</strong>
                                <div>{e.message}</div>
                                <div class="notice-actions">
                                    <button type="button" class="btn btn-secondary btn-sm" on:click=move |_| entity_res.refetch()>"重试"</button>
                                    <a class="btn btn-secondary btn-sm" href="/items">"返回物品列表"</a>
                                </div>
                            </div></div>
                        }.into_any(),
                        Some(Ok(e)) => {
                            let s = e.summary.clone();
                            let eid = s.id.clone();
                            let name = s.name.clone();
                            let name_del = name.clone();
                            let archived = s.archived;
                            let low = is_low_stock(&s);
                            let price = s.purchase_price;
                            let total = s.total_price;
                            let location = s.location.as_ref().map(|l| (l.id.clone(), l.name.clone()));
                            let tags = s.tags.clone();
                            let thumbnail = s.thumbnail_id.clone();
                            let eid_extra = eid.clone();
                            let eid_dup = eid.clone();
                            let eid_del = eid.clone();
                            let eid_patch = eid.clone();
                            let eid_hero_thumb = eid.clone();
                            let hero_alt = format!("{name} 缩略图");
                            let name_modal = RwSignal::new(name.clone());
                            let canceled_eid = eid.clone();
                            let edit_href = format!("/items/{eid}/edit");
                            let maint_href = format!("/maintenance/{eid}");
                            view! {
                                <div class="section-stack">
                                    <section class="card detail-hero">
                                        <div class="detail-hero-main">
                                            {match thumbnail {
                                                Some(tid) => view! {
                                                    <img class="detail-thumb" src=api::attachment_url(&eid_hero_thumb, &tid) alt=hero_alt />
                                                }.into_any(),
                                                None => view! {
                                                    <div class="detail-thumb-placeholder" aria-hidden="true">{loc_icon(e.summary.entity_type.as_ref().map(|t| t.icon.as_str()).unwrap_or(""))}</div>
                                                }.into_any(),
                                            }}
                                            <div class="detail-title-block">
                                                <div class="detail-badges">
                                                    <span class="badge badge-primary">{s.entity_type.as_ref().map(|t| t.name.clone()).unwrap_or_else(|| "未分类".into())}</span>
                                                    {archived.then(|| view! { <span class="badge badge-muted">"已归档"</span> })}
                                                    {low.then(|| view! { <span class="badge badge-danger">"低库存"</span> })}
                                                    {s.insured.then(|| view! { <span class="badge badge-info">"已投保"</span> })}
                                                    {match location.clone() {
                                                        Some((lid, lname)) => view! { <a class="badge badge-muted" href=format!("/locations/{lid}")>{format!("位置 · {lname}")}</a> }.into_any(),
                                                        None => view! { <span class="badge badge-muted">"未设置位置"</span> }.into_any(),
                                                    }}
                                                </div>
                                                <h1 class="detail-title">{name.clone()}</h1>
                                                <p class="detail-desc">{or_dash(&s.description)}</p>
                                                {(!tags.is_empty()).then(|| view! {
                                                    <div class="tag-list">
                                                        {tags.clone().into_iter().map(|t| {
                                                            let color = tag_color(&t);
                                                            view! { <span class="tag"><span class="tag-dot" style=format!("background-color: {color};")></span>{t.name}</span> }
                                                        }).collect_view()}
                                                    </div>
                                                })}
                                            </div>
                                        </div>
                                        <div class="detail-actions">
                                            <a class="btn btn-primary" href=edit_href>"编辑"</a>
                                            <button type="button" class="btn btn-secondary" disabled=move || action_busy.get() on:click=move |_| {
                                                if action_busy.get_untracked() { return; }
                                                let eid = eid_dup.clone();
                                                action_error.set(None);
                                                action_notice.set(None);
                                                action_busy.set(true);
                                                spawn_local(async move {
                                                    match api::duplicate_entity(&eid).await {
                                                        Ok(new_e) => goto(&format!("/items/{}", new_e.summary.id)),
                                                        Err(e) => { action_busy.set(false); action_error.set(Some(format!("复制失败：{}", e.message))); }
                                                    }
                                                });
                                            }>{move || if action_busy.get() { "处理中…" } else { "复制" }}</button>
                                            <button type="button" class="btn btn-secondary" disabled=move || action_busy.get() on:click=move |_| {
                                                if action_busy.get_untracked() { return; }
                                                let eid = eid_patch.clone();
                                                let next = !archived;
                                                action_error.set(None);
                                                action_notice.set(None);
                                                action_busy.set(true);
                                                spawn_local(async move {
                                                    let res = api::patch_entity(&eid, &EntityPatch {
                                                        archived: Some(next),
                                                        ..Default::default()
                                                    }).await;
                                                    action_busy.set(false);
                                                    match res {
                                                        Ok(_) => {
                                                            action_notice.set(Some(if next { "物品已归档".into() } else { "已取消归档".into() }));
                                                            entity_res.refetch();
                                                        }
                                                        Err(e) => action_error.set(Some(e.message)),
                                                    }
                                                });
                                            }>{if archived { "取消归档" } else { "归档" }}</button>
                                            <a class="btn btn-secondary" href=maint_href.clone()>{format!("保养记录 ({})", e.maintenance_count)}</a>
                                            <button type="button" class="btn btn-danger-ghost" disabled=move || action_busy.get() on:click=move |_| {
                                                delete_error.set(None);
                                                pending_delete.set(Some((eid_del.clone(), name_del.clone())));
                                            }>"删除"</button>
                                        </div>
                                    </section>

                                    <div class="detail-grid">
                                        <section class="info-card">
                                            <h2 class="info-card-title">"基本信息"</h2>
                                            <dl class="info-list">
                                                <div class="info-row"><dt>"类型"</dt><dd>{e.summary.entity_type.as_ref().map(|t| t.name.clone()).unwrap_or_else(|| "—".into())}</dd></div>
                                                <div class="info-row"><dt>"描述"</dt><dd>{or_dash(&e.summary.description)}</dd></div>
                                                <div class="info-row"><dt>"位置"</dt><dd>{match location {
                                                    Some((lid, lname)) => view! { <a href=format!("/locations/{lid}")>{lname}</a> }.into_any(),
                                                    None => view! { <span class="muted">"未设置"</span> }.into_any(),
                                                }}</dd></div>
                                                <div class="info-row"><dt>"资产编号"</dt><dd class="mono">{format!("#{}", e.summary.asset_id)}</dd></div>
                                                <div class="info-row"><dt>"状态"</dt><dd>{if archived { "已归档" } else { "在用" }}</dd></div>
                                                <div class="info-row"><dt>"投保"</dt><dd>{if e.summary.insured { "已投保" } else { "未投保" }}</dd></div>
                                                <div class="info-row"><dt>"同步子物品位置"</dt><dd>{if e.sync_child_entity_locations { "是" } else { "否" }}</dd></div>
                                            </dl>
                                        </section>
                                        <section class="info-card">
                                            <h2 class="info-card-title">"库存与价值"</h2>
                                            <dl class="info-list">
                                                <div class="info-row"><dt>"当前数量"</dt><dd class=if low { "qty-low" } else { "qty-ok" }>{format!("{} {}", e.summary.quantity, if low { " · 低库存" } else { "" })}</dd></div>
                                                <div class="info-row"><dt>"最低数量"</dt><dd>{e.summary.min_quantity}</dd></div>
                                                <div class="info-row"><dt>"购买价格"</dt><dd>{format!("¥{price:.2}")}</dd></div>
                                                <div class="info-row"><dt>"总价值"</dt><dd>{format!("¥{total:.2}")}</dd></div>
                                                <div class="info-row"><dt>"购买日期"</dt><dd>{show_date(e.purchase_date)}</dd></div>
                                                <div class="info-row"><dt>"购买渠道"</dt><dd>{or_dash(&e.purchase_from)}</dd></div>
                                                <div class="info-row"><dt>"出售信息"</dt><dd>{match e.summary.sold_date {
                                                    Some(d) => format!("{} · ¥{:.2} · 出售给 {}", d.format("%Y-%m-%d"), e.summary.sold_price, or_dash(&e.sold_to)),
                                                    None => "未出售".to_string(),
                                                }}</dd></div>
                                                {(!e.sold_notes.trim().is_empty()).then(|| view! { <div class="info-row"><dt>"出售备注"</dt><dd>{e.sold_notes.clone()}</dd></div> })}
                                            </dl>
                                        </section>
                                        <section class="info-card">
                                            <h2 class="info-card-title">"采购与保修信息"</h2>
                                            <dl class="info-list">
                                                <div class="info-row"><dt>"制造商"</dt><dd>{or_dash(&e.manufacturer)}</dd></div>
                                                <div class="info-row"><dt>"型号"</dt><dd>{or_dash(&e.model_number)}</dd></div>
                                                <div class="info-row"><dt>"序列号"</dt><dd class="mono">{or_dash(&e.serial_number)}</dd></div>
                                                <div class="info-row"><dt>"保修到期"</dt><dd>{show_date(e.summary.warranty_expires)}</dd></div>
                                                <div class="info-row"><dt>"终身保修"</dt><dd>{if e.lifetime_warranty { "是" } else { "否" }}</dd></div>
                                                <div class="info-row"><dt>"保修详情"</dt><dd>{or_dash(&e.warranty_details)}</dd></div>
                                            </dl>
                                        </section>
                                        <section class="info-card">
                                            <h2 class="info-card-title">"提醒与备注"</h2>
                                            <dl class="info-list">
                                                <div class="info-row"><dt>"提醒日期"</dt><dd>{show_date(e.summary.reminder_date)}</dd></div>
                                                <div class="info-row"><dt>"提醒内容"</dt><dd>{or_dash(&e.reminder_note)}</dd></div>
                                                <div class="info-row"><dt>"保养记录"</dt><dd><a href=maint_href.clone()>{format!("{} 条记录", e.maintenance_count)}</a></dd></div>
                                                <div class="info-row"><dt>"标签"</dt><dd>{if tags.is_empty() { view! { <span class="muted">"—"</span> }.into_any() } else {
                                                    view! { <div class="tag-list">{tags.into_iter().map(|t| {
                                                        let color = tag_color(&t);
                                                        view! { <span class="tag"><span class="tag-dot" style=format!("background-color: {color};")></span>{t.name}</span> }
                                                    }).collect_view()}</div> }.into_any()
                                                }}</dd></div>
                                                <div class="info-row"><dt>"备注"</dt><dd class="pre-wrap">{or_dash(&e.notes)}</dd></div>
                                            </dl>
                                        </section>
                                    </div>

                                    <section class="card">
                                        <div class="card-header">
                                            <div>
                                                <h2 class="card-title">"自定义字段"</h2>
                                                <p class="card-subtitle">{format!("共 {} 项扩展属性", e.fields.len())}</p>
                                            </div>
                                        </div>
                                        {if e.fields.is_empty() {
                                            view! { <div class="empty-state">
                                                <span class="empty-icon">"🏷"</span>
                                                <span class="empty-title">"暂无自定义字段"</span>
                                                <span class="empty-text">"可在编辑物品时添加文本、数字、布尔或时间类型的扩展属性。"</span>
                                                <a class="btn btn-secondary btn-sm" href=format!("/items/{eid_extra}/edit")>"编辑物品"</a>
                                            </div> }.into_any()
                                        } else {
                                            view! {
                                                <div class="table-wrap">
                                                    <table class="table">
                                                        <thead><tr><th>"字段名"</th><th>"类型"</th><th>"值"</th></tr></thead>
                                                        <tbody>
                                                            {e.fields.iter().map(|f| view! {
                                                                <tr>
                                                                    <td>{f.name.clone()}</td>
                                                                    <td><span class="badge badge-muted">{field_kind_label(&f.kind)}</span></td>
                                                                    <td>{field_display(f)}</td>
                                                                </tr>
                                                            }).collect_view()}
                                                        </tbody>
                                                    </table>
                                                </div>
                                            }.into_any()
                                        }}
                                    </section>

                                    <section class="card">
                                        <div class="card-header">
                                            <div>
                                                <h2 class="card-title">"附件"</h2>
                                                <p class="card-subtitle">"照片、说明书、票据与其他相关文档。"</p>
                                            </div>
                                        </div>
                                        {move || attachment_notice.get().map(|msg| view! {
                                            <div class="notice notice-success" role="status"><div>{msg}</div></div>
                                        })}
                                        {move || attachment_error.get().map(|msg| view! {
                                            <div class="notice notice-error" role="alert"><div>{msg}</div></div>
                                        })}
                                        <Suspense fallback=|| view! { <p class="loading-text" role="status">"正在加载附件…"</p> }>
                                            {move || Suspend::new(async move {
                                                match attachments_res.get() {
                                                    None => view! { <p class="loading-text">"正在加载附件…"</p> }.into_any(),
                                                    Some(Err(err)) => view! {
                                                        <div class="notice notice-error" role="alert"><div>
                                                            <strong>"附件加载失败"</strong>
                                                            <div>{err.message}</div>
                                                            <div class="notice-actions">
                                                                <button type="button" class="btn btn-secondary btn-sm" on:click=move |_| attachments_res.refetch()>"重试"</button>
                                                            </div>
                                                        </div></div>
                                                    }.into_any(),
                                                    Some(Ok(list)) if list.is_empty() => view! {
                                                        <div class="empty-state">
                                                            <span class="empty-icon">"📎"</span>
                                                            <span class="empty-title">"暂无附件"</span>
                                                            <span class="empty-text">"使用下方上传表单添加物品照片、发票或说明书。"</span>
                                                        </div>
                                                    }.into_any(),
                                                    Some(Ok(list)) => {
                                                        let eid_attr = id();
                                                        view! {
                                                            <div class="attachment-grid">
                                                                {list.into_iter().map(|a: ItemAttachment| {
                                                                    let aid = a.id.clone();
                                                                    let aid_del = aid.clone();
                                                                    let eid_del = eid_attr.clone();
                                                                    let href = api::attachment_url(&eid_attr, &aid);
                                                                    let preview = if a.kind == "photo" {
                                                                        view! { <img class="attachment-preview" src=href alt=a.title.clone() loading="lazy" /> }.into_any()
                                                                    } else {
                                                                        view! {
                                                                            <a class="attachment-file" href=href target="_blank" rel="noopener">
                                                                                <span class="attachment-file-icon" aria-hidden="true">{attachment_icon(&a.kind)}</span>
                                                                                <span>{format!("打开 · {}", attachment_kind_label(&a.kind))}</span>
                                                                            </a>
                                                                        }.into_any()
                                                                    };
                                                                    let title = if a.title.trim().is_empty() { a.file_name.clone() } else { a.title.clone() };
                                                                    let kind_label = attachment_kind_label(&a.kind);
                                                                    let meta = format!("{} · {}", a.file_name, human_size(a.size_bytes));
                                                                    view! {
                                                                        <div class="attachment-card">
                                                                            {preview}
                                                                            <div class="attachment-body">
                                                                                <div class="attachment-name">{if a.kind == "photo" { a.title.clone() } else { title }}</div>
                                                                                <div class="attachment-meta">{format!("{kind_label} · {meta}")}</div>
                                                                                <div class="section-stack">
                                                                                    <button type="button" class="btn btn-danger-ghost btn-sm" disabled=move || attachment_busy.get() on:click=move |_| {
                                                                                        delete_error.set(None);
                                                                                        pending_delete.set(Some((eid_del.clone(), aid_del.clone())));
                                                                                    }>"删除附件"</button>
                                                                                </div>
                                                                            </div>
                                                                        </div>
                                                                    }
                                                                }).collect_view()}
                                                            </div>
                                                        }.into_any()
                                                    }
                                                }
                                            })}
                                        </Suspense>
                                    </section>

                                    <section class="card">
                                        <div class="card-header">
                                            <div>
                                                <h2 class="card-title">"上传附件"</h2>
                                                <p class="card-subtitle">"照片会在列表中显示缩略图；单文件大小上限以服务端配置为准。"</p>
                                            </div>
                                        </div>
                                        <div class="form-grid upload-grid">
                                            <label class="field">
                                                <span class="field-label">"附件类型"</span>
                                                <select bind:value=upload_kind disabled=move || upload_busy.get()>
                                                    <option value="photo">"照片"</option>
                                                    <option value="attachment">"附件"</option>
                                                    <option value="document">"文档"</option>
                                                    <option value="manual">"说明书"</option>
                                                    <option value="receipt">"票据"</option>
                                                </select>
                                            </label>
                                            <label class="field">
                                                <span class="field-label">"标题"</span>
                                                <input type="text" placeholder="例如：正面照 / 电子发票" bind:value=upload_title disabled=move || upload_busy.get() />
                                            </label>
                                            <label class="field field-full">
                                                <span class="field-label">"选择文件"</span>
                                                <input type="file" on:change=on_file_change disabled=move || upload_busy.get() />
                                            </label>
                                        </div>
                                        {move || upload_error.get().map(|msg| view! {
                                            <div class="notice notice-error" role="alert"><div>{msg}</div></div>
                                        })}
                                        <div class="form-actions">
                                            <button type="button" class="btn btn-primary" disabled=move || upload_busy.get() on:click=on_upload>
                                                {move || if upload_busy.get() { "上传中…" } else { "上传" }}
                                            </button>
                                        </div>
                                    </section>
                                </div>

                                <Show when=move || pending_delete.get().is_some()>
                                    {move || pending_delete.get().map(|(eid, aid)| {
                                        let is_hero = aid == eid;
                                        view! {
                                            <div class="modal-backdrop" role="presentation">
                                                <div class="modal" role="alertdialog" aria-modal="true" aria-labelledby="item-delete-title">
                                                    <div class="modal-header">
                                                        <h2 class="modal-title" id="item-delete-title">{if is_hero { "删除物品" } else { "删除附件" }}</h2>
                                                    </div>
                                                    <div class="modal-body">
                                                        {if is_hero {
                                                            view! { <p>{name_modal.with(|n| format!("确定删除物品「{n}」？此操作不可撤销，相关保养记录与附件也会一并清理。"))}</p> }.into_any()
                                                        } else {
                                                            view! { <p>"确定删除这个附件？删除后无法恢复。"</p> }.into_any()
                                                        }}
                                                        {move || delete_error.get().map(|msg| view! {
                                                            <div class="notice notice-error" role="alert"><div>{msg}</div></div>
                                                        })}
                                                    </div>
                                                    <div class="modal-actions">
                                                        <button type="button" class="btn btn-secondary" disabled=move || attachment_busy.get() || action_busy.get()
                                                            on:click=move |_| { if !attachment_busy.get_untracked() && !action_busy.get_untracked() { pending_delete.set(None); delete_error.set(None); } }>"取消"</button>
                                                        <button type="button" class="btn btn-danger" disabled=move || attachment_busy.get() || action_busy.get() on:click=move |_| {
                                                            if attachment_busy.get_untracked() || action_busy.get_untracked() { return; }
                                                            let (eid, aid) = match pending_delete.get_untracked() { Some(v) => v, None => return };
                                                            let is_hero = aid == eid;
                                                            delete_error.set(None);
                                                            if is_hero { action_busy.set(true); } else { attachment_busy.set(true); }
                                                            spawn_local(async move {
                                                                let res = if is_hero { api::delete_entity(&eid).await } else { api::delete_attachment(&eid, &aid).await };
                                                                action_busy.set(false);
                                                                attachment_busy.set(false);
                                                                match res {
                                                                    Ok(_) => {
                                                                        pending_delete.set(None);
                                                                        if is_hero { goto("/items"); } else {
                                                                            attachment_notice.set(Some("附件已删除".into()));
                                                                            attachments_res.refetch();
                                                                            entity_res.refetch();
                                                                        }
                                                                    }
                                                                    Err(err) => delete_error.set(Some(format!("删除失败：{}", err.message))),
                                                                }
                                                            });
                                                        }>{move || if action_busy.get() || attachment_busy.get() { "删除中…" } else { "确认删除" }}</button>
                                                    </div>
                                                </div>
                                            </div>
                                        }
                                    })}
                                </Show>
                                <span class="sr-only" aria-hidden="true">{canceled_eid}</span>
                            }.into_any()
                        }
                    }
                })}
            </Suspense>
        </div>
    }
}
