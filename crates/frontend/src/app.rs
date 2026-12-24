//! 根组件：路由表 + 全局布局（侧边栏 / 移动端抽屉导航） + 登录态管理。

use leptos::prelude::*;
use leptos_router::components::{Route, Router, Routes};
use leptos_router::hooks::use_location;
use leptos_router::path;

use crate::pages::{csvio, dashboard, items, login, maintenance, reminders, settings, setup, taxonomy};

/// 全局登录态：任何组件都可读写，401 时置 false 触发重新渲染。
#[derive(Clone, Copy)]
pub struct AuthSignal(pub RwSignal<bool>);

const ICON_DASHBOARD: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="3" width="7" height="7" rx="1.5"/><rect x="14" y="3" width="7" height="7" rx="1.5"/><rect x="3" y="14" width="7" height="7" rx="1.5"/><rect x="14" y="14" width="7" height="7" rx="1.5"/></svg>"#;
const ICON_BOX: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M21 8 12 3 3 8l9 5 9-5Z"/><path d="M3 8v8l9 5 9-5V8"/><path d="M12 13v8"/></svg>"#;
const ICON_PIN: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M12 21s7-6.3 7-11.5A7 7 0 0 0 5 9.5C5 14.7 12 21 12 21Z"/><circle cx="12" cy="9.5" r="2.5"/></svg>"#;
const ICON_TAG: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M20.6 13.4 11.4 22l-8.4-8.4V3h10.6l7 7a2 2 0 0 1 0 3.4Z"/><circle cx="8" cy="8" r="1.2" fill="currentColor" stroke="none"/></svg>"#;
const ICON_LAYERS: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="m12 3 9 5-9 5-9-5 9-5Z"/><path d="m3 12 9 5 9-5"/><path d="m3 16 9 5 9-5"/></svg>"#;
const ICON_BELL: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M18 8a6 6 0 1 0-12 0c0 7-3 8-3 8h18s-3-1-3-8Z"/><path d="M10.3 20a2 2 0 0 0 3.4 0"/></svg>"#;
const ICON_SEND: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="m21 3-9.5 9.5"/><path d="M21 3 14.5 21l-3-8-8-3L21 3Z"/></svg>"#;
const ICON_CSV: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8l-6-6Z"/><path d="M14 2v6h6"/><path d="M8 13h8"/><path d="M8 17h8"/><path d="M8 9h2"/></svg>"#;
const ICON_SETTINGS: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.7 1.7 0 0 0 .34 1.87l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.7 1.7 0 0 0-1.87-.34 1.7 1.7 0 0 0-1 1.55V21a2 2 0 1 1-4 0v-.09A1.7 1.7 0 0 0 9 19.36a1.7 1.7 0 0 0-1.87.34l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06A1.7 1.7 0 0 0 4.64 15a1.7 1.7 0 0 0-1.55-1H3a2 2 0 1 1 0-4h.09A1.7 1.7 0 0 0 4.64 9a1.7 1.7 0 0 0-.34-1.87l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06A1.7 1.7 0 0 0 9 4.64a1.7 1.7 0 0 0 1-1.55V3a2 2 0 1 1 4 0v.09a1.7 1.7 0 0 0 1 1.55 1.7 1.7 0 0 0 1.87-.34l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06A1.7 1.7 0 0 0 19.36 9a1.7 1.7 0 0 0 1.55 1H21a2 2 0 1 1 0 4h-.09a1.7 1.7 0 0 0-1.51 1Z"/></svg>"#;
const ICON_LOGOUT: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4"/><path d="m16 17 5-5-5-5"/><path d="M21 12H9"/></svg>"#;
const ICON_MENU: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"><path d="M4 6h16"/><path d="M4 12h16"/><path d="M4 18h16"/></svg>"#;

struct NavItem {
    href: &'static str,
    label: &'static str,
    icon: &'static str,
}

