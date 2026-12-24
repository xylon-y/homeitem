//! 保养记录页面。

use leptos::prelude::*;
use leptos_router::hooks::use_params_map;
use crate::api;

use common::dto::{MaintenanceCreate, MaintenanceUpdate};
use leptos::task::spawn_local;

type Ts = chrono::DateTime<chrono::Utc>;

/// 将 `<input type="date">` 的 "YYYY-MM-DD" 字符串解析为 UTC 时间。
fn parse_date(s: &str) -> Option<Ts> {
    if s.trim().is_empty() {
        return None;
    }
    chrono::NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d")
        .ok()
        .and_then(|d| d.and_hms_opt(0, 0, 0))
        .map(|dt| chrono::DateTime::from_naive_utc_and_offset(dt, chrono::Utc))
}

/// 将时间格式化为 date input 需要的 "YYYY-MM-DD"。
fn fmt_date(d: Option<Ts>) -> String {
    d.map(|dt| dt.format("%Y-%m-%d").to_string()).unwrap_or_default()
}

#[component]
pub fn MaintenancePage() -> impl IntoView {
    let params = use_params_map();
    let id = move || params.get().get("id").unwrap_or_default();

    // 物品名称（面包屑用）。
    let entity = LocalResource::new(move || {
        let iid = id();
        async move { api::entity(&iid).await }
    });

    // 状态筛选与记录列表。
    let status = RwSignal::new("all".to_string());
    let records = LocalResource::new(move || {
        let iid = id();
        let st = status.get();
        async move { api::maintenance(&iid, &st).await }
    });

    // 新建 / 编辑表单状态。
    let editing = RwSignal::new(None::<String>);
    let form_name = RwSignal::new(String::new());
    let form_desc = RwSignal::new(String::new());
    let form_cost = RwSignal::new(String::new());
    let form_completed = RwSignal::new(String::new());
    let form_scheduled = RwSignal::new(String::new());
    let error = RwSignal::new(Option::<String>::None);
    let notice = RwSignal::new(Option::<String>::None);
    let busy = RwSignal::new(false);
    let pending_delete = RwSignal::new(Option::<(String, String)>::None);
    let delete_busy = RwSignal::new(false);

    let clear_form = move || {
        editing.set(None);
        form_name.set(String::new());
        form_desc.set(String::new());
        form_cost.set(String::new());
        form_completed.set(String::new());
        form_scheduled.set(String::new());
        error.set(None);
    };

    let on_submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        if busy.get_untracked() {
            return;
        }
        let eid = id();
        let mid = editing.get_untracked();
        let name = form_name.get_untracked().trim().to_string();
        if name.is_empty() {
            error.set(Some("名称不能为空".to_string()));
            return;
        }
        let description = form_desc.get_untracked();
        let cost_raw = form_cost.get_untracked();
        let cost = if cost_raw.trim().is_empty() { 0.0 } else {
            match cost_raw.trim().parse::<f64>() {
                Ok(v) if v >= 0.0 => v,
                _ => {
                    error.set(Some("费用必须是有效的非负数字".to_string()));
                    return;
                }
            }
        };
        let completed_date = parse_date(&form_completed.get_untracked());
        let scheduled_date = parse_date(&form_scheduled.get_untracked());
        error.set(None);
        notice.set(None);
        busy.set(true);
        spawn_local(async move {
            let result = match mid {
                Some(mid) => api::update_maintenance(
                    &eid,
                    &mid,
                    &MaintenanceUpdate {
                        name,
                        description,
                        cost,
                        completed_date,
                        scheduled_date,
                    },
                )
                .await
                .map(|_| ()),
                None => api::create_maintenance(
                    &eid,
                    &MaintenanceCreate {
                        name,
                        description,
                        cost,
                        completed_date,
                        scheduled_date,
                    },
                )
                .await
                .map(|_| ()),
            };
            busy.set(false);
            match result {
                Ok(_) => {
                    clear_form();
                    notice.set(Some("保养记录已保存".to_string()));
                    records.refetch();
                }
                Err(e) => error.set(Some(e.message)),
            }
        });
    };

    view! {
        <div class="page">
            <nav class="breadcrumb" aria-label="面包屑">
                <a href="/items">"物品"</a>
                <span class="crumb-sep">"/"</span>
                <Suspense fallback={|| view! { <span class="muted">"…"</span> }}>
                    {move || Suspend::new(async move {
                        match entity.get() {
                            Some(Ok(e)) => {
                                let href = format!("/items/{}", e.summary.id);
                                view! { <a href=href>{e.summary.name}</a> }.into_any()
                            }
                            Some(Err(e)) => view! { <span class="muted">{format!("物品加载失败：{}", e.message)}</span> }.into_any(),
                            None => view! { <span class="muted">"…"</span> }.into_any(),
                        }
                    })}
                </Suspense>
                <span class="crumb-sep">"/"</span>
                <span class="crumb-current">"保养记录"</span>
            </nav>

            <div class="page-header">
                <div class="page-heading">
                    <h1 class="page-title">"保养记录"</h1>
                    <p class="page-subtitle">"跟踪清洁、检修与耗材更换计划。"</p>
                </div>
                <div class="page-actions">
                    <Suspense fallback={|| view! { }}>
                        {move || Suspend::new(async move {
                            match entity.get() {
                                Some(Ok(e)) => {
                                    let href = format!("/items/{}", e.summary.id);
                                    view! { <a class="btn btn-secondary" href=href>"返回物品详情"</a> }.into_any()
                                }
                                _ => view! { <a class="btn btn-secondary" href="/items">"返回物品列表"</a> }.into_any(),
                            }
                        })}
                    </Suspense>
                </div>
            </div>

            <Show when={move || notice.get().is_some()}>
                <div class="notice notice-success" role="status"><span>{notice}</span></div>
            </Show>
            <Show when={move || error.get().is_some() && editing.get().is_none()}>
                <div class="notice notice-error" role="alert"><span>{error}</span></div>
            </Show>

            <section class="card">
                <div class="card-header">
                    <div>
                        <h2 class="card-title">"记录列表"</h2>
                        <p class="card-subtitle">"按状态筛选保养记录。"</p>
                    </div>
                    <div class="card-header-actions">
                        <label class="filter-field">
                            <span class="field-label">"状态"</span>
                            <select on:change=move |ev| {
                                let v = event_target_value(&ev);
                                status.set(v);
                            }>
                                <option value="all" prop:selected=move || status.get() == "all">"全部"</option>
                                <option value="scheduled" prop:selected=move || status.get() == "scheduled">"计划中"</option>
                                <option value="completed" prop:selected=move || status.get() == "completed">"已完成"</option>
                            </select>
                        </label>
                    </div>
                </div>
                <Suspense fallback={|| view! { <p class="loading-text">"加载中…"</p> }}>
                    {move || Suspend::new(async move {
                        match records.get() {
                            Some(Ok(list)) if !list.is_empty() => view! {
                                <div class="table-wrap">
                                    <table class="table items-table maintenance-table">
                                        <thead>
                                            <tr>
                                                <th>"名称"</th>
                                                <th>"说明"</th>
                                                <th class="text-right">"费用"</th>
                                                <th>"日期"</th>
                                                <th>"状态"</th>
                                                <th>"操作"</th>
                                            </tr>
                                        </thead>
                                        <tbody>
                                            {list.into_iter().map(|m| {
                                                let mid = m.id.clone();
                                                let mid_del = mid.clone();
                                                let name = m.name.clone();
                                                let name_cell = name.clone();
                                                let name_del = name.clone();
                                                let desc = m.description.clone();
                                                let desc_cell = desc.clone();
                                                let cost = m.cost;
                                                let completed = m.completed_date;
                                                let scheduled = m.scheduled_date;
                                                let date = fmt_date(completed.or(scheduled));
                                                let (badge, badge_class) = if completed.is_some() {
                                                    ("已完成", "badge badge-success")
                                                } else if scheduled.is_some() {
                                                    ("计划中", "badge badge-warning")
                                                } else {
                                                    ("待安排", "badge badge-muted")
                                                };
                                                view! {
                                                    <tr>
                                                        <td><strong>{name_cell}</strong></td>
                                                        <td>{if desc_cell.is_empty() { "—".to_string() } else { desc_cell }}</td>
                                                        <td class="text-right price-cell">{format!("¥{cost:.2}")}</td>
                                                        <td class="nowrap">{if date.is_empty() { "—".to_string() } else { date }}</td>
                                                        <td><span class=badge_class>{badge}</span></td>
                                                        <td>
                                                            <div class="table-actions">
                                                                <button type="button" class="btn btn-secondary btn-sm" on:click=move |_| {
                                                                    editing.set(Some(mid.clone()));
                                                                    form_name.set(name.clone());
                                                                    form_desc.set(desc.clone());
                                                                    form_cost.set(if cost == 0.0 { String::new() } else { cost.to_string() });
                                                                    form_completed.set(fmt_date(completed));
                                                                    form_scheduled.set(fmt_date(scheduled));
                                                                    error.set(None);
                                                                    notice.set(None);
                                                                }>"编辑"</button>
                                                                <button type="button" class="btn btn-danger-ghost btn-sm" on:click=move |_| {
                                                                    error.set(None);
                                                                    notice.set(None);
                                                                    pending_delete.set(Some((mid_del.clone(), name_del.clone())));
                                                                }>"删除"</button>
                                                            </div>
                                                        </td>
                                                    </tr>
                                                }
                                            }).collect_view()}
                                        </tbody>
                                    </table>
                                </div>
                            }.into_any(),
                            Some(Ok(_)) => view! {
                                <div class="empty-state">
                                    <span class="empty-icon" aria-hidden="true">"🧰"</span>
                                    <span class="empty-title">"暂无保养记录"</span>
                                    <span class="empty-text">"在下方添加第一条保养记录。"</span>
                                </div>
                            }.into_any(),
                            Some(Err(e)) => view! {
                                <div class="notice notice-error" role="alert">
                                    <span>{format!("保养记录加载失败：{}", e.message)}</span>
                                    <div class="notice-actions"><button type="button" class="btn btn-secondary btn-sm" on:click=move |_| { records.refetch(); }>"重试"</button></div>
                                </div>
                            }.into_any(),
                            None => view! { <p class="loading-text">"加载中…"</p> }.into_any(),
                        }
                    })}
                </Suspense>
            </section>

            <section class="card editor-card">
                <div class="card-header">
                    <h2 class="card-title">{move || if editing.get().is_some() { "编辑保养记录" } else { "新建保养记录" }}</h2>
                </div>
                <form class="form" on:submit=on_submit>
                    <div class="form-grid">
                        <label class="field">
                            <span class="field-label">"名称" <span class="field-required">"*"</span></span>
                            <input type="text" bind:value=form_name required placeholder="例如：更换滤芯" />
                        </label>
                        <label class="field">
                            <span class="field-label">"说明"</span>
                            <input type="text" bind:value=form_desc placeholder="可选，记录细节" />
                        </label>
                        <label class="field">
                            <span class="field-label">"费用"</span>
                            <input type="number" min="0" step="0.01" bind:value=form_cost placeholder="0.00" />
                        </label>
                        <label class="field">
                            <span class="field-label">"完成日期"</span>
                            <input type="date" bind:value=form_completed />
                            <span class="field-hint">"填写后视为已完成"</span>
                        </label>
                        <label class="field">
                            <span class="field-label">"计划日期"</span>
                            <input type="date" bind:value=form_scheduled />
                        </label>
                    </div>
                    <Show when=move || error.get().is_some() && editing.get().is_some()>
                        <div class="notice notice-error" role="alert"><span>{error}</span></div>
                    </Show>
                    <div class="form-actions">
                        <button type="submit" class="btn btn-primary" disabled=move || busy.get()>
                            {move || if busy.get() { "保存中…" } else { "保存" }}
                        </button>
                        <Show when=move || editing.get().is_some()>
                            <button type="button" class="btn btn-secondary" on:click=move |_| clear_form()>"取消编辑"</button>
                        </Show>
                    </div>
                </form>
            </section>

            <Show when={move || pending_delete.get().is_some()}>
                <div class="modal-backdrop" role="presentation" on:click=move |_| { if !delete_busy.get() { pending_delete.set(None); } }>
                    <div class="modal" role="alertdialog" aria-modal="true" aria-labelledby="maint-del-title">
                        <div class="modal-header"><h2 class="modal-title" id="maint-del-title">"删除保养记录"</h2></div>
                        <div class="modal-body">
                            <p>{move || pending_delete.get().map(|(_, n)| format!("确定删除保养记录「{}」？此操作不可撤销。", n)).unwrap_or_default()}</p>
                        </div>
                        <div class="modal-actions">
                            <button type="button" class="btn btn-secondary" disabled=move || delete_busy.get() on:click=move |_| pending_delete.set(None)>"取消"</button>
                            <button type="button" class="btn btn-danger" disabled=move || delete_busy.get() on:click=move |_| {
                                if delete_busy.get_untracked() { return; }
                                let Some((mid, _)) = pending_delete.get_untracked() else { return; };
                                let eid = id();
                                delete_busy.set(true);
                                spawn_local(async move {
                                    match api::delete_maintenance(&eid, &mid).await {
                                        Ok(_) => {
                                            delete_busy.set(false);
                                            pending_delete.set(None);
                                            notice.set(Some("保养记录已删除".to_string()));
                                            records.refetch();
                                        }
                                        Err(e) => {
                                            delete_busy.set(false);
                                            pending_delete.set(None);
                                            error.set(Some(format!("删除失败：{}", e.message)));
                                        }
                                    }
                                });
                            }>{move || if delete_busy.get() { "删除中…" } else { "确认删除" }}</button>
                        </div>
                    </div>
                </div>
            </Show>
        </div>
    }
}
