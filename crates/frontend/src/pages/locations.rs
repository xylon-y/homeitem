//! 位置管理：位置树 / 新建编辑 / 级联删除确认 / 位置详情（/locations/:id）。
//! 位置是 entity_type.is_location = true 的实体，全部复用 /entities 与 /entity-types 接口。

use std::collections::HashSet;

use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::hooks::{use_params_map, use_query_map};

use common::dto::{EntityCreate, EntityOut, EntitySummary, EntityTypeOut, EntityUpdate};

use crate::api;

fn goto(path: &str) {
    if let Some(w) = web_sys::window() {
        let _ = w.location().set_href(path);
    }
}

/// 位置图标：类型图标为空时使用默认图钉。
pub(crate) fn loc_icon(icon: &str) -> String {
    let t = icon.trim();
    if t.is_empty() { "📍".to_string() } else { t.to_string() }
}

/// 低库存：设置了最低数量且当前数量不高于它（与后端 lowStock 过滤一致）。
pub(crate) fn is_low_stock(s: &EntitySummary) -> bool {
    s.min_quantity > 0.0 && s.quantity <= s.min_quantity
}


/// 先序扁平化位置实体：返回 (深度, 实体)。忽略指向不存在父节点的引用作为根。
fn flatten(items: &[EntitySummary]) -> Vec<(usize, EntitySummary)> {
    let ids: HashSet<&str> = items.iter().map(|i| i.id.as_str()).collect();
    let mut out = Vec::new();
    let mut visited: HashSet<String> = HashSet::new();
    fn walk(parent: Option<&str>, depth: usize, items: &[EntitySummary], ids: &HashSet<&str>, out: &mut Vec<(usize, EntitySummary)>, visited: &mut HashSet<String>) {
        for it in items {
            let pid = it.parent.as_ref().map(|p| p.id.as_str()).filter(|p| ids.contains(p));
            if pid == parent && visited.insert(it.id.clone()) {
                out.push((depth, it.clone()));
                walk(Some(it.id.as_str()), depth + 1, items, ids, out, visited);
            }
        }
    }
    walk(None, 0, items, &ids, &mut out, &mut visited);
    out
}

/// 某位置的直接子位置。
fn direct_children(items: &[EntitySummary], id: &str) -> Vec<EntitySummary> {
    items.iter().filter(|c| c.parent.as_ref().map(|p| p.id.as_str()) == Some(id)).cloned().collect()
}

/// 某位置的全部后代位置 id。
fn descendants(items: &[EntitySummary], id: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![id.to_string()];
    while let Some(cur) = stack.pop() {
        for it in items {
            if it.parent.as_ref().map(|p| p.id.as_str()) == Some(cur.as_str()) && !out.contains(&it.id) {
                out.push(it.id.clone());
                stack.push(it.id.clone());
            }
        }
    }
    out
}

/// 删除影响：下级位置数量（不含自身）与受影响物品总数（自身 + 后代位置的 item_count 之和；
/// item_count 由后端统计各位置直接归属的未归档物品数）。
fn delete_impact(items: &[EntitySummary], id: &str) -> (usize, i64) {
    let subs = descendants(items, id);
    let mut total = items.iter().find(|i| i.id == id).map(|i| i.item_count).unwrap_or(0);
    for d in &subs {
        if let Some(it) = items.iter().find(|i| &i.id == d) {
            total += it.item_count;
        }
    }
    (subs.len(), total)
}