struct NavGroup {
    title: &'static str,
    items: &'static [NavItem],
}

const NAV_GROUPS: &[NavGroup] = &[
    NavGroup {
        title: "概览",
        items: &[NavItem { href: "/", label: "仪表盘", icon: ICON_DASHBOARD }],
    },
    NavGroup {
        title: "库存",
        items: &[
            NavItem { href: "/items", label: "物品", icon: ICON_BOX },
            NavItem { href: "/locations", label: "位置", icon: ICON_PIN },
            NavItem { href: "/tags", label: "标签", icon: ICON_TAG },
            NavItem { href: "/types", label: "类型", icon: ICON_LAYERS },
        ],
    },
    NavGroup {
        title: "自动化",
        items: &[
            NavItem { href: "/reminders", label: "提醒", icon: ICON_BELL },
            NavItem { href: "/notifiers", label: "通知器", icon: ICON_SEND },
            NavItem { href: "/csv", label: "CSV 导入导出", icon: ICON_CSV },
        ],
    },
    NavGroup {
        title: "系统",
        items: &[NavItem { href: "/settings", label: "设置", icon: ICON_SETTINGS }],
    },
];

/// 当前位置是否属于某个导航入口（子路由如 /items/:id 也高亮所属分组）。
fn is_active(pathname: &str, href: &str) -> bool {
    if href == "/" {
        return pathname == "/";
    }
    if pathname == href || pathname.starts_with(&format!("{href}/")) {
        return true;
    }
    // 保养记录挂在物品上下文里。
    href == "/items" && pathname.starts_with("/maintenance/")
}

/// 未登录时的路由（登录/初始化/注册）。
#[component]
fn GuestRoutes() -> impl IntoView {
    view! {
        <Routes fallback=|| view! { <login::LoginPage /> }>
            <Route path=path!("/setup") view=setup::SetupPage />
            <Route path=path!("/register") view=login::RegisterPage />
            <Route path=path!("/*any") view=login::LoginPage />
        </Routes>
    }
}

/// 登录后的主路由。
#[component]
fn MainRoutes() -> impl IntoView {
    view! {
        <Routes fallback=|| view! {
            <div class="page">
                <div class="empty-state">
                    <span class="empty-icon">"🧭"</span>
                    <span class="empty-title">"页面不存在"</span>
                    <span class="empty-text">"你访问的地址没有对应页面，可能已被移动或删除。"</span>
                    <a class="btn btn-primary" href="/">"返回仪表盘"</a>
                </div>
            </div>
        }>
            <Route path=path!("/") view=dashboard::DashboardPage />
            <Route path=path!("/items") view=items::ItemsPage />
            <Route path=path!("/items/new") view=items::ItemFormPage />
            <Route path=path!("/items/:id") view=items::ItemDetailPage />
            <Route path=path!("/items/:id/edit") view=items::ItemFormPage />
            <Route path=path!("/maintenance/:id") view=maintenance::MaintenancePage />
            <Route path=path!("/locations") view=items::LocationsPage />
            <Route path=path!("/locations/:id") view=items::LocationDetailPage />
            <Route path=path!("/tags") view=taxonomy::TagsPage />
            <Route path=path!("/csv") view=csvio::CsvPage />
            <Route path=path!("/types") view=taxonomy::TypesPage />
            <Route path=path!("/reminders") view=reminders::RemindersPage />
            <Route path=path!("/notifiers") view=reminders::NotifiersPage />
            <Route path=path!("/settings") view=settings::SettingsPage />
        </Routes>
    }
}

