//! 标签与类型管理页面。

use leptos::ev;
use leptos::prelude::*;
use leptos::task::spawn_local;

use common::dto::{
    EntityTypeCreate, EntityTypeOut, EntityTypeUpdate, TagCreate, TagSummary, TagUpdate,
};

use crate::api;

/// 标签行的编辑 / 删除回调，经 context 传给递归渲染函数。
#[derive(Clone, Copy)]
struct TagCallbacks {
    edit: Callback<TagSummary, ()>,
    delete: Callback<String, ()>,
}

/// 递归渲染标签树的一行：缩进 + 标签信息 + 编辑/删除按钮。
fn render_tag(tag: &common::dto::TagOut, level: usize) -> AnyView {
    let summary = tag.summary.clone();
    let name = summary.name.clone();
    let name_for_confirm = summary.name.clone();
    let description = summary.description.clone();
    let icon = summary.icon.clone();
    let color = format!("background-color: {}", summary.color);
    let count = summary.item_count.unwrap_or(0);
    let indent = format!("margin-left: {}px", level * 20);
    let id = summary.id.clone();
    let children = tag.children.clone();
    let cb = expect_context::<TagCallbacks>();

    view! {
        <div class="tag-row" style=indent>
            <span class="tag-dot" style=color aria-hidden="true"></span>
            <div class="tag-row-main">
                <span class="tag-row-name">{name}</span>
                {(!description.is_empty()).then(|| view! { <span class="tag-row-desc">{description}</span> })}
                {(!icon.is_empty()).then(|| view! { <span class="badge badge-muted">{format!("图标 {}", icon)}</span> })}
            </div>
            <span class="tree-count">{format!("{} 件物品", count)}</span>
            <div class="node-actions">
                <button type="button" class="btn btn-secondary btn-sm" on:click=move |_| cb.edit.run(summary.clone())>"编辑"</button>
                <button type="button" class="btn btn-danger-ghost btn-sm" on:click=move |_| {
                    let msg = format!("确定删除标签「{}」？", name_for_confirm);
                    let confirmed = web_sys::window().and_then(|w| w.confirm_with_message(&msg).ok()).unwrap_or(false);
                    if confirmed {
                        cb.delete.run(id.clone());
                    }
                }>"删除"</button>
            </div>
        </div>
        {children.iter().map(|child| render_tag(child, level + 1)).collect_view()}
    }
    .into_any()
}