/// 位置新建 / 编辑表单。编辑时完整保留原实体的归档、保险、资产编号、价格、数量、标签等字段。
#[component]
fn LocationForm(
    editing: Option<EntityOut>,
    editing_id: Option<String>,
    default_parent: String,
    types: Vec<EntityTypeOut>,
    all_items: Vec<EntitySummary>,
    on_finish: Callback<(), ()>,
    on_saved: Callback<String, ()>,
) -> impl IntoView {
    let banned: HashSet<String> = match (&editing, &editing_id) {
        (Some(_), Some(eid)) => {
            let mut s: HashSet<String> = descendants(&all_items, eid).into_iter().collect();
            s.insert(eid.clone());
            s
        }
        _ => HashSet::new(),
    };
    let flat: Vec<(usize, EntitySummary)> = flatten(&all_items).into_iter().filter(|(_, it)| !banned.contains(&it.id)).collect();
    let norm_types: Vec<EntityTypeOut> = types.into_iter().filter(|t| t.is_location).collect();

    let (init_name, init_desc, init_type, init_parent) = match (&editing, &editing_id) {
        (Some(e), _) => (
            e.summary.name.clone(),
            e.summary.description.clone(),
            e.summary.entity_type.as_ref().map(|t| t.id.clone()).unwrap_or_default(),
            e.summary.parent.as_ref().map(|p| p.id.clone()).unwrap_or_default(),
        ),
        _ => (String::new(), String::new(), norm_types.first().map(|t| t.id.clone()).unwrap_or_default(), default_parent),
    };
    let f_name = RwSignal::new(init_name);
    let f_desc = RwSignal::new(init_desc);
    let f_type = RwSignal::new(init_type);
    let f_parent = RwSignal::new(init_parent);
    let f_error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let is_edit = editing_id.is_some();
    let heading = if is_edit { "编辑位置" } else { "新建位置" };
    let subtitle = match &editing {
        Some(e) => format!("正在编辑「{}」：仅修改名称、描述、类型与上级位置；原有 {} 项标签、归档状态、资产编号等字段保持不变。", e.summary.name, e.summary.tags.len()),
        None => "新建的位置实体可继续挂载子位置，物品也可以直接归属到该位置。".to_string(),
    };

    let on_submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        if busy.get_untracked() { return; }
        let name = f_name.get_untracked().trim().to_string();
        let desc = f_desc.get_untracked().trim().to_string();
        let type_id = f_type.get_untracked();
        let parent_raw = f_parent.get_untracked();
        let parent_id = if parent_raw.is_empty() { None } else { Some(parent_raw) };
        if name.is_empty() {
            f_error.set(Some("位置名称不能为空。".into()));
            return;
        }
        if type_id.is_empty() {
            f_error.set(Some("请选择位置类型。".into()));
            return;
        }
        if let Some(pid) = &parent_id {
            if banned.contains(pid) {
                f_error.set(Some("上级位置不能是它自己或它的下级位置（会形成循环）。".into()));
                return;
            }
        }
        f_error.set(None);
        busy.set(true);
        let edit_id = editing_id.clone();
        let edit_id_is_none = edit_id.is_none();
        let base = editing.clone();
        spawn_local(async move {
            let result: Result<EntityOut, api::ApiError> = match (edit_id, base) {
                (Some(iid), Some(e)) => {
                    let req = EntityUpdate {
                        name,
                        description: desc,
                        entity_type_id: type_id,
                        parent_id,
                        location_id: None,
                        quantity: e.summary.quantity,
                        min_quantity: e.summary.min_quantity,
                        tag_ids: e.summary.tags.iter().map(|t| t.id.clone()).collect(),
                        archived: e.summary.archived,
                        insured: e.summary.insured,
                        asset_id: e.summary.asset_id,
                        manufacturer: e.manufacturer.clone(),
                        model_number: e.model_number.clone(),
                        serial_number: e.serial_number.clone(),
                        notes: e.notes.clone(),
                        lifetime_warranty: e.lifetime_warranty,
                        warranty_expires: e.summary.warranty_expires,
                        warranty_details: e.warranty_details.clone(),
                        purchase_date: e.purchase_date,
                        purchase_from: e.purchase_from.clone(),
                        purchase_price: e.summary.purchase_price,
                        sold_date: e.summary.sold_date,
                        sold_to: e.sold_to.clone(),
                        sold_price: e.summary.sold_price,
                        sold_notes: e.sold_notes.clone(),
                        reminder_date: e.summary.reminder_date,
                        reminder_note: e.reminder_note.clone(),
                        sync_child_entity_locations: e.sync_child_entity_locations,
                        fields: e.fields.clone(),
                    };
                    match serde_json::to_value(&req) {
                        Ok(v) => api::update_entity(&iid, &v).await,
                        Err(err) => Err(api::ApiError { code: "BAD".into(), message: format!("请求构造失败：{err}") }),
                    }
                }
                (Some(_), None) => Err(api::ApiError { code: "ERROR".into(), message: "位置数据尚未加载完成，请稍后重试。".into() }),
                (None, _) => {
                    let req = EntityCreate {
                        name,
                        description: desc,
                        entity_type_id: type_id,
                        parent_id,
                        location_id: None,
                        quantity: 1.0,
                        min_quantity: 0.0,
                        tag_ids: Vec::new(),
                        fields: Vec::new(),
                        manufacturer: String::new(),
                        model_number: String::new(),
                        serial_number: String::new(),
                        notes: String::new(),
                        purchase_price: 0.0,
                        purchase_date: None,
                        purchase_from: String::new(),
                        warranty_expires: None,
                    };
                    api::create_entity(&req).await
                }
            };
            busy.set(false);
            match result {
                Ok(saved) => {
                    // 把保存后的实体 id 交给外层：新建后进入详情，编辑后回列表刷新。
                    let saved_id = saved.summary.id.clone();
                    let was_create = edit_id_is_none;
                    on_saved.run(if was_create { saved_id } else { String::new() });
                }
                Err(err) => f_error.set(Some(err.message)),
            }
        });
    };

    view! {
        <section class="card editor-card" aria-label="位置表单">
            <div class="card-header">
                <div>
                    <h2 class="card-title">{heading}</h2>
                    <p class="card-subtitle">{subtitle}</p>
                </div>
                <button type="button" class="btn btn-ghost btn-sm" disabled=move || busy.get() on:click=move |_| on_finish.run(())>"收起"</button>
            </div>
            {move || f_error.get().map(|msg| view! { <div class="notice notice-error" role="alert">{msg}</div> })}
            <form class="form" on:submit=on_submit>
                <div class="form-grid">
                    <label class="field field-required">
                        <span>"名称"</span>
                        <input type="text" required placeholder="例如：主卧 / 衣柜" bind:value=f_name disabled=move || busy.get() />
                    </label>
                    <label class="field field-required">
                        <span>"位置类型"</span>
                        <select bind:value=f_type disabled=move || busy.get()>
                            <option value="">"请选择位置类型"</option>
                            {norm_types.into_iter().map(|t| {
                                let tid = t.id.clone();
                                let label = if t.icon.trim().is_empty() { t.name.clone() } else { format!("{} {}", t.icon.trim(), t.name) };
                                view! { <option value=tid>{label}</option> }
                            }).collect_view()}
                        </select>
                        <span class="field-hint">"只列出「位置类型」；物品类型不会出现在这里。"</span>
                    </label>
                    <label class="field">
                        <span>"上级位置"</span>
                        <select bind:value=f_parent disabled=move || busy.get()>
                            <option value="">"无（顶层位置）"</option>
                            {flat.into_iter().map(|(depth, it)| {
                                let pid = it.id.clone();
                                let label = if depth == 0 { it.name.clone() } else { format!("{}└ {}", "　".repeat(depth), it.name) };
                                view! { <option value=pid>{label}</option> }
                            }).collect_view()}
                        </select>
                        <span class="field-hint">"编辑时自动排除自身及全部下级位置，避免形成循环。"</span>
                    </label>
                    <label class="field">
                        <span>"提示"</span>
                        <span class="field-hint">"保存后可在位置详情页查看子位置与包含的物品。归档的位置仍可查看与恢复。"</span>
                    </label>
                    <label class="field field-full">
                        <span>"描述"</span>
                        <textarea placeholder="位置说明（可选）" bind:value=f_desc disabled=move || busy.get()></textarea>
                    </label>
                </div>
                <div class="form-actions">
                    <button type="submit" class="btn btn-primary" disabled=move || busy.get()>
                        {move || if busy.get() { "保存中…" } else if is_edit { "保存修改" } else { "创建位置" }}
                    </button>
                    <button type="button" class="btn btn-secondary" disabled=move || busy.get() on:click=move |_| on_finish.run(() )>"取消"</button>
                </div>
            </form>
        </section>
    }
}

