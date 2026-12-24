//! 提醒与通知器页面。

use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::api;
use common::dto::{NotifierCreate, NotifierKind, NotifierUpdate, ReminderKind};

/// 提醒汇总页：保修到期 / 自定义提醒 / 保养计划 / 库存不足。
#[component]
pub fn RemindersPage() -> impl IntoView {
    let kind_filter = RwSignal::new(String::new());
    let results = LocalResource::new(move || {
        let kind = kind_filter.get();
        async move {
            let q = if kind.is_empty() {
                String::new()
            } else {
                format!("kinds={kind}")
            };
            api::reminders(&q).await
        }
    });

    view! {
        <div class="page">
            <div class="page-header">
                <div class="page-heading">
                    <h1 class="page-title">"提醒"</h1>
                    <p class="page-subtitle">"保修到期、自定义提醒、保养计划与库存不足的汇总。"</p>
                </div>
                <div class="page-actions">
                    <a class="btn btn-secondary" href="/notifiers">"通知器设置"</a>
                </div>
            </div>

            <section class="card">
                <div class="card-header">
                    <div>
                        <h2 class="card-title">"提醒概览"</h2>
                        <p class="card-subtitle">"按类型筛选需要处理的事项。"</p>
                    </div>
                    <div class="card-header-actions">
                        <label class="filter-field">
                            <span class="field-label">"提醒类型"</span>
                            <select
                                id="reminder-kind"
                                on:change=move |ev| {
                                    kind_filter.set(event_target_value(&ev));
                                }
                            >
                                <option value="" selected=move || kind_filter.get().is_empty()>"全部"</option>
                                <option value="warranty" selected=move || kind_filter.get() == "warranty">"保修到期"</option>
                                <option value="reminder" selected=move || kind_filter.get() == "reminder">"自定义提醒"</option>
                                <option value="maintenance" selected=move || kind_filter.get() == "maintenance">"保养计划"</option>
                                <option value="lowStock" selected=move || kind_filter.get() == "lowStock">"库存不足"</option>
                            </select>
                        </label>
                    </div>
                </div>
                <Suspense fallback={|| view! { <p class="loading-text">"加载中…"</p> }}>
                    {move || Suspend::new(async move {
                        match results.get() {
                            Some(Ok(resp)) => {
                                let counts = resp.counts;
                                let rows = resp.items;
                                view! {
                                    <div class="stat-grid stat-grid-3">
                                        <div class="stat-card feature-warn">
                                            <span class="stat-icon" aria-hidden="true">"⏰"</span>
                                            <span class="stat-label">"已逾期"</span>
                                            <span class="stat-value">{counts.overdue}</span>
                                            <span class="stat-hint">"需要尽快处理"</span>
                                        </div>
                                        <div class="stat-card">
                                            <span class="stat-icon" aria-hidden="true">"🔔"</span>
                                            <span class="stat-label">"即将到期"</span>
                                            <span class="stat-value">{counts.due_soon}</span>
                                            <span class="stat-hint">"临近提醒日期"</span>
                                        </div>
                                        <div class="stat-card">
                                            <span class="stat-icon" aria-hidden="true">"📋"</span>
                                            <span class="stat-label">"提醒总数"</span>
                                            <span class="stat-value">{counts.total}</span>
                                            <span class="stat-hint">"当前筛选结果"</span>
                                        </div>
                                    </div>

                                    {if rows.is_empty() {
                                        view! {
                                            <div class="empty-state">
                                                <span class="empty-icon" aria-hidden="true">"✅"</span>
                                                <span class="empty-title">"当前没有提醒"</span>
                                                <span class="empty-text">"所有事项都在计划内，或该类型暂无数据。"</span>
                                            </div>
                                        }.into_any()
                                    } else {
                                        view! {
                                            <div class="table-wrap">
                                                <table class="table items-table reminders-table">
                                                    <thead>
                                                        <tr>
                                                            <th>"类型"</th>
                                                            <th>"物品"</th>
                                                            <th>"日期"</th>
                                                            <th>"剩余天数"</th>
                                                            <th>"状态"</th>
                                                        </tr>
                                                    </thead>
                                                    <tbody>
                                                        {rows.into_iter().map(|item| {
                                                            let label = reminder_kind_label(item.kind);
                                                            let name = item.entity_name.clone();
                                                            let id = item.entity_id.clone();
                                                            let date = item.date.format("%Y-%m-%d").to_string();
                                                            let days = item.days_remaining;
                                                            let days_text = if days < 0 {
                                                                format!("逾期 {} 天", -days)
                                                            } else if days == 0 {
                                                                "今天".to_string()
                                                            } else {
                                                                format!("{} 天后", days)
                                                            };
                                                            let overdue = item.overdue;
                                                            let (status_label, status_class) = if overdue {
                                                                ("已逾期", "badge badge-danger")
                                                            } else if days <= 7 {
                                                                ("即将到期", "badge badge-warning")
                                                            } else {
                                                                ("待处理", "badge badge-info")
                                                            };
                                                            let days_class = if overdue { "qty-low" } else { "qty-ok" };
                                                            view! {
                                                                <tr>
                                                                    <td><span class="badge badge-muted">{label}</span></td>
                                                                    <td><a href={format!("/items/{id}")}><strong>{name}</strong></a></td>
                                                                    <td class="nowrap">{date}</td>
                                                                    <td class=days_class>{days_text}</td>
                                                                    <td><span class=status_class>{status_label}</span></td>
                                                                </tr>
                                                            }
                                                        }).collect_view()}
                                                    </tbody>
                                                </table>
                                            </div>
                                        }.into_any()
                                    }}
                                }.into_any()
                            }
                            Some(Err(e)) => view! {
                                <div class="notice notice-error" role="alert">
                                    <span>{format!("加载失败：{}", e.message)}</span>
                                    <div class="notice-actions"><button type="button" class="btn btn-secondary btn-sm" on:click=move |_| { results.refetch(); }>"重试"</button></div>
                                </div>
                            }.into_any(),
                            None => view! { <p class="loading-text">"加载中…"</p> }.into_any(),
                        }
                    })}
                </Suspense>
            </section>
        </div>
    }
}