/// 标签管理页：树形展示 + 新建/编辑表单。
#[component]
pub fn TagsPage() -> impl IntoView {
    let tree_resource = LocalResource::new(move || api::tags_tree());
    let flat_resource = LocalResource::new(move || api::tags());

    let name = RwSignal::new(String::new());
    let description = RwSignal::new(String::new());
    let color = RwSignal::new("#3b82f6".to_string());
    let icon = RwSignal::new(String::new());
    let parent_id = RwSignal::new(String::new());
    let editing_id = RwSignal::new(Option::<String>::None);
    let error = RwSignal::new(String::new());
    let notice = RwSignal::new(String::new());
    let busy = RwSignal::new(false);

    let reset: Callback<(), ()> = Callback::new(move |_| {
        name.set(String::new());
        description.set(String::new());
        color.set("#3b82f6".to_string());
        icon.set(String::new());
        parent_id.set(String::new());
        editing_id.set(None);
        error.set(String::new());
    });

    let edit_tag: Callback<TagSummary, ()> = Callback::new(move |tag: TagSummary| {
        name.set(tag.name);
        description.set(tag.description);
        color.set(if tag.color.is_empty() {
            "#3b82f6".to_string()
        } else {
            tag.color
        });
        icon.set(tag.icon);
        parent_id.set(tag.parent_id.unwrap_or_default());
        editing_id.set(Some(tag.id));
        error.set(String::new());
        notice.set(String::new());
    });

    let delete_tag = Callback::new(move |id: String| {
        error.set(String::new());
        notice.set(String::new());
        spawn_local(async move {
            match api::delete_tag(&id).await {
                Ok(()) => {
                    notice.set("标签已删除".to_string());
                    tree_resource.refetch();
                    flat_resource.refetch();
                }
                Err(e) => error.set(e.message),
            }
        });
    });
    provide_context(TagCallbacks {
        edit: edit_tag,
        delete: delete_tag,
    });

    let submit = move |ev: ev::SubmitEvent| {
        ev.prevent_default();
        if busy.get_untracked() {
            return;
        }
        let n = name.get_untracked().trim().to_string();
        if n.is_empty() {
            error.set("名称不能为空".to_string());
            return;
        }
        let d = description.get_untracked();
        let c = color.get_untracked();
        let i = icon.get_untracked();
        let p = parent_id.get_untracked();
        let parent = if p.is_empty() { None } else { Some(p) };
        let id = editing_id.get_untracked();
        error.set(String::new());
        notice.set(String::new());
        busy.set(true);

        spawn_local(async move {
            let result = match id {
                Some(id) => api::update_tag(
                    &id,
                    &TagUpdate {
                        name: n,
                        description: d,
                        color: c,
                        icon: i,
                        parent_id: parent,
                    },
                )
                .await
                .map(|_| ()),
                None => api::create_tag(&TagCreate {
                    name: n,
                    description: d,
                    color: c,
                    icon: i,
                    parent_id: parent,
                })
                .await
                .map(|_| ()),
            };
            busy.set(false);
            match result {
                Ok(()) => {
                    reset.run(());
                    notice.set("标签已保存".to_string());
                    tree_resource.refetch();
                    flat_resource.refetch();
                }
                Err(e) => error.set(e.message),
            }
        });
    };

    view! {
        <div class="page">
            <div class="page-header">
                <div class="page-heading">
                    <h1 class="page-title">"标签管理"</h1>
                    <p class="page-subtitle">"用标签跨位置整理物品，支持父子层级。"</p>
                </div>
                <div class="page-actions">
                    <a class="btn btn-secondary" href="/types">"类型管理"</a>
                </div>
            </div>
            <Show when={move || !notice.get().is_empty()}>
                <div class="notice notice-success" role="status"><span>{notice}</span></div>
            </Show>
            <section class="card">
                <div class="card-header">
                    <h2 class="card-title">{move || if editing_id.get().is_some() { "编辑标签" } else { "新建标签" }}</h2>
                </div>
                <form class="form" on:submit=submit>
                    <div class="form-grid">
                        <label class="field">
                            <span class="field-label">"名称" <span class="field-required">"*"</span></span>
                            <input type="text" required bind:value=name placeholder="例如：电子设备" />
                        </label>
                        <label class="field">
                            <span class="field-label">"描述"</span>
                            <input type="text" bind:value=description placeholder="可选说明" />
                        </label>
                        <label class="field">
                            <span class="field-label">"颜色"</span>
                            <div class="color-field">
                                <input type="color" bind:value=color />
                                <span class="mono">{color}</span>
                            </div>
                        </label>
                        <label class="field">
                            <span class="field-label">"图标"</span>
                            <input type="text" bind:value=icon placeholder="可选，如 emoji 或图标名" />
                        </label>
                        <label class="field">
                            <span class="field-label">"上级标签"</span>
                            <Suspense fallback=|| view! { <select disabled><option>"加载中…"</option></select> }>
                                {move || Suspend::new(async move {
                                    let options = match flat_resource.get() {
                                        Some(Ok(list)) => list,
                                        _ => Vec::new(),
                                    };
                                    view! {
                                        <select bind:value=parent_id>
                                            <option value="">"无上级"</option>
                                            {options.into_iter().map(|t| view! {
                                                <option value=t.id.clone()>{t.name}</option>
                                            }).collect_view()}
                                        </select>
                                    }
                                })}
                            </Suspense>
                        </label>
                    </div>
                    <Show when={move || !error.get().is_empty()}>
                        <div class="notice notice-error" role="alert"><span>{error}</span></div>
                    </Show>
                    <div class="form-actions">
                        <button type="submit" class="btn btn-primary" disabled={move || busy.get()}>
                            {move || if busy.get() { "保存中…" } else { "保存" }}
                        </button>
                        <button type="button" class="btn btn-secondary" on:click=move |_| reset.run(())>"取消"</button>
                    </div>
                </form>
            </section>

            <section class="card">
                <div class="card-header">
                    <div>
                        <h2 class="card-title">"标签列表"</h2>
                        <p class="card-subtitle">"按父子层级展示，后附关联物品数。"</p>
                    </div>
                </div>
                <Suspense fallback=|| view! { <p class="loading-text">"加载中…"</p> }>
                    {move || Suspend::new(async move {
                        match tree_resource.get() {
                            Some(Ok(tags)) if !tags.is_empty() => view! {
                                <div class="tag-tree">
                                    {tags.iter().map(|t| render_tag(t, 0)).collect_view()}
                                </div>
                            }.into_any(),
                            Some(Ok(_)) => view! {
                                <div class="empty-state">
                                    <span class="empty-icon" aria-hidden="true">"🏷️"</span>
                                    <span class="empty-title">"还没有标签"</span>
                                    <span class="empty-text">"在上方新建第一个标签，用于给物品归类。"</span>
                                </div>
                            }.into_any(),
                            Some(Err(e)) => view! { <div class="notice notice-error" role="alert"><span>{format!("加载失败：{}", e.message)}</span></div> }.into_any(),
                            None => view! { <p class="loading-text">"加载中…"</p> }.into_any(),
                        }
                    })}
                </Suspense>
            </section>
        </div>
    }
}