/// 位置管理页（/locations）：树形列表 + 新建/编辑 + 删除确认。
#[component]
pub fn LocationsPage() -> impl IntoView {
    let include_archived = RwSignal::new(false);
    let query = use_query_map();
    let locations = LocalResource::new(move || {
        let inc = include_archived.get();
        async move { api::location_entities(inc).await }
    });
    let types_res = LocalResource::new(move || api::entity_types());

    let form_open = RwSignal::new(false);
    let editing_id = RwSignal::new(None::<String>);
    let editing_entity = RwSignal::new(None::<EntityOut>);
    let default_parent = RwSignal::new(String::new());
    let notice = RwSignal::new(None::<String>);
    let load_error = RwSignal::new(None::<String>);
    let pending_delete = RwSignal::new(None::<(String, String, usize, i64)>);
    let delete_busy = RwSignal::new(false);
    let delete_error = RwSignal::new(None::<String>);

    let open_new = Callback::new(move |parent: String| {
        notice.set(None);
        load_error.set(None);
        editing_id.set(None);
        editing_entity.set(None);
        default_parent.set(parent);
        form_open.set(true);
    });

    let open_edit = Callback::new(move |id: String| {
        notice.set(None);
        load_error.set(None);
        editing_id.set(Some(id.clone()));
        editing_entity.set(None);
        form_open.set(true);
        spawn_local(async move {
            match api::entity(&id).await {
                Ok(e) => {
                    if e.summary.entity_type.as_ref().map(|t| t.is_location).unwrap_or(false) {
                        editing_entity.set(Some(e));
                    } else {
                        editing_id.set(None);
                        form_open.set(false);
                        load_error.set(Some("该实体不是位置类型，无法在位置管理中编辑。".into()));
                    }
                }
                Err(err) => {
                    editing_id.set(None);
                    form_open.set(false);
                    load_error.set(Some(format!("加载位置信息失败：{err}")));
                }
            }
        });
    });

    let ask_delete = Callback::new(move |id: String| {
        match locations.get_untracked() {
            Some(Ok(page)) => {
                let name = page.items.iter().find(|i| i.id == id).map(|i| i.name.clone()).unwrap_or_else(|| "该位置".into());
                let (subs, items) = delete_impact(&page.items, &id);
                delete_error.set(None);
                pending_delete.set(Some((id, name, subs, items)));
            }
            Some(Err(err)) => load_error.set(Some(format!("位置列表加载失败：{err}"))),
            None => load_error.set(Some("位置列表尚未加载完成，请稍后重试。".into())),
        }
    });

    let ask_archive = Callback::new(move |id: String| {
        if let Some(Ok(page)) = locations.get_untracked() {
            if let Some(e) = page.items.iter().find(|i| i.id == id) {
                let next = !e.archived;
                let id2 = id.clone();
                load_error.set(None);
                spawn_local(async move {
                    match api::patch_entity(&id2, &common::dto::EntityPatch { archived: Some(next), ..Default::default() }).await {
                        Ok(_) => {
                            if next && !include_archived.get_untracked() {
                                notice.set(Some("位置已归档；勾选「显示已归档位置」可再次查看或取消归档。".into()));
                            } else {
                                notice.set(Some(if next { "位置已归档。".into() } else { "已取消归档。".into() }));
                            }
                            locations.refetch();
                        }
                        Err(err) => load_error.set(Some(format!("操作失败：{err}"))),
                    }
                });
            }
        }
    });

    let on_finish = Callback::new(move |_: ()| {
        form_open.set(false);
        editing_id.set(None);
        editing_entity.set(None);
    });
    let on_saved = Callback::new(move |new_id: String| {
        form_open.set(false);
        editing_id.set(None);
        editing_entity.set(None);
        if new_id.is_empty() {
            // 编辑已有位置：留在列表并刷新树，保留已保存反馈。
            notice.set(Some("位置已保存。".into()));
            locations.refetch();
        } else {
            // 新建位置：直接进入详情，可立即继续挂载子位置与物品。
            goto(&format!("/locations/{new_id}"));
        }
    });

    let confirm_delete = move |_| {
        let Some((id, _, _, _)) = pending_delete.get_untracked() else { return; };
        if delete_busy.get_untracked() { return; }
        delete_busy.set(true);
        delete_error.set(None);
        spawn_local(async move {
            match api::delete_entity(&id).await {
                Ok(_) => {
                    pending_delete.set(None);
                    notice.set(Some("位置及其全部下级已删除。".into()));
                    form_open.set(false);
                    locations.refetch();
                }
                Err(err) => delete_error.set(Some(format!("删除失败：{err}"))),
            }
            delete_busy.set(false);
        });
    };

    // 支持 /locations?edit={id}、/locations?new=1&parent={id} 直接打开表单。
    Effect::new(move |_| {
        let q = query.get();
        if let Some(edit) = q.get("edit").filter(|s| !s.is_empty()) {
            if editing_id.get_untracked().as_deref() != Some(edit.as_str()) {
                open_edit.run(edit);
            }
        } else if q.get("new").is_some_and(|s| !s.is_empty()) && !form_open.get_untracked() {
            open_new.run(q.get("parent").unwrap_or_default());
        }
    });

    view! {
        <div class="page">
            <div class="page-header">
                <div class="page-heading">
                    <h1 class="page-title">"位置管理"</h1>
                    <p class="page-subtitle">"用位置树组织物品：房间、柜子、抽屉……每个位置都可以继续创建子位置。"</p>
                </div>
                <div class="page-actions">
                    <label class="checkbox">
                        <input type="checkbox" bind:checked=include_archived on:change=move |_| locations.refetch() />
                        "显示已归档位置"
                    </label>
                    <button type="button" class="btn btn-primary" on:click=move |_| open_new.run(String::new())>"＋ 新建位置"</button>
                </div>
            </div>

            {move || notice.get().map(|msg| view! { <div class="notice notice-success" role="status">{msg}</div> })}
            {move || load_error.get().map(|msg| view! {
                <div class="notice notice-error" role="alert">
                    <div>
                        <span>{msg}</span>
                        <div class="notice-actions">
                            <button type="button" class="btn btn-secondary btn-sm" on:click=move |_| { load_error.set(None); locations.refetch(); }>"重试"</button>
                        </div>
                    </div>
                </div>
            })}

            <Show when=move || form_open.get()>
                {move || {
                    let all_items = locations.get_untracked().and_then(|r| r.ok()).map(|p| p.items).unwrap_or_default();
                    if editing_id.get().is_some() {
                        match editing_entity.get() {
                            Some(e) => {
                                let eid = e.summary.id.clone();
                                let edit_types: Vec<EntityTypeOut> = types_res.get_untracked().and_then(|r| r.ok()).unwrap_or_default();
                                view! { <LocationForm editing=Some(e) editing_id=Some(eid) default_parent=String::new() types=edit_types all_items=all_items on_finish=on_finish on_saved=on_saved /> }.into_any()
                            }
                            None => view! { <div class="card"><p class="loading-text" role="status">"正在加载位置信息…"</p></div> }.into_any(),
                        }
                    } else {
                        let parent = default_parent.get();
                        view! {
                            <Suspense fallback=|| view! { <p class="loading-text" role="status">"正在加载位置类型…"</p> }>
                                {move || {
                                    let parent = parent.clone();
                                    let all_items = all_items.clone();
                                    Suspend::new(async move {
                                    match types_res.get() {
                                        None => view! { <p class="loading-text">"正在加载位置类型…"</p> }.into_any(),
                                        Some(Err(err)) => view! {
                                            <div class="notice notice-error" role="alert">
                                                <div>
                                                    <strong>"加载位置类型失败"</strong>
                                                    <div>{err.message}</div>
                                                    <div class="notice-actions"><button type="button" class="btn btn-secondary btn-sm" on:click=move |_| types_res.refetch()>"重试"</button></div>
                                                </div>
                                            </div>
                                        }.into_any(),
                                        Some(Ok(list)) => {
                                            let loc_types: Vec<EntityTypeOut> = list.into_iter().filter(|t| t.is_location).collect();
                                            if loc_types.is_empty() {
                                                view! {
                                                    <div class="notice notice-warning">
                                                        <div>
                                                            <strong>"还没有可用的位置类型"</strong>
                                                            <div>"请先到「类型」页创建一个位置类型（例如：房间、柜子、收纳箱），再回来新建位置。"</div>
                                                            <div class="notice-actions"><a class="btn btn-secondary btn-sm" href="/types">"前往类型管理"</a></div>
                                                        </div>
                                                    </div>
                                                }.into_any()
                                            } else {
                                                let parent2 = parent.clone();
                                                view! {
                                                    <LocationForm editing=None editing_id=None default_parent=parent2 types=loc_types all_items=all_items on_finish=on_finish on_saved=on_saved />
                                                }.into_any()
                                            }
                                        }
                                    }
                                }) }}
                            </Suspense>
                        }.into_any()
                    }
                }}
            </Show>

            <Suspense fallback=|| view! { <p class="loading-text" role="status">"正在加载位置…"</p> }>
                {move || Suspend::new(async move {
                    match locations.get() {
                        None => view! { <p class="loading-text">"正在加载位置…"</p> }.into_any(),
                        Some(Err(err)) => view! {
                            <div class="notice notice-error" role="alert">
                                <div>
                                    <strong>"位置加载失败"</strong>
                                    <div>{err.message}</div>
                                    <div class="notice-actions">
                                        <button type="button" class="btn btn-secondary btn-sm" on:click=move |_| locations.refetch()>"重试"</button>
                                    </div>
                                </div>
                            </div>
                        }.into_any(),
                        Some(Ok(page)) => {
                            let items = page.items;
                            if items.is_empty() {
                                let inc = include_archived.get_untracked();
                                return view! {
                                    <div class="empty-state">
                                        <span class="empty-icon">"📍"</span>
                                        <span class="empty-title">{if inc { "还没有位置" } else { "没有可见的位置" }}</span>
                                        <span class="empty-text">{if inc { "创建房间、柜子、抽屉等位置，把物品放到对应位置，方便查找与统计。" } else { "可能所有位置都已归档，可勾选上方「显示已归档位置」查看，或直接新建一个位置。" }}</span>
                                        <button type="button" class="btn btn-primary" on:click=move |_| open_new.run(String::new())>"＋ 新建位置"</button>
                                    </div>
                                }.into_any();
                            }
                            let flat = flatten(&items);
                            let total_locs = items.len();
                            let total_items: i64 = items.iter().map(|i| i.item_count).sum();
                            let archived_n = items.iter().filter(|i| i.archived).count();
                            let summary = format!("共 {total_locs} 个位置{} · 直接归属物品 {total_items} 件", if archived_n > 0 { format!("（含 {archived_n} 个已归档）") } else { String::new() });
                            view! {
                                <div class="filter-summary">
                                    <span>{summary}</span>
                                    <span class="muted">"点击名称进入详情；「件物品」为该位置直接归属的未归档物品数。"</span>
                                </div>
                                <div class="card">
                                    <ul class="tree-list">
                                        {flat.into_iter().map(|(depth, it)| {
                                            let id = it.id.clone();
                                            let id_edit = id.clone();
                                            let id_child = id.clone();
                                            let id_del = id.clone();
                                            let id_arch = id.clone();
                                            let icon = loc_icon(it.entity_type.as_ref().map(|t| t.icon.as_str()).unwrap_or(""));
                                            let type_name = it.entity_type.as_ref().map(|t| t.name.clone()).unwrap_or_default();
                                            let indent = "　".repeat(depth);
                                            view! {
                                                <li class="tree-item">
                                                    <div class="tree-row">
                                                        <div class="tree-main">
                                                            <span class="tree-icon" aria-hidden="true">{icon}</span>
                                                            <div class="tree-title-block">
                                                                <a class="tree-name" href=format!("/locations/{id}")>{indent}{it.name.clone()}</a>
                                                                <div class="tree-desc">{if it.description.trim().is_empty() { type_name } else { it.description.clone() }}</div>
                                                            </div>
                                                        </div>
                                                        <div class="tree-meta">
                                                            <span class="tree-count">{format!("{} 件物品", it.item_count)}</span>
                                                            {(it.archived).then(|| view! { <span class="badge badge-muted">"已归档"</span> })}
                                                        </div>
                                                        <div class="node-actions">
                                                            <a class="btn btn-secondary btn-sm" href=format!("/locations/{id}")>"查看"</a>
                                                            <button type="button" class="btn btn-ghost btn-sm" on:click=move |_| open_edit.run(id_edit.clone())>"编辑"</button>
                                                            <button type="button" class="btn btn-ghost btn-sm" on:click=move |_| open_new.run(id_child.clone())>"新建子位置"</button>
                                                            <button type="button" class="btn btn-ghost btn-sm" on:click=move |_| ask_archive.run(id_arch.clone())>{if it.archived { "取消归档" } else { "归档" }}</button>
                                                            <button type="button" class="btn btn-danger-ghost btn-sm" on:click=move |_| ask_delete.run(id_del.clone())>"删除"</button>
                                                        </div>
                                                    </div>
                                                </li>
                                            }
                                        }).collect_view()}
                                    </ul>
                                </div>
                            }.into_any()
                        }
                    }
                })}
            </Suspense>

            {move || pending_delete.get().map(|(_id, name, subs, items)| view! {
                <div class="modal-backdrop" role="presentation">
                    <div class="modal" role="alertdialog" aria-modal="true" aria-labelledby="loc-del-title">
                        <div class="modal-header">
                            <h2 class="modal-title" id="loc-del-title">{format!("删除位置「{name}」？")}</h2>
                        </div>
                        <div class="modal-body">
                            <p>"删除位置会级联删除它下面的所有内容，且无法恢复："</p>
                            <ul class="modal-impact">
                                <li>{format!("同时删除 {subs} 个下级位置（子位置及其后代）")}</li>
                                <li>{format!("影响约 {items} 件归属这些位置的物品（仅统计未归档物品）")}</li>
                            </ul>
                            {move || delete_error.get().map(|msg| view! { <div class="notice notice-error" role="alert">{msg}</div> })}
                        </div>
                        <div class="modal-actions">
                            <button type="button" class="btn btn-secondary" disabled=move || delete_busy.get() on:click=move |_| { if !delete_busy.get_untracked() { pending_delete.set(None); delete_error.set(None); } }>"取消"</button>
                            <button type="button" class="btn btn-danger" disabled=move || delete_busy.get() on:click=confirm_delete>
                                {move || if delete_busy.get() { "删除中…" } else { "确认删除" }}
                            </button>
                        </div>
                    </div>
                </div>
            })}
            // 保留 id 以防未使用告警（错误提示仅需名称）
            <span class="sr-only" aria-hidden="true">{move || pending_delete.get().map(|(id, _, _, _)| id)}</span>
        </div>
    }
}