/// 登录后的应用外壳：桌面固定侧边栏，移动端抽屉 + 遮罩。
#[component]
fn AppShell(logged_in: RwSignal<bool>) -> impl IntoView {
    let menu_open = RwSignal::new(false);
    let location = use_location();
    let pathname = location.pathname;

    let logout_action = move |_| {
        crate::api::logout();
        logged_in.set(false);
        if let Some(w) = web_sys::window() {
            let _ = w.location().set_href("/login");
        }
    };

    view! {
        <div class="app-shell">
            <aside class="sidebar" class:open=move || menu_open.get() id="app-sidebar" aria-label="侧边导航">
                <div class="sidebar-head">
                    <a class="brand" href="/" on:click=move |_| menu_open.set(false)>
                        <span class="brand-mark" aria-hidden="true">"h"</span>
                        <span class="brand-text">
                            <span class="brand-name">"homeitem"</span>
                            <span class="brand-sub">"物品管理系统"</span>
                        </span>
                    </a>
                    <button type="button" class="sidebar-close" aria-label="关闭导航菜单" on:click=move |_| menu_open.set(false)>"×"</button>
                </div>
                <nav class="nav-groups" aria-label="主导航">
                    {NAV_GROUPS.iter().map(|group| {
                        let title = group.title;
                        view! {
                            <div class="nav-group">
                                <div class="nav-group-title">{title}</div>
                                {group.items.iter().map(|item| {
                                    let href = item.href;
                                    let label = item.label;
                                    let icon = item.icon;
                                    view! {
                                        <a
                                            class="nav-link"
                                            class:active=move || is_active(&pathname.get(), href)
                                            href=href
                                            aria-current=move || if is_active(&pathname.get(), href) { Some("page") } else { None }
                                            on:click=move |_| menu_open.set(false)
                                        >
                                            <span class="nav-icon" aria-hidden="true" inner_html=icon></span>
                                            <span>{label}</span>
                                        </a>
                                    }
                                }).collect_view()}
                            </div>
                        }
                    }).collect_view()}
                </nav>
                <div class="sidebar-footer">
                    <button type="button" class="logout-btn" on:click=logout_action>
                        <span class="btn-icon-svg" aria-hidden="true" inner_html=ICON_LOGOUT></span>
                        "退出登录"
                    </button>
                </div>
            </aside>
            <div class="sidebar-backdrop" class:open=move || menu_open.get() on:click=move |_| menu_open.set(false)></div>
            <div class="app-main">
                <header class="topbar">
                    <button
                        type="button"
                        class="nav-toggle"
                        aria-label="打开导航菜单"
                        aria-controls="app-sidebar"
                        aria-expanded=move || if menu_open.get() { "true" } else { "false" }
                        on:click=move |_| menu_open.update(|v| *v = !*v)
                    >
                        <span class="btn-icon-svg" aria-hidden="true" inner_html=ICON_MENU></span>
                    </button>
                    <a class="mobile-brand" href="/">"homeitem"</a>
                    <div class="topbar-spacer"></div>
                    <div class="topbar-actions">
                        <span class="topbar-hint">"本地物品与资产管理"</span>
                        <a class="btn btn-primary btn-sm" href="/items/new" on:click=move |_| menu_open.set(false)>"＋ 新建物品"</a>
                    </div>
                </header>
                <main class="content">
                    <MainRoutes />
                </main>
            </div>
        </div>
    }
}

/// 应用根：响应式登录态 + 路由分发。
#[component]
pub fn App() -> impl IntoView {
    let logged_in = RwSignal::new(crate::api::token::get().is_some());
    provide_context(AuthSignal(logged_in));

    // 定时轮询：捕获 api 层标记的 401，统一登出并跳转登录页。
    let _tick = set_interval_with_handle(
        move || {
            if crate::api::take_unauthorized() {
                logged_in.set(false);
                if let Some(w) = web_sys::window() {
                    let _ = w.location().set_href("/login");
                }
            }
        },
        std::time::Duration::from_millis(500),
    );

    view! {
        <Router>
            <Show when=move || logged_in.get() fallback=move || view! { <div class="guest-shell"><GuestRoutes /></div> }>
                <AppShell logged_in=logged_in />
            </Show>
        </Router>
    }
}