/// 物品类型管理页：表格展示 + 新建/编辑表单。
#[component]
pub fn TypesPage() -> impl IntoView {
    let types_resource = LocalResource::new(move || api::entity_types());

    let name = RwSignal::new(String::new());
    let description = RwSignal::new(String::new());
    let icon = RwSignal::new(String::new());
    let is_location = RwSignal::new(false);
    let editing_id = RwSignal::new(Option::<String>::None);
    let error = RwSignal::new(String::new());
    let notice = RwSignal::new(String::new());
    let busy = RwSignal::new(false);

    let reset: Callback<(), ()> = Callback::new(move |_| {
        name.set(String::new());
        description.set(String::new());
        icon.set(String::new());
        is_location.set(false);
        editing_id.set(None);
        error.set(String::new());
    });

    let edit_type: Callback<EntityTypeOut, ()> = Callback::new(move |t: EntityTypeOut| {
        name.set(t.name);
        description.set(t.description);
        icon.set(t.icon);
        is_location.set(t.is_location);
        editing_id.set(Some(t.id));
        error.set(String::new());
        notice.set(String::new());
    });

    let delete_type = Callback::new(move |id: String| {
        error.set(String::new());
        notice.set(String::new());
        spawn_local(async move {
            match api::delete_type(&id).await {
                Ok(()) => {
                    notice.set("类型已删除".to_string());
                    types_resource.refetch();
                }
                Err(e) => error.set(e.message),
            }
        });
    });

    let submit = move |ev: ev::SubmitEvent| {
        ev.prevent_default();
        if busy.get_untracked() {
            return;
        }
        let n = name.get_untracked().trim().to_string();
        if n.is_empty() {
            error.set("名称不能为空".to_string());
            return;
        }
        let d = description.get_untracked();
        let i = icon.get_untracked();
        let loc = is_location.get_untracked();
        let id = editing_id.get_untracked();
        error.set(String::new());
        notice.set(String::new());
        busy.set(true);

        spawn_local(async move {
            let result = match id {
                Some(id) => api::update_type(
                    &id,
                    &EntityTypeUpdate {
                        name: n,
                        description: d,
                        icon: i,
                        is_location: loc,
                    },
                )
                .await
                .map(|_| ()),
                None => api::create_type(&EntityTypeCreate {
                    name: n,
                    description: d,
                    icon: i,
                    is_location: loc,
                })
                .await
                .map(|_| ()),
            };
            busy.set(false);
            match result {
                Ok(()) => {
                    reset.run(());
                    notice.set("类型已保存".to_string());
                    types_resource.refetch();
                }
                Err(e) => error.set(e.message),
            }
        });
    };

    view! {
        <div class="page">
            <div class="page-header">
                <div class="page-heading">
                    <h1 class="page-title">"物品类型管理"</h1>
                    <p class="page-subtitle">"区分物品类型与位置类型，位置管理只列出位置类型。"</p>
                </div>
                <div class="page-actions">
                    <a class="btn btn-secondary" href="/locations">"位置管理"</a>
                    <a class="btn btn-secondary" href="/tags">"标签管理"</a>
                </div>
            </div>
            <Show when={move || !notice.get().is_empty()}>
                <div class="notice notice-success" role="status"><span>{notice}</span></div>
            </Show>
            <section class="card">
                <div class="card-header">
                    <h2 class="card-title">{move || if editing_id.get().is_some() { "编辑类型" } else { "新建类型" }}</h2>
                </div>
                <form class="form" on:submit=submit>
                    <div class="form-grid">
                        <label class="field">
                            <span class="field-label">"名称" <span class="field-required">"*"</span></span>
                            <input type="text" required bind:value=name placeholder="例如：电子产品" />
                        </label>
                        <label class="field">
                            <span class="field-label">"描述"</span>
                            <input type="text" bind:value=description />
                        </label>
                        <label class="field">
                            <span class="field-label">"图标"</span>
                            <input type="text" bind:value=icon placeholder="可选，如 emoji 或图标名" />
                        </label>
                        <label class="field field-full">
                            <span class="field-label">"类别"</span>
                            <span class="checkbox-row">
                                <input type="checkbox" bind:checked=is_location />
                                <span>"位置类型（取消勾选则为物品类型）"</span>
                            </span>
                        </label>
                    </div>
                    <Show when={move || !error.get().is_empty()}>
                        <div class="notice notice-error" role="alert"><span>{error}</span></div>
                    </Show>
                    <div class="form-actions">
                        <button type="submit" class="btn btn-primary" disabled={move || busy.get()}>
                            {move || if busy.get() { "保存中…" } else { "保存" }}
                        </button>
                        <button type="button" class="btn btn-secondary" on:click=move |_| reset.run(())>"取消"</button>
                    </div>
                </form>
            </section>

            <section class="card">
                <div class="card-header">
                    <h2 class="card-title">"类型列表"</h2>
                </div>
                <Suspense fallback=|| view! { <p class="loading-text">"加载中…"</p> }>
                    {move || Suspend::new(async move {
                        match types_resource.get() {
                            Some(Ok(types)) if !types.is_empty() => view! {
                                <div class="table-wrap">
                                    <table class="table types-table">
                                        <thead>
                                            <tr>
                                                <th>"名称"</th>
                                                <th>"描述"</th>
                                                <th>"图标"</th>
                                                <th>"类别"</th>
                                                <th>"操作"</th>
                                            </tr>
                                        </thead>
                                        <tbody>
                                            {types.into_iter().map(|t| {
                                                let edit = t.clone();
                                                let kind_badge = if t.is_location { "badge badge-info" } else { "badge badge-muted" };
                                                let kind = if t.is_location { "位置类型" } else { "物品类型" };
                                                let delete_id = t.id.clone();
                                                view! {
                                                    <tr>
                                                        <td><strong>{t.name}</strong></td>
                                                        <td>{if t.description.is_empty() { "—".to_string() } else { t.description }}</td>
                                                        <td>{if t.icon.is_empty() { "—".to_string() } else { t.icon }}</td>
                                                        <td><span class=kind_badge>{kind}</span></td>
                                                        <td>
                                                            <div class="table-actions">
                                                                <button type="button" class="btn btn-secondary btn-sm" on:click=move |_| edit_type.run(edit.clone())>"编辑"</button>
                                                                <button type="button" class="btn btn-danger-ghost btn-sm" on:click=move |_| {
                                                                    let msg = "确定删除该类型？仍有物品使用的类型无法删除。";
                                                                    let confirmed = web_sys::window().and_then(|w| w.confirm_with_message(msg).ok()).unwrap_or(false);
                                                                    if confirmed {
                                                                        delete_type.run(delete_id.clone());
                                                                    }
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
                                    <span class="empty-icon" aria-hidden="true">"🗂️"</span>
                                    <span class="empty-title">"还没有类型"</span>
                                    <span class="empty-text">"新建物品类型或位置类型后即可创建物品与位置。"</span>
                                </div>
                            }.into_any(),
                            Some(Err(e)) => view! { <div class="notice notice-error" role="alert"><span>{format!("加载失败：{}", e.message)}</span></div> }.into_any(),
                            None => view! { <p class="loading-text">"加载中…"</p> }.into_any(),
                        }
                    })}
                </Suspense>
            </section>
        </div>
    }
}