/// 通知器管理页：列表 + 新建/编辑表单 + 删除与测试发送。
#[component]
pub fn NotifiersPage() -> impl IntoView {
    let list = LocalResource::new(move || async move { api::notifiers().await });

    let name = RwSignal::new(String::new());
    let kind = RwSignal::new(String::from("email"));
    let target = RwSignal::new(String::new());
    let is_active = RwSignal::new(true);
    let kw = RwSignal::new(false);
    let kr = RwSignal::new(false);
    let km = RwSignal::new(false);
    let kl = RwSignal::new(false);
    let editing_id: RwSignal<Option<String>> = RwSignal::new(None);
    let error: RwSignal<Option<String>> = RwSignal::new(None);
    let notice: RwSignal<Option<String>> = RwSignal::new(None);
    let busy = RwSignal::new(false);
    let testing_id: RwSignal<Option<String>> = RwSignal::new(None);
    let pending_delete: RwSignal<Option<(String, String)>> = RwSignal::new(None);
    let delete_busy = RwSignal::new(false);

    let set_error = move |m: String| {
        notice.set(None);
        error.set(Some(m));
    };
    let set_notice = move |m: String| {
        error.set(None);
        notice.set(Some(m));
    };
    let reset_form = move || {
        editing_id.set(None);
        name.set(String::new());
        kind.set("email".to_string());
        target.set(String::new());
        is_active.set(true);
        kw.set(false);
        kr.set(false);
        km.set(false);
        kl.set(false);
    };

    view! {
        <div class="page">
            <div class="page-header">
                <div class="page-heading">
                    <h1 class="page-title">"通知器"</h1>
                    <p class="page-subtitle">"配置邮件或 Webhook，在保修、提醒、保养或库存不足时收到通知。"</p>
                </div>
                <div class="page-actions">
                    <a class="btn btn-secondary" href="/reminders">"查看提醒"</a>
                </div>
            </div>

            <Show when={move || notice.get().is_some()}>
                <div class="notice notice-success" role="status"><span>{notice}</span></div>
            </Show>
            <Show when={move || error.get().is_some()}>
                <div class="notice notice-error" role="alert"><span>{error}</span></div>
            </Show>

            <section class="card editor-card">
                <div class="card-header">
                    <h2 class="card-title">{move || if editing_id.get().is_some() { "编辑通知器" } else { "新建通知器" }}</h2>
                </div>
                <form class="form" on:submit=move |ev| {
                    ev.prevent_default();
                    if busy.get_untracked() {
                        return;
                    }
                    let n = name.get_untracked().trim().to_string();
                    let t = target.get_untracked().trim().to_string();
                    if n.is_empty() {
                        set_error("名称不能为空".to_string());
                        return;
                    }
                    if t.is_empty() {
                        set_error("目标地址不能为空".to_string());
                        return;
                    }
                    let k = if kind.get_untracked() == "webhook" { NotifierKind::Webhook } else { NotifierKind::Email };
                    let active = is_active.get_untracked();
                    let mut ks = Vec::new();
                    if kw.get_untracked() { ks.push(ReminderKind::Warranty); }
                    if kr.get_untracked() { ks.push(ReminderKind::Reminder); }
                    if km.get_untracked() { ks.push(ReminderKind::Maintenance); }
                    if kl.get_untracked() { ks.push(ReminderKind::LowStock); }
                    let editing = editing_id.get_untracked();
                    error.set(None);
                    notice.set(None);
                    busy.set(true);
                    spawn_local(async move {
                        let result = match &editing {
                            Some(id) => api::update_notifier(id, &NotifierUpdate {
                                name: n, kind: k, target: t, is_active: active, kinds: ks,
                            }).await.map(|_| ()),
                            None => api::create_notifier(&NotifierCreate {
                                name: n, kind: k, target: t, is_active: active, kinds: ks,
                            }).await.map(|_| ()),
                        };
                        busy.set(false);
                        match result {
                            Ok(()) => {
                                reset_form();
                                set_notice("保存成功".to_string());
                                list.refetch();
                            }
                            Err(e) => set_error(format!("保存失败：{}", e.message)),
                        }
                    });
                }>
                    <div class="form-grid">
                        <label class="field">
                            <span class="field-label">"名称" <span class="field-required">"*"</span></span>
                            <input type="text" bind:value=name required placeholder="例如：家庭邮箱" />
                        </label>
                        <label class="field">
                            <span class="field-label">"类型"</span>
                            <select bind:value=kind>
                                <option value="email">"邮件（email）"</option>
                                <option value="webhook">"Webhook"</option>
                            </select>
                        </label>
                        <label class="field field-full">
                            <span class="field-label">"目标（邮箱地址或 Webhook URL）" <span class="field-required">"*"</span></span>
                            <input type="text" bind:value=target required placeholder="name@example.com 或 https://…" />
                        </label>
                        <label class="checkbox-row field-full">
                            <input type="checkbox" bind:checked=is_active />
                            <span>"启用该通知器"</span>
                        </label>
                        <fieldset class="field field-full checkbox-group">
                            <legend class="field-label">"订阅的提醒类型"</legend>
                            <div class="kind-checks">
                                <label class="checkbox-row"><input type="checkbox" bind:checked=kw /><span>"保修到期"</span></label>
                                <label class="checkbox-row"><input type="checkbox" bind:checked=kr /><span>"自定义提醒"</span></label>
                                <label class="checkbox-row"><input type="checkbox" bind:checked=km /><span>"保养计划"</span></label>
                                <label class="checkbox-row"><input type="checkbox" bind:checked=kl /><span>"库存不足"</span></label>
                            </div>
                        </fieldset>
                    </div>
                    <div class="form-actions">
                        <button type="submit" class="btn btn-primary" disabled=move || busy.get()>
                            {move || if busy.get() { "保存中…" } else { "保存" }}
                        </button>
                        <button type="button" class="btn btn-secondary" on:click=move |_| {
                            reset_form();
                            error.set(None);
                            notice.set(None);
                        }>"取消"</button>
                    </div>
                </form>
            </section>

            <section class="card">
                <div class="card-header">
                    <div>
                        <h2 class="card-title">"已配置的通知器"</h2>
                        <p class="card-subtitle">"删除前会再次确认；测试发送会立即调用目标。"</p>
                    </div>
                </div>
                <Suspense fallback={|| view! { <p class="loading-text">"加载中…"</p> }}>
                    {move || Suspend::new(async move {
                        match list.get() {
                            Some(Ok(items)) if !items.is_empty() => view! {
                                <div class="table-wrap">
                                    <table class="table items-table notifiers-table">
                                        <thead>
                                            <tr>
                                                <th>"名称"</th>
                                                <th>"类型"</th>
                                                <th>"目标"</th>
                                                <th>"状态"</th>
                                                <th>"订阅类型"</th>
                                                <th>"操作"</th>
                                            </tr>
                                        </thead>
                                        <tbody>
                                            {items.into_iter().map(|n| {
                                                let edit_id = n.id.clone();
                                                let del_id = n.id.clone();
                                                let test_id = n.id.clone();
                                                let nm = n.name.clone();
                                                let nm_del = nm.clone();
                                                let tg = n.target.clone();
                                                let kd = n.kind;
                                                let ac = n.is_active;
                                                let ks = n.kinds.clone();
                                                let (active_text, active_cls) = if n.is_active { ("启用", "badge badge-success") } else { ("停用", "badge badge-muted") };
                                                let test_busy_id = test_id.clone();
                                                view! {
                                                    <tr>
                                                        <td><strong>{n.name.clone()}</strong></td>
                                                        <td>{notifier_kind_label(n.kind)}</td>
                                                        <td class="cell-target">{n.target.clone()}</td>
                                                        <td><span class=active_cls>{active_text}</span></td>
                                                        <td>{n.kinds.iter().map(|k| reminder_kind_label(*k)).collect::<Vec<_>>().join("，")}</td>
                                                        <td>
                                                            <div class="table-actions">
                                                                <button type="button" class="btn btn-secondary btn-sm" on:click=move |_| {
                                                                    editing_id.set(Some(edit_id.clone()));
                                                                    name.set(nm.clone());
                                                                    kind.set(if kd == NotifierKind::Email { "email".to_string() } else { "webhook".to_string() });
                                                                    target.set(tg.clone());
                                                                    is_active.set(ac);
                                                                    kw.set(ks.contains(&ReminderKind::Warranty));
                                                                    kr.set(ks.contains(&ReminderKind::Reminder));
                                                                    km.set(ks.contains(&ReminderKind::Maintenance));
                                                                    kl.set(ks.contains(&ReminderKind::LowStock));
                                                                    error.set(None);
                                                                    notice.set(None);
                                                                }>"编辑"</button>
                                                                <button type="button" class="btn btn-secondary btn-sm" disabled=move || testing_id.get().as_deref() == Some(test_busy_id.as_str()) on:click=move |_| {
                                                                    if testing_id.get_untracked().is_some() { return; }
                                                                    let id = test_id.clone();
                                                                    testing_id.set(Some(id.clone()));
                                                                    error.set(None);
                                                                    notice.set(None);
                                                                    spawn_local(async move {
                                                                        match api::test_notifier(&id, "").await {
                                                                            Ok(()) => {
                                                                                testing_id.set(None);
                                                                                set_notice("测试发送成功".to_string());
                                                                            }
                                                                            Err(e) => {
                                                                                testing_id.set(None);
                                                                                set_error(format!("测试发送失败：{}", e.message));
                                                                            }
                                                                        }
                                                                    });
                                                                }>{move || if testing_id.get().is_some() { "发送中…" } else { "测试发送" }}</button>
                                                                <button type="button" class="btn btn-danger-ghost btn-sm" on:click=move |_| {
                                                                    error.set(None);
                                                                    notice.set(None);
                                                                    pending_delete.set(Some((del_id.clone(), nm_del.clone())));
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
                                    <span class="empty-icon" aria-hidden="true">"📨"</span>
                                    <span class="empty-title">"还没有通知器"</span>
                                    <span class="empty-text">"在上方添加邮件或 Webhook 通知器。"</span>
                                </div>
                            }.into_any(),
                            Some(Err(e)) => view! {
                                <div class="notice notice-error" role="alert">
                                    <span>{format!("加载失败：{}", e.message)}</span>
                                    <div class="notice-actions"><button type="button" class="btn btn-secondary btn-sm" on:click=move |_| { list.refetch(); }>"重试"</button></div>
                                </div>
                            }.into_any(),
                            None => view! { <p class="loading-text">"加载中…"</p> }.into_any(),
                        }
                    })}
                </Suspense>
            </section>

            <Show when={move || pending_delete.get().is_some()}>
                <div class="modal-backdrop" role="presentation" on:click=move |_| { if !delete_busy.get() { pending_delete.set(None); } }>
                    <div class="modal" role="alertdialog" aria-modal="true" aria-labelledby="notifier-del-title">
                        <div class="modal-header"><h2 class="modal-title" id="notifier-del-title">"删除通知器"</h2></div>
                        <div class="modal-body">
                            <p>{move || pending_delete.get().map(|(_, n)| format!("确定删除通知器「{}」？删除后将不再接收该通知器的消息。", n)).unwrap_or_default()}</p>
                        </div>
                        <div class="modal-actions">
                            <button type="button" class="btn btn-secondary" disabled=move || delete_busy.get() on:click=move |_| pending_delete.set(None)>"取消"</button>
                            <button type="button" class="btn btn-danger" disabled=move || delete_busy.get() on:click=move |_| {
                                if delete_busy.get_untracked() { return; }
                                let Some((id, _)) = pending_delete.get_untracked() else { return; };
                                delete_busy.set(true);
                                spawn_local(async move {
                                    match api::delete_notifier(&id).await {
                                        Ok(()) => {
                                            delete_busy.set(false);
                                            pending_delete.set(None);
                                            set_notice("删除成功".to_string());
                                            list.refetch();
                                        }
                                        Err(e) => {
                                            delete_busy.set(false);
                                            pending_delete.set(None);
                                            set_error(format!("删除失败：{}", e.message));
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

fn reminder_kind_label(kind: ReminderKind) -> &'static str {
    match kind {
        ReminderKind::Warranty => "保修到期",
        ReminderKind::Reminder => "自定义提醒",
        ReminderKind::Maintenance => "保养计划",
        ReminderKind::LowStock => "库存不足",
    }
}

fn notifier_kind_label(kind: NotifierKind) -> &'static str {
    match kind {
        NotifierKind::Email => "email",
        NotifierKind::Webhook => "webhook",
    }
}