/// 位置详情页（/locations/:id）：头部信息、子位置、包含的物品与级联删除。
#[component]
pub fn LocationDetailPage() -> impl IntoView {
    let params = use_params_map();
    let id = move || params.get().get("id").unwrap_or_default();

    let entity_res = LocalResource::new(move || {
        let iid = id();
        async move {
            if iid.is_empty() {
                Err(api::ApiError { code: "BAD".into(), message: "缺少位置编号。".into() })
            } else {
                api::entity(&iid).await
            }
        }
    });
    let path_res = LocalResource::new(move || {
        let iid = id();
        async move { api::entity_path(&iid).await }
    });
    let all_locs = LocalResource::new(move || async move { api::location_entities(true).await });
    let include_archived = RwSignal::new(false);
    let items_res = LocalResource::new(move || {
        let iid = id();
        let inc = include_archived.get();
        async move {
            if iid.is_empty() {
                Err(api::ApiError { code: "BAD".into(), message: "缺少位置编号。".into() })
            } else {
                api::entities_by_location(&iid, inc).await
            }
        }
    });

    let action_error = RwSignal::new(None::<String>);
    let action_notice = RwSignal::new(None::<String>);
    let pending_delete = RwSignal::new(None::<(usize, i64)>);
    let delete_busy = RwSignal::new(false);
    let delete_error = RwSignal::new(None::<String>);

    let id_for_del = id;
    let ask_delete = move |_| {
        let iid = id_for_del();
        match all_locs.get_untracked() {
            Some(Ok(page)) => {
                let (subs, items) = delete_impact(&page.items, &iid);
                delete_error.set(None);
                pending_delete.set(Some((subs, items)));
            }
            Some(Err(err)) => action_error.set(Some(format!("位置列表加载失败，无法评估删除影响：{err}"))),
            None => action_error.set(Some("位置列表尚未加载完成，请稍后重试。".into())),
        }
    };
    let id_for_confirm = id;
    let confirm_delete = move |_| {
        let iid = id_for_confirm();
        if delete_busy.get_untracked() { return; }
        delete_busy.set(true);
        delete_error.set(None);
        spawn_local(async move {
            match api::delete_entity(&iid).await {
                Ok(_) => goto("/locations"),
                Err(err) => delete_error.set(Some(format!("删除失败：{err}"))),
            }
            delete_busy.set(false);
        });
    };

    view! {
        <div class="page">
            <nav class="breadcrumb" aria-label="面包屑">
                <a href="/locations">"位置"</a>
                <Suspense fallback=|| view! { <span class="crumb-sep">"/"</span><span>"…"</span> }>
                    {move || Suspend::new(async move {
                        let cur = id();
                        let paths = path_res.get().as_ref().and_then(|r| r.as_ref().ok()).cloned().unwrap_or_default();
                        view! {
                            {paths.into_iter().map(|p| {
                                if p.id == cur {
                                    view! { <span class="crumb-sep">"/"</span><span class="crumb-current">{p.name}</span> }.into_any()
                                } else {
                                    view! { <span class="crumb-sep">"/"</span><a href=format!("/locations/{}", p.id)>{p.name}</a> }.into_any()
                                }
                            }).collect_view()}
                        }
                    })}
                </Suspense>
            </nav>

            {move || action_error.get().map(|msg| view! { <div class="notice notice-error" role="alert">{msg}</div> })}
            {move || action_notice.get().map(|msg| view! { <div class="notice notice-success" role="status">{msg}</div> })}

            <Suspense fallback=|| view! { <p class="loading-text" role="status">"正在加载位置详情…"</p> }>
                {move || Suspend::new(async move {
                    match entity_res.get() {
                        None => view! { <p class="loading-text">"正在加载位置详情…"</p> }.into_any(),
                        Some(Err(err)) => view! {
                            <div class="notice notice-error" role="alert">
                                <div>
                                    <strong>"位置加载失败"</strong>
                                    <div>{err.message}</div>
                                    <div class="notice-actions">
                                        <button type="button" class="btn btn-secondary btn-sm" on:click=move |_| entity_res.refetch()>"重试"</button>
                                        <a class="btn btn-ghost btn-sm" href="/locations">"返回位置列表"</a>
                                    </div>
                                </div>
                            </div>
                        }.into_any(),
                        Some(Ok(e)) => {
                            let s = &e.summary;
                            let is_loc = s.entity_type.as_ref().map(|t| t.is_location).unwrap_or(false);
                            if !is_loc {
                                return view! {
                                    <div class="notice notice-warning">
                                        <div>
                                            <strong>{format!("「{}」不是位置实体", s.name)}</strong>
                                            <div>"该实体是物品类型，请前往物品详情页查看或编辑。"</div>
                                            <div class="notice-actions"><a class="btn btn-secondary btn-sm" href=format!("/items/{}", s.id)>"前往物品详情"</a></div>
                                        </div>
                                    </div>
                                }.into_any();
                            }
                            let eid = s.id.clone();
                            let eid_edit = eid.clone();
                            let eid_child = eid.clone();
                            let eid_arch = eid.clone();
                            let eid_child_new = eid.clone();
                            let name = s.name.clone();
                            let desc = s.description.clone();
                            let icon = loc_icon(s.entity_type.as_ref().map(|t| t.icon.as_str()).unwrap_or(""));
                            let type_name = s.entity_type.as_ref().map(|t| t.name.clone()).unwrap_or_default();
                            let archived = s.archived;
                            let direct_count = s.item_count;
                            let parent = s.parent.as_ref().map(|p| (p.id.clone(), p.name.clone()));
                            let (children, sub_total, total_desc) = match all_locs.get() {
                                Some(Ok(page)) => {
                                    let kids = direct_children(&page.items, &eid);
                                    let sub_total: i64 = kids.iter().map(|k| k.item_count).sum();
                                    let (subs, total) = delete_impact(&page.items, &eid);
                                    (Some(kids), sub_total, Some((subs, total)))
                                }
                                _ => (None, 0, None),
                            };
                            let children_section = match children {
                                None => view! { <p class="loading-text">"正在加载子位置…"</p> }.into_any(),
                                Some(kids) if kids.is_empty() => view! {
                                    <div class="empty-state">
                                        <span class="empty-icon">"📁"</span>
                                        <span class="empty-title">"暂无子位置"</span>
                                        <span class="empty-text">"可以在此位置下创建子位置，例如柜子里的抽屉。"</span>
                                        <button type="button" class="btn btn-secondary btn-sm" on:click=move |_| goto(&format!("/locations?new=1&parent={eid_child}"))>"＋ 新建子位置"</button>
                                    </div>
                                }.into_any(),
                                Some(kids) => view! {
                                    <ul class="tree-list">
                                        {kids.into_iter().map(|c| {
                                            let cid = c.id.clone();
                                            let cicon = loc_icon(c.entity_type.as_ref().map(|t| t.icon.as_str()).unwrap_or(""));
                                            view! {
                                                <li>
                                                    <div class="tree-row">
                                                        <div class="tree-main">
                                                            <span class="tree-icon" aria-hidden="true">{cicon}</span>
                                                            <a class="tree-name" href=format!("/locations/{cid}")>{c.name.clone()}</a>
                                                        </div>
                                                        <div class="tree-meta">
                                                            <span class="tree-count">{format!("{} 件物品", c.item_count)}</span>
                                                            {(c.archived).then(|| view! { <span class="badge badge-muted">"已归档"</span> })}
                                                        </div>
                                                    </div>
                                                </li>
                                            }
                                        }).collect_view()}
                                    </ul>
                                }.into_any(),
                            };
                            view! {
                                <section class="detail-hero">
                                    <div class="detail-hero-main">
                                        <span class="detail-thumb-placeholder" aria-hidden="true">{icon}</span>
                                        <div class="detail-title-block">
                                            <div class="detail-badges">
                                                <span class="badge badge-primary">{format!("位置 · {type_name}")}</span>
                                                {(archived).then(|| view! { <span class="badge badge-muted">"已归档"</span> })}
                                                <span class="badge badge-info">{format!("直接归属 {direct_count} 件")}</span>
                                                {parent.clone().map(|(pid, pname)| view! { <a class="badge badge-muted" href=format!("/locations/{pid}")>{format!("上级：{pname}")}</a> })}
                                            </div>
                                            <h1 class="detail-title">{name.clone()}</h1>
                                            <p class="detail-desc">{if desc.trim().is_empty() { "暂无描述".to_string() } else { desc.clone() }}</p>
                                        </div>
                                    </div>
                                    <div class="detail-actions">
                                        <button type="button" class="btn btn-secondary btn-sm" on:click=move |_| goto("/locations")>"← 返回列表"</button>
                                        <button type="button" class="btn btn-primary btn-sm" on:click=move |_| goto(&format!("/locations?edit={eid_edit}"))>"编辑位置"</button>
                                        <button type="button" class="btn btn-secondary btn-sm" on:click=move |_| goto(&format!("/locations?new=1&parent={eid_child_new}"))>"＋ 新建子位置"</button>
                                        <button type="button" class="btn btn-secondary btn-sm" on:click=move |_| {
                                            let eid = eid_arch.clone();
                                            action_error.set(None);
                                            spawn_local(async move {
                                                match api::patch_entity(&eid, &common::dto::EntityPatch { archived: Some(!archived), ..Default::default() }).await {
                                                    Ok(_) => {
                                                        action_notice.set(Some(if archived { "已取消归档。".into() } else { "位置已归档。".into() }));
                                                        entity_res.refetch();
                                                        all_locs.refetch();
                                                    }
                                                    Err(err) => action_error.set(Some(format!("操作失败：{err}"))),
                                                }
                                            });
                                        }>{if archived { "取消归档" } else { "归档" }}</button>
                                        <button type="button" class="btn btn-danger-ghost btn-sm" on:click=ask_delete>"删除位置"</button>
                                    </div>
                                </section>

                                <div class="detail-grid">
                                    <section class="info-card">
                                        <h2 class="info-card-title">"子位置"</h2>
                                        {children_section}
                                    </section>
                                    <section class="info-card">
                                        <h2 class="info-card-title">"统计概览"</h2>
                                        <dl class="info-list">
                                            <dt>"直接归属物品"</dt><dd>{format!("{direct_count} 件（未归档）")}</dd>
                                            <dt>"子位置物品合计"</dt><dd>{format!("{sub_total} 件（未归档，直接归属各子位置）")}</dd>
                                            <dt>"删除将影响"</dt><dd>{match total_desc {
                                                Some((subs, total)) => format!("{subs} 个下级位置 · 约 {total} 件物品"),
                                                None => "计算中…".to_string(),
                                            }}</dd>
                                            <dt>"位置状态"</dt><dd>{if archived { "已归档（仍可查看与恢复）" } else { "使用中" }}</dd>
                                            <dt>"位置编号"</dt><dd class="mono">{eid.clone()}</dd>
                                        </dl>
                                    </section>
                                </div>
                            }.into_any()
                        }
                    }
                })}
            </Suspense>

            <section class="card">
                <div class="card-header">
                    <div>
                        <h2 class="card-title">"包含的物品"</h2>
                        <p class="card-subtitle">"按有效位置匹配：直接归属此位置的物品，以及已同步到其子位置的物品。"</p>
                    </div>
                    <div class="card-header-actions">
                        <label class="checkbox">
                            <input type="checkbox" bind:checked=include_archived on:change=move |_| items_res.refetch() />
                            "显示已归档物品"
                        </label>
                        <a class="btn btn-secondary btn-sm" href="/items/new">"＋ 新建物品"</a>
                    </div>
                </div>
                <Suspense fallback=|| view! { <p class="loading-text" role="status">"正在加载物品…"</p> }>
                    {move || Suspend::new(async move {
                        match items_res.get() {
                            None => view! { <p class="loading-text">"正在加载物品…"</p> }.into_any(),
                            Some(Err(err)) => view! {
                                <div class="notice notice-error" role="alert">
                                    <div>
                                        <strong>"物品加载失败"</strong>
                                        <div>{err.message}</div>
                                        <div class="notice-actions"><button type="button" class="btn btn-secondary btn-sm" on:click=move |_| items_res.refetch()>"重试"</button></div>
                                    </div>
                                </div>
                            }.into_any(),
                            Some(Ok(page)) => {
                                if page.items.is_empty() {
                                    return view! {
                                        <div class="empty-state">
                                            <span class="empty-icon">"📦"</span>
                                            <span class="empty-title">"这里还没有物品"</span>
                                            <span class="empty-text">"编辑物品并把位置设为该位置，或在此位置下创建子位置。"</span>
                                            <a class="btn btn-primary btn-sm" href="/items/new">"＋ 新建物品"</a>
                                        </div>
                                    }.into_any();
                                }
                                let total = page.total;
                                view! {
                                    <p class="filter-summary"><span>{format!("共 {total} 件物品")}</span><span class="muted">"点击名称进入物品详情"</span></p>
                                    <div class="table-wrap">
                                        <table class="table items-table">
                                            <thead>
                                                <tr>
                                                    <th>"物品"</th>
                                                    <th>"数量"</th>
                                                    <th>"购买价格"</th>
                                                    <th>"总价"</th>
                                                    <th>"位置"</th>
                                                    <th>"更新时间"</th>
                                                    <th>"标签"</th>
                                                </tr>
                                            </thead>
                                            <tbody>
                                                {page.items.into_iter().map(|it| {
                                                    let iid = it.id.clone();
                                                    let low = is_low_stock(&it);
                                                    let thumb = it.thumbnail_id.clone().map(|tid| api::attachment_url(&iid, &tid));
                                                    let loc = it.location.as_ref().map(|l| l.name.clone()).unwrap_or_else(|| "未设置".into());
                                                    let updated = it.updated_at.format("%Y-%m-%d").to_string();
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
                                                            <td class=if low { "qty-low" } else { "qty-ok" }>
                                                                {it.quantity}
                                                                <div class="cell-sub">{format!("最低 {min_q}")}</div>
                                                            </td>
                                                            <td class="price-cell">{format!("¥{:.2}", it.purchase_price)}</td>
                                                            <td class="price-cell">{format!("¥{:.2}", it.total_price)}</td>
                                                            <td>{loc}</td>
                                                            <td class="nowrap">{updated}</td>
                                                            <td>
                                                                {if tags.is_empty() {
                                                                    view! { <span class="muted">"—"</span> }.into_any()
                                                                } else {
                                                                    view! { <div class="tag-list">{tags.into_iter().map(|t| view! { <span class="tag">{t.name}</span> }).collect_view()}</div> }.into_any()
                                                                }}
                                                            </td>
                                                        </tr>
                                                    }
                                                }).collect_view()}
                                            </tbody>
                                        </table>
                                    </div>
                                }.into_any()
                            }
                        }
                    })}
                </Suspense>
            </section>

            {move || pending_delete.get().map(|(subs, items)| view! {
                <div class="modal-backdrop" role="presentation">
                    <div class="modal" role="alertdialog" aria-modal="true" aria-labelledby="loc-detail-del-title">
                        <div class="modal-header">
                            <h2 class="modal-title" id="loc-detail-del-title">"删除这个位置？"</h2>
                        </div>
                        <div class="modal-body">
                            <p>"删除位置会级联删除它下面的所有内容，且无法恢复："</p>
                            <ul class="modal-impact">
                                <li>{format!("同时删除 {subs} 个下级位置（子位置及其后代）")}</li>
                                <li>{format!("影响约 {items} 件归属这些位置的物品（仅统计未归档物品）")}</li>
                            </ul>
                            {move || delete_error.get().map(|msg| view! { <div class="notice notice-error" role="alert">{msg}</div> })}
                        </div>
                        <div class="modal-actions">
                            <button type="button" class="btn btn-secondary" disabled=move || delete_busy.get() on:click=move |_| { if !delete_busy.get_untracked() { pending_delete.set(None); delete_error.set(None); } }>"取消"</button>
                            <button type="button" class="btn btn-danger" disabled=move || delete_busy.get() on:click=confirm_delete>
                                {move || if delete_busy.get() { "删除中…" } else { "确认删除" }}
                            </button>
                        </div>
                    </div>
                </div>
            })}
        </div>
    }
}
