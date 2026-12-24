//! 登录页与注册页。

use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::hooks::use_query_map;

use crate::api;

/// 登录表单。
#[component]
pub fn LoginPage() -> impl IntoView {
    let username = RwSignal::new(String::new());
    let password = RwSignal::new(String::new());
    let stay = RwSignal::new(true);
    let error = RwSignal::new(String::new());
    let busy = RwSignal::new(false);

    let on_submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        busy.set(true);
        error.set(String::new());
        let (u, p, s) = (username.get(), password.get(), stay.get());
        spawn_local(async move {
            match api::login(&u, &p, s).await {
                Ok(_) => {
                    if let Some(w) = web_sys::window() {
                        let _ = w.location().set_href("/");
                    }
                }
                Err(e) => {
                    error.set(e.message);
                    busy.set(false);
                }
            }
        });
    };

    view! {
        <div class="auth-wrap">
            <a class="auth-brand" href="/">
                <span class="brand-mark" aria-hidden="true">"h"</span>
                <span class="auth-brand-name">"homeitem"</span>
            </a>
            <div class="auth-card">
                <h1 class="auth-title">"欢迎回来"</h1>
                <p class="auth-subtitle">"登录 homeitem，继续管理你的物品与资产。"</p>
                <form class="form" on:submit=on_submit>
                    <label class="field">
                        <span class="field-label">"用户名或邮箱"</span>
                        <input type="text" bind:value=username placeholder="用户名或邮箱" autocomplete="username" required />
                    </label>
                    <label class="field">
                        <span class="field-label">"密码"</span>
                        <input type="password" bind:value=password placeholder="输入密码" autocomplete="current-password" required />
                    </label>
                    <label class="checkbox-row">
                        <input type="checkbox" bind:checked=stay />
                        <span>"保持登录 30 天"</span>
                    </label>
                    <Show when={move || !error.get().is_empty()}>
                        <div class="notice notice-error" role="alert"><span>{error}</span></div>
                    </Show>
                    <div class="form-actions">
                        <button type="submit" class="btn btn-primary" disabled={move || busy.get()}>
                            {move || if busy.get() { "登录中…" } else { "登录" }}
                        </button>
                    </div>
                </form>
                <div class="auth-footer">
                    <a href="/register">"使用邀请码注册"</a>
                    <span class="crumb-sep">" · "</span>
                    <a href="/setup">"首次初始化"</a>
                </div>
            </div>
            <p class="auth-hint" style="text-align:center; margin-top:14px">"本地优先的物品管理系统"</p>
        </div>
    }
}

/// 使用邀请令牌注册。
#[component]
pub fn RegisterPage() -> impl IntoView {
    let query = use_query_map();
    let name = RwSignal::new(String::new());
    let email = RwSignal::new(String::new());
    let password = RwSignal::new(String::new());
    let invite_token = RwSignal::new(query.get().get("token").unwrap_or_default());
    let error = RwSignal::new(String::new());
    let busy = RwSignal::new(false);

    let on_submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        if invite_token.get_untracked().trim().is_empty() {
            error.set("请填写邀请令牌".to_string());
            return;
        }
        busy.set(true);
        error.set(String::new());
        let (n, e, p, t) = (
            name.get_untracked(),
            email.get_untracked(),
            password.get_untracked(),
            invite_token.get_untracked(),
        );
        spawn_local(async move {
            match api::register(&n, &e, &p, &t).await {
                Ok(_) => {
                    if let Some(w) = web_sys::window() {
                        let _ = w.location().set_href("/");
                    }
                }
                Err(err) => {
                    error.set(err.message);
                    busy.set(false);
                }
            }
        });
    };

    view! {
        <div class="auth-wrap">
            <a class="auth-brand" href="/">
                <span class="brand-mark" aria-hidden="true">"h"</span>
                <span class="auth-brand-name">"homeitem"</span>
            </a>
            <div class="auth-card">
                <h1 class="auth-title">"注册 homeitem"</h1>
                <p class="auth-subtitle">"需要组所有者提供的邀请令牌。"</p>
                <form class="form" on:submit=on_submit>
                    <label class="field">
                        <span class="field-label">"姓名"</span>
                        <input type="text" bind:value=name autocomplete="name" required />
                    </label>
                    <label class="field">
                        <span class="field-label">"邮箱"</span>
                        <input type="email" bind:value=email autocomplete="email" required />
                    </label>
                    <label class="field">
                        <span class="field-label">"密码"</span>
                        <input type="password" bind:value=password autocomplete="new-password" required minlength="8" />
                        <span class="field-hint">"至少 8 位字符"</span>
                    </label>
                    <label class="field">
                        <span class="field-label">"邀请令牌"</span>
                        <input type="text" class="mono" bind:value=invite_token required />
                    </label>
                    <Show when={move || !error.get().is_empty()}>
                        <div class="notice notice-error" role="alert"><span>{error}</span></div>
                    </Show>
                    <div class="form-actions">
                        <button type="submit" class="btn btn-primary" disabled={move || busy.get()}>
                            {move || if busy.get() { "注册中…" } else { "注册" }}
                        </button>
                    </div>
                </form>
                <div class="auth-footer">
                    <a href="/">"返回登录"</a>
                </div>
            </div>
        </div>
    }
}
