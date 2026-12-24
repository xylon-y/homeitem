//! 首次运行初始化页。

use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::api;

/// 创建管理员账号 + 默认组。
#[component]
pub fn SetupPage() -> impl IntoView {
    let name = RwSignal::new(String::new());
    let email = RwSignal::new(String::new());
    let password = RwSignal::new(String::new());
    let error = RwSignal::new(String::new());
    let busy = RwSignal::new(false);

    let on_submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        busy.set(true);
        error.set(String::new());
        let (n, e, p) = (name.get_untracked(), email.get_untracked(), password.get_untracked());
        spawn_local(async move {
            match api::setup(&n, &e, &p).await {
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
                <h1 class="auth-title">"初始化 homeitem"</h1>
                <p class="auth-subtitle">"创建第一个管理员账号，开始管理你的物品。"</p>
                <form class="form" on:submit=on_submit>
                    <label class="field">
                        <span class="field-label">"昵称"</span>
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
                    <Show when={move || !error.get().is_empty()}>
                        <div class="notice notice-error" role="alert"><span>{error}</span></div>
                    </Show>
                    <div class="form-actions">
                        <button type="submit" class="btn btn-primary" disabled={move || busy.get()}>
                            {move || if busy.get() { "创建中…" } else { "创建并进入" }}
                        </button>
                    </div>
                </form>
                <div class="auth-footer">
                    <span class="muted">"已有账号？"</span>
                    <a href="/">"前往登录"</a>
                </div>
            </div>
        </div>
    }
}
