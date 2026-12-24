//! 设置页：个人信息、组成员与邀请、组设置。

use common::GroupRole;
use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::api;

type Ts = chrono::DateTime<chrono::Utc>;

fn role_label(role: GroupRole) -> &'static str {
    match role {
        GroupRole::Owner => "所有者",
        GroupRole::User => "普通成员",
    }
}

fn fmt_ts(ts: Option<Ts>) -> String {
    ts.map(|t| t.format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_else(|| "—".to_string())
}

#[component]
pub fn SettingsPage() -> impl IntoView {
    // ---- 个人信息 ----
    let user = LocalResource::new(move || api::me());
    let edit_name = RwSignal::new(String::new());
    let edit_email = RwSignal::new(String::new());
    let current_password = RwSignal::new(String::new());
    let new_password = RwSignal::new(String::new());
    let profile_error = RwSignal::new(String::new());
    let profile_notice = RwSignal::new(String::new());
    let profile_ready = RwSignal::new(false);
    let profile_busy = RwSignal::new(false);
    let password_busy = RwSignal::new(false);
    Effect::new(move |_| {
        if !profile_ready.get() {
            if let Some(Ok(u)) = user.get() {
                edit_name.set(u.name.clone());
                edit_email.set(u.email.clone());
                profile_ready.set(true);
            }
        }
    });
    // ---- 组成员与邀请 ----
    let members = LocalResource::new(move || async move { api::members().await });
    let invitations = LocalResource::new(move || async move { api::invitations().await });
    let member_error = RwSignal::new(String::new());
    let member_notice = RwSignal::new(String::new());
    let invite_error = RwSignal::new(String::new());
    let invite_notice = RwSignal::new(String::new());
    let invite_role = RwSignal::new("user".to_string());
    let invite_email = RwSignal::new(String::new());
    let invite_link = RwSignal::new(String::new());
    let invite_busy = RwSignal::new(false);
    let pending_member: RwSignal<Option<(String, String)>> = RwSignal::new(None);
    let pending_invite: RwSignal<Option<String>> = RwSignal::new(None);
    let confirm_busy = RwSignal::new(false);
    // ---- 组设置 ----
    let group = LocalResource::new(move || async move { api::group().await });
    let group_name = RwSignal::new(String::new());
    let group_currency = RwSignal::new(String::new());
    let group_error = RwSignal::new(String::new());
    let group_notice = RwSignal::new(String::new());
    let group_ready = RwSignal::new(false);
    let group_busy = RwSignal::new(false);
    Effect::new(move |_| {
        if !group_ready.get() {
            if let Some(Ok(g)) = group.get() {
                group_name.set(g.name.clone());
                group_currency.set(g.currency.clone());
                group_ready.set(true);
            }
        }
    });

    view! {
        <div class="page">
            <div class="page-header">
                <div class="page-heading">
                    <h1 class="page-title">"设置"</h1>
                    <p class="page-subtitle">"管理个人账号、组成员与邀请，以及组的基础信息。"</p>
                </div>
                <div class="page-actions">
                    <a class="btn btn-secondary" href="/notifiers">"管理通知器"</a>
                </div>
            </div>

            <div class="two-col settings-col">
                <section class="card">
                    <div class="card-header">
                        <div>
                            <h2 class="card-title">"个人信息"</h2>
                            <p class="card-subtitle">"用于登录与展示的账号资料。"</p>
                        </div>
                    </div>
                    <Suspense fallback={|| view! { <p class="loading-text">"加载中…"</p> }}>
                        {move || Suspend::new(async move {
                            match user.get() {
                                Some(Ok(u)) => view! {
                                    <div class="profile-banner">
                                        <span class="profile-avatar" aria-hidden="true">{u.name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_else(|| "U".to_string())}</span>
                                        <div class="profile-meta">
                                            <strong class="member-name">{u.name.clone()}</strong>
                                            <span class="member-email">{u.email.clone()}</span>
                                        </div>
                                        <div class="profile-badges">
                                            <span class="badge badge-primary">{role_label(u.role)}</span>
                                            <span class="badge badge-muted">{u.group_name.clone()}</span>
                                        </div>
                                    </div>
                                }.into_any(),
                                Some(Err(e)) => view! { <div class="notice notice-error" role="alert"><span>{format!("加载失败：{}", e.message)}</span></div> }.into_any(),
                                None => view! { <p class="loading-text">"加载中…"</p> }.into_any(),
                            }
                        })}
                    </Suspense>
                    <form class="form" on:submit=move |ev: leptos::ev::SubmitEvent| {
                        ev.prevent_default();
                        if profile_busy.get_untracked() { return; }
                        let n = edit_name.get_untracked().trim().to_string();
                        let e = edit_email.get_untracked().trim().to_string();
                        if n.is_empty() || e.is_empty() {
                            profile_error.set("姓名和邮箱不能为空".to_string());
                            profile_notice.set(String::new());
                            return;
                        }
                        profile_busy.set(true);
                        profile_error.set(String::new());
                        profile_notice.set(String::new());
                        spawn_local(async move {
                            match api::update_me(Some(&n), Some(&e)).await {
                                Ok(_) => {
                                    profile_busy.set(false);
                                    profile_notice.set("个人信息已保存".to_string());
                                    user.refetch();
                                }
                                Err(err) => {
                                    profile_busy.set(false);
                                    profile_error.set(err.message);
                                }
                            }
                        });
                    }>
                        <div class="form-grid">
                            <label class="field">
                                <span class="field-label">"姓名"</span>
                                <input type="text" bind:value=edit_name required />
                            </label>
                            <label class="field">
                                <span class="field-label">"邮箱"</span>
                                <input type="email" bind:value=edit_email required />
                            </label>
                        </div>
                        <div class="form-actions">
                            <button type="submit" class="btn btn-primary" disabled=move || profile_busy.get()>
                                {move || if profile_busy.get() { "保存中…" } else { "保存个人信息" }}
                            </button>
                        </div>
                    </form>
                    <Show when={move || !profile_error.get().is_empty()}>
                        <div class="notice notice-error" role="alert"><span>{profile_error}</span></div>
                    </Show>
                    <Show when={move || !profile_notice.get().is_empty()}>
                        <div class="notice notice-success" role="status"><span>{profile_notice}</span></div>
                    </Show>

                    <div class="form-section">
                        <h3 class="form-section-title">"修改密码"</h3>
                        <form class="form" on:submit=move |ev: leptos::ev::SubmitEvent| {
                            ev.prevent_default();
                            if password_busy.get_untracked() { return; }
                            let cur = current_password.get_untracked();
                            let new = new_password.get_untracked();
                            if new.chars().count() < 8 {
                                profile_error.set("新密码至少需要 8 位字符".to_string());
                                return;
                            }
                            password_busy.set(true);
                            spawn_local(async move {
                                match api::change_password(&cur, &new).await {
                                    Ok(()) => {
                                        profile_error.set(String::new());
                                        profile_notice.set("密码已修改，请重新登录".to_string());
                                        current_password.set(String::new());
                                        new_password.set(String::new());
                                        api::logout();
                                        if let Some(w) = web_sys::window() {
                                            let _ = w.location().set_href("/login");
                                        }
                                    }
                                    Err(err) => {
                                        password_busy.set(false);
                                        profile_error.set(err.message);
                                        profile_notice.set(String::new());
                                    }
                                }
                            });
                        }>
                            <div class="form-grid">
                                <label class="field">
                                    <span class="field-label">"当前密码"</span>
                                    <input type="password" autocomplete="current-password" bind:value=current_password required />
                                </label>
                                <label class="field">
                                    <span class="field-label">"新密码"</span>
                                    <input type="password" autocomplete="new-password" bind:value=new_password required minlength="8" />
                                    <span class="field-hint">"至少 8 位字符；修改后需重新登录。"</span>
                                </label>
                            </div>
                            <div class="form-actions">
                                <button type="submit" class="btn btn-secondary" disabled=move || password_busy.get()>
                                    {move || if password_busy.get() { "修改中…" } else { "修改密码" }}
                                </button>
                            </div>
                        </form>
                    </div>
                </section>

                <section class="card">
                    <div class="card-header">
                        <div>
                            <h2 class="card-title">"组设置"</h2>
                            <p class="card-subtitle">"组名称与金额显示使用的货币代码。"</p>
                        </div>
                    </div>
                    <Suspense fallback={|| view! { <p class="loading-text">"加载中…"</p> }}>
                        {move || Suspend::new(async move {
                            match group.get() {
                                Some(Ok(g)) => view! {
                                    <dl class="info-list">
                                        <dt>"组名称"</dt><dd>{g.name.clone()}</dd>
                                        <dt>"货币代码"</dt><dd><span class="badge badge-muted mono">{g.currency.clone()}</span></dd>
                                    </dl>
                                }.into_any(),
                                Some(Err(e)) => view! { <div class="notice notice-error" role="alert"><span>{format!("加载失败：{}", e.message)}</span></div> }.into_any(),
                                None => view! { <p class="loading-text">"加载中…"</p> }.into_any(),
                            }
                        })}
                    </Suspense>
                    <form class="form" on:submit=move |ev: leptos::ev::SubmitEvent| {
                        ev.prevent_default();
                        if group_busy.get_untracked() { return; }
                        let n = group_name.get_untracked().trim().to_string();
                        let c = group_currency.get_untracked().trim().to_string();
                        if n.is_empty() || c.is_empty() {
                            group_error.set("组名称和货币代码不能为空".to_string());
                            group_notice.set(String::new());
                            return;
                        }
                        group_busy.set(true);
                        group_error.set(String::new());
                        group_notice.set(String::new());
                        spawn_local(async move {
                            match api::update_group(&n, &c).await {
                                Ok(_) => {
                                    group_busy.set(false);
                                    group_notice.set("组设置已保存".to_string());
                                    group.refetch();
                                }
                                Err(e) => {
                                    group_busy.set(false);
                                    group_error.set(e.message);
                                }
                            }
                        });
                    }>
                        <div class="form-grid">
                            <label class="field">
                                <span class="field-label">"组名称"</span>
                                <input type="text" bind:value=group_name required />
                            </label>
                            <label class="field">
                                <span class="field-label">"货币代码"</span>
                                <input type="text" bind:value=group_currency required />
                            </label>
                        </div>
                        <div class="form-actions">
                            <button type="submit" class="btn btn-primary" disabled=move || group_busy.get()>
                                {move || if group_busy.get() { "保存中…" } else { "保存组设置" }}
                            </button>
                        </div>
                    </form>
                    <Show when={move || !group_error.get().is_empty()}>
                        <div class="notice notice-error" role="alert"><span>{group_error}</span></div>
                    </Show>
                    <Show when={move || !group_notice.get().is_empty()}>
                        <div class="notice notice-success" role="status"><span>{group_notice}</span></div>
                    </Show>
                </section>
            </div>

            <section class="card">
                <div class="card-header">
                    <div>
                        <h2 class="card-title">"组成员"</h2>
                        <p class="card-subtitle">"所有者可调整成员角色或移除成员。"</p>
                    </div>
                </div>
                <Show when={move || !member_error.get().is_empty()}>
                    <div class="notice notice-error" role="alert"><span>{member_error}</span></div>
                </Show>
                <Show when={move || !member_notice.get().is_empty()}>
                    <div class="notice notice-success" role="status"><span>{member_notice}</span></div>
                </Show>
                <Suspense fallback={|| view! { <p class="loading-text">"加载中…"</p> }}>
                    {move || Suspend::new(async move {
                        match members.get() {
                            Some(Ok(items)) if !items.is_empty() => {
                                let owner = matches!(user.get(), Some(Ok(u)) if u.role == GroupRole::Owner);
                                view! {
                                    <div class="table-wrap">
                                        <table class="table items-table members-table">
                                            <thead>
                                                <tr>
                                                    <th>"姓名"</th>
                                                    <th>"邮箱"</th>
                                                    <th>"角色"</th>
                                                    <th>"激活时间"</th>
                                                    <th>"操作"</th>
                                                </tr>
                                            </thead>
                                            <tbody>
                                                {items.into_iter().map(|m| {
                                                    let role_id = m.user_id.clone();
                                                    let remove_id = m.user_id.clone();
                                                    let remove_name = m.name.clone();
                                                    let role = m.role;
                                                    view! {
                                                        <tr>
                                                            <td><strong>{m.name.clone()}</strong></td>
                                                            <td>{m.email.clone()}</td>
                                                            <td><span class="badge badge-muted">{role_label(m.role)}</span></td>
                                                            <td class="nowrap">{fmt_ts(m.activated_on)}</td>
                                                            <td>
                                                                {owner.then(|| view! {
                                                                    <div class="table-actions">
                                                                        <select
                                                                            aria-label="修改成员角色"
                                                                            on:change=move |ev| {
                                                                                let v = event_target_value(&ev);
                                                                                let new_role = if v == "owner" {
                                                                                    GroupRole::Owner
                                                                                } else {
                                                                                    GroupRole::User
                                                                                };
                                                                                let id = role_id.clone();
                                                                                spawn_local(async move {
                                                                                    match api::set_member_role(&id, new_role).await {
                                                                                        Ok(()) => {
                                                                                            member_error.set(String::new());
                                                                                            member_notice.set("成员角色已更新".to_string());
                                                                                            members.refetch();
                                                                                            user.refetch();
                                                                                        }
                                                                                        Err(e) => {
                                                                                            member_error.set(e.message);
                                                                                            member_notice.set(String::new());
                                                                                        }
                                                                                    }
                                                                                });
                                                                            }>
                                                                            <option value="user" prop:selected=move || role == GroupRole::User>"普通成员"</option>
                                                                            <option value="owner" prop:selected=move || role == GroupRole::Owner>"所有者"</option>
                                                                        </select>
                                                                        <button type="button" class="btn btn-danger-ghost btn-sm" on:click=move |_| {
                                                                            member_notice.set(String::new());
                                                                            pending_member.set(Some((remove_id.clone(), remove_name.clone())));
                                                                        }>"移除"</button>
                                                                    </div>
                                                                })}
                                                            </td>
                                                        </tr>
                                                    }
                                                }).collect_view()}
                                            </tbody>
                                        </table>
                                    </div>
                                }.into_any()
                            }
                            Some(Ok(_)) => view! { <p class="muted">"还没有组成员。"</p> }.into_any(),
                            Some(Err(e)) => view! {
                                <div class="notice notice-error" role="alert">
                                    <span>{format!("成员加载失败：{}", e.message)}</span>
                                    <div class="notice-actions"><button type="button" class="btn btn-secondary btn-sm" on:click=move |_| { members.refetch(); }>"重试"</button></div>
                                </div>
                            }.into_any(),
                            None => view! { <p class="loading-text">"加载中…"</p> }.into_any(),
                        }
                    })}
                </Suspense>
            </section>

            <section class="card">
                <div class="card-header">
                    <div>
                        <h2 class="card-title">"邀请"</h2>
                        <p class="card-subtitle">"通过邀请令牌让新成员注册并加入本组。"</p>
                    </div>
                </div>
                <Show when={move || !invite_error.get().is_empty()}>
                    <div class="notice notice-error" role="alert"><span>{invite_error}</span></div>
                </Show>
                <Show when={move || !invite_notice.get().is_empty()}>
                    <div class="notice notice-success" role="status"><span>{invite_notice}</span></div>
                </Show>
                <Suspense fallback={|| view! { <p class="loading-text">"加载中…"</p> }}>
                    {move || Suspend::new(async move {
                        match invitations.get() {
                            Some(Ok(items)) if !items.is_empty() => {
                                let owner = matches!(user.get(), Some(Ok(u)) if u.role == GroupRole::Owner);
                                view! {
                                    <div class="table-wrap">
                                        <table class="table items-table invitations-table">
                                            <thead>
                                                <tr>
                                                    <th>"邀请令牌"</th>
                                                    <th>"角色"</th>
                                                    <th>"邮箱"</th>
                                                    <th>"过期时间"</th>
                                                    <th>"操作"</th>
                                                </tr>
                                            </thead>
                                            <tbody>
                                                {items.into_iter().map(|inv| {
                                                    let delete_id = inv.id.clone();
                                                    let token = inv.token.clone();
                                                    view! {
                                                        <tr>
                                                            <td><div class="token-box"><code class="token-code">{token.clone()}</code></div></td>
                                                            <td><span class="badge badge-muted">{role_label(inv.role)}</span></td>
                                                            <td>{inv.email.clone().unwrap_or_else(|| "—".to_string())}</td>
                                                            <td class="nowrap">{fmt_ts(inv.expires_at)}</td>
                                                            <td>
                                                                {owner.then(|| view! {
                                                                    <div class="table-actions">
                                                                        <button type="button" class="btn btn-danger-ghost btn-sm" on:click=move |_| {
                                                                            invite_notice.set(String::new());
                                                                            pending_invite.set(Some(delete_id.clone()));
                                                                        }>"删除"</button>
                                                                    </div>
                                                                })}
                                                            </td>
                                                        </tr>
                                                    }
                                                }).collect_view()}
                                            </tbody>
                                        </table>
                                    </div>
                                }.into_any()
                            }
                            Some(Ok(_)) => view! { <p class="muted">"还没有邀请。"</p> }.into_any(),
                            Some(Err(e)) => view! {
                                <div class="notice notice-error" role="alert">
                                    <span>{format!("邀请加载失败：{}", e.message)}</span>
                                    <div class="notice-actions"><button type="button" class="btn btn-secondary btn-sm" on:click=move |_| { invitations.refetch(); }>"重试"</button></div>
                                </div>
                            }.into_any(),
                            None => view! { <p class="loading-text">"加载中…"</p> }.into_any(),
                        }
                    })}
                </Suspense>

                <div class="form-section">
                    <h3 class="form-section-title">"新建邀请"</h3>
                    <form class="form" on:submit=move |ev: leptos::ev::SubmitEvent| {
                        ev.prevent_default();
                        if invite_busy.get_untracked() { return; }
                        let role = match invite_role.get_untracked().as_str() {
                            "owner" => GroupRole::Owner,
                            _ => GroupRole::User,
                        };
                        let raw_email = invite_email.get_untracked();
                        let email = if raw_email.trim().is_empty() {
                            None
                        } else {
                            Some(raw_email.trim().to_string())
                        };
                        let origin = web_sys::window()
                            .and_then(|w| w.location().origin().ok())
                            .unwrap_or_default();
                        invite_busy.set(true);
                        invite_error.set(String::new());
                        spawn_local(async move {
                            match api::create_invitation(role, email.as_deref()).await {
                                Ok(inv) => {
                                    invite_busy.set(false);
                                    invite_notice.set("邀请已创建".to_string());
                                    invite_link.set(format!(
                                        "{}/register?token={}",
                                        origin.trim_end_matches('/'),
                                        inv.token
                                    ));
                                    invite_email.set(String::new());
                                    invitations.refetch();
                                }
                                Err(e) => {
                                    invite_busy.set(false);
                                    invite_error.set(e.message);
                                    invite_link.set(String::new());
                                }
                            }
                        });
                    }>
                        <div class="form-grid">
                            <label class="field">
                                <span class="field-label">"角色"</span>
                                <select bind:value=invite_role>
                                    <option value="user">"普通成员"</option>
                                    <option value="owner">"所有者"</option>
                                </select>
                            </label>
                            <label class="field">
                                <span class="field-label">"邮箱（可选）"</span>
                                <input type="email" bind:value=invite_email placeholder="留空则不限邮箱" />
                            </label>
                        </div>
                        <div class="form-actions">
                            <button type="submit" class="btn btn-primary" disabled=move || invite_busy.get()>
                                {move || if invite_busy.get() { "创建中…" } else { "创建邀请" }}
                            </button>
                        </div>
                    </form>
                </div>
                <Show when={move || !invite_link.get().is_empty()}>
                    <div class="invite-result">
                        <label class="field">
                            <span class="field-label">"完整邀请链接（可复制）"</span>
                            <input type="text" class="invite-link" readonly value=move || invite_link.get() on:click=move |ev| { let _ = ev.target(); } />
                        </label>
                    </div>
                </Show>
            </section>

            <Show when={move || pending_member.get().is_some()}>
                <div class="modal-backdrop" role="presentation" on:click=move |_| { if !confirm_busy.get() { pending_member.set(None); } }>
                    <div class="modal" role="alertdialog" aria-modal="true" aria-labelledby="member-del-title">
                        <div class="modal-header"><h2 class="modal-title" id="member-del-title">"移除成员"</h2></div>
                        <div class="modal-body">
                            <p>{move || pending_member.get().map(|(_, n)| format!("确定移除成员「{}」？对方将无法继续访问本组的物品与设置。", n)).unwrap_or_default()}</p>
                        </div>
                        <div class="modal-actions">
                            <button type="button" class="btn btn-secondary" disabled=move || confirm_busy.get() on:click=move |_| pending_member.set(None)>"取消"</button>
                            <button type="button" class="btn btn-danger" disabled=move || confirm_busy.get() on:click=move |_| {
                                if confirm_busy.get_untracked() { return; }
                                let Some((id, _)) = pending_member.get_untracked() else { return; };
                                confirm_busy.set(true);
                                spawn_local(async move {
                                    let result = api::remove_member(&id).await;
                                    confirm_busy.set(false);
                                    pending_member.set(None);
                                    match result {
                                        Ok(()) => {
                                            member_error.set(String::new());
                                            member_notice.set("成员已移除".to_string());
                                            members.refetch();
                                        }
                                        Err(e) => {
                                            member_notice.set(String::new());
                                            member_error.set(format!("移除失败：{}", e.message));
                                        }
                                    }
                                });
                            }>{move || if confirm_busy.get() { "移除中…" } else { "确认移除" }}</button>
                        </div>
                    </div>
                </div>
            </Show>

            <Show when={move || pending_invite.get().is_some()}>
                <div class="modal-backdrop" role="presentation" on:click=move |_| { if !confirm_busy.get() { pending_invite.set(None); } }>
                    <div class="modal" role="alertdialog" aria-modal="true" aria-labelledby="invite-del-title">
                        <div class="modal-header"><h2 class="modal-title" id="invite-del-title">"删除邀请"</h2></div>
                        <div class="modal-body">
                            <p>"确定删除该邀请？对应邀请链接将立即失效，无法再用于注册。"</p>
                        </div>
                        <div class="modal-actions">
                            <button type="button" class="btn btn-secondary" disabled=move || confirm_busy.get() on:click=move |_| pending_invite.set(None)>"取消"</button>
                            <button type="button" class="btn btn-danger" disabled=move || confirm_busy.get() on:click=move |_| {
                                if confirm_busy.get_untracked() { return; }
                                let Some(id) = pending_invite.get_untracked() else { return; };
                                confirm_busy.set(true);
                                spawn_local(async move {
                                    let result = api::delete_invitation(&id).await;
                                    confirm_busy.set(false);
                                    pending_invite.set(None);
                                    match result {
                                        Ok(()) => {
                                            invite_error.set(String::new());
                                            invite_notice.set("邀请已删除".to_string());
                                            invitations.refetch();
                                        }
                                        Err(e) => {
                                            invite_notice.set(String::new());
                                            invite_error.set(format!("删除失败：{}", e.message));
                                        }
                                    }
                                });
                            }>{move || if confirm_busy.get() { "删除中…" } else { "确认删除" }}</button>
                        </div>
                    </div>
                </div>
            </Show>
        </div>
    }
}
