//! 仪表盘：统计卡片 + 位置/标签汇总 + 采购时间线。

use leptos::prelude::*;

use crate::api;
use crate::pages::locations::loc_icon;

/// 仪表盘首页。
#[component]
pub fn DashboardPage() -> impl IntoView {
    let stats = LocalResource::new(move || async move { api::statistics().await });
    let tree = LocalResource::new(move || async move { api::locations_tree().await });
    let by_location = LocalResource::new(move || async move { api::stats_by_location().await });
    let by_tag = LocalResource::new(move || async move { api::stats_by_tag().await });
    let timeline = LocalResource::new(move || async move { api::stats_value_over_time().await });

    view! {
        <div class="page">
            <div class="page-header">
                <div class="page-heading">
                    <h1 class="page-title">"仪表盘"</h1>
                    <p class="page-subtitle">"库存、资产与位置的整体概览"</p>
                </div>
                <div class="page-actions">
                    <a class="btn btn-secondary" href="/locations">"管理位置"</a>
                    <a class="btn btn-primary" href="/items/new">"新建物品"</a>
                </div>
            </div>
            <Suspense fallback={|| view! { <p class="loading-text">"加载统计数据…"</p> }}>
                {move || Suspend::new(async move {
                    match stats.get() {
                        Some(Ok(s)) => view! {
                            <div class="stat-grid">
                                <a class="stat-card stat-link" href="/items">
                                    <span class="stat-icon" aria-hidden="true">"📦"</span>
                                    <span class="stat-label">"物品总数"</span>
                                    <span class="stat-value">{s.total_items}</span>
                                    <span class="stat-hint">{format!("含 {} 件归档", s.total_archived)}</span>
                                </a>
                                <a class="stat-card stat-link" href="/items">
                                    <span class="stat-icon" aria-hidden="true">"💰"</span>
                                    <span class="stat-label">"资产总值"</span>
                                    <span class="stat-value">{format!("¥{:.2}", s.total_value)}</span>
                                    <span class="stat-hint">"采购价格合计"</span>
                                </a>
                                <a class="stat-card stat-link" href="/locations">
                                    <span class="stat-icon" aria-hidden="true">"📍"</span>
                                    <span class="stat-label">"位置数"</span>
                                    <span class="stat-value">{s.total_locations}</span>
                                    <span class="stat-hint">"含子位置"</span>
                                </a>
                                <a class="stat-card stat-link" href="/items?low_stock=true">
                                    <span class="stat-icon" aria-hidden="true">"⚠️"</span>
                                    <span class="stat-label">"库存不足"</span>
                                    <span class="stat-value">{s.total_low_stock}</span>
                                    <span class="stat-hint">"低于最低库存"</span>
                                </a>
                                <div class="stat-card">
                                    <span class="stat-icon" aria-hidden="true">"🛡️"</span>
                                    <span class="stat-label">"保修中"</span>
                                    <span class="stat-value">{s.total_with_warranty}</span>
                                    <span class="stat-hint">"仍在保修期内"</span>
                                </div>
                                <a class="stat-card stat-link" href="/tags">
                                    <span class="stat-icon" aria-hidden="true">"🏷️"</span>
                                    <span class="stat-label">"标签数"</span>
                                    <span class="stat-value">{s.total_tags}</span>
                                    <span class="stat-hint">"用于分类整理"</span>
                                </a>
                            </div>
                        }.into_any(),
                        Some(Err(e)) => view! { <div class="notice notice-error"><span>{format!("统计加载失败：{}", e.message)}</span></div> }.into_any(),
                        None => view! { <p class="loading-text">"加载统计数据…"</p> }.into_any(),
                    }
                })}
            </Suspense>

            <div class="two-col">
                <section class="card">
                    <div class="card-header">
                        <div>
                            <h2 class="card-title">"位置概览"</h2>
                            <p class="card-subtitle">"点击位置查看其中的物品"</p>
                        </div>
                        <a class="btn btn-ghost btn-sm" href="/locations">"查看全部"</a>
                    </div>
                    <Suspense fallback={|| view! { <p class="loading-text">"加载中…"</p> }}>
                        {move || Suspend::new(async move {
                            match tree.get() {
                                Some(Ok(items)) if !items.is_empty() => view! {
                                    <ul class="tree-list">{items.into_iter().map(|t| render_tree(&t)).collect_view()}</ul>
                                }.into_any(),
                                Some(Err(e)) => view! { <div class="notice notice-error"><span>{format!("位置加载失败：{}", e.message)}</span></div> }.into_any(),
                                _ => view! {
                                    <div class="empty-state">
                                        <span class="empty-icon" aria-hidden="true">"📍"</span>
                                        <span class="empty-title">"还没有位置"</span>
                                        <span class="empty-text">"创建位置后可以按房间、柜子分层管理物品。"</span>
                                        <a class="btn btn-primary btn-sm" href="/locations">"前往位置管理"</a>
                                    </div>
                                }.into_any(),
                            }
                        })}
                    </Suspense>
                </section>

                <section class="card">
                    <div class="card-header">
                        <div>
                            <h2 class="card-title">"采购时间线"</h2>
                            <p class="card-subtitle">"按时间统计的采购金额"</p>
                        </div>
                    </div>
                    <Suspense fallback={|| view! { <p class="loading-text">"加载中…"</p> }}>
                        {move || Suspend::new(async move {
                            match timeline.get() {
                                Some(Ok(entries)) if !entries.is_empty() => {
                                    let max = entries.iter().map(|e| e.value.abs()).fold(0.0f64, f64::max).max(1.0);
                                    view! {
                                        <div class="bar-list">
                                            {entries.into_iter().map(|e| {
                                                let pct = (e.value.abs() / max * 100.0).max(2.0);
                                                view! {
                                                    <div class="bar-item">
                                                        <div class="bar-head">
                                                            <span class="timeline-date">{e.name}</span>
                                                            <span class="stat-label">{format!("¥{:.2}", e.value)}</span>
                                                        </div>
                                                        <div class="bar-track"><div class="bar-fill" style={format!("width: {pct:.1}%")}></div></div>
                                                    </div>
                                                }
                                            }).collect_view()}
                                        </div>
                                    }.into_any()
                                }
                                Some(Err(e)) => view! { <div class="notice notice-error"><span>{format!("时间线加载失败：{}", e.message)}</span></div> }.into_any(),
                                _ => view! { <p class="muted">"暂无采购记录"</p> }.into_any(),
                            }
                        })}
                    </Suspense>
                </section>
            </div>

            <div class="two-col">
                <section class="card">
                    <div class="card-header">
                        <div>
                            <h2 class="card-title">"按位置汇总"</h2>
                            <p class="card-subtitle">"各位置物品数量与总值"</p>
                        </div>
                        <a class="btn btn-ghost btn-sm" href="/locations">"位置管理"</a>
                    </div>
                    <Suspense fallback={|| view! { <p class="loading-text">"加载中…"</p> }}>
                        {move || Suspend::new(async move {
                            match by_location.get() {
                                Some(Ok(rows)) if !rows.is_empty() => view! {
                                    <div class="table-wrap">
                                        <table class="table table-compact">
                                            <thead><tr><th>"位置"</th><th class="text-right">"数量"</th><th class="text-right">"总值"</th></tr></thead>
                                            <tbody>
                                                {rows.into_iter().map(|r| {
                                                    let href = format!("/locations/{}", r.id);
                                                    view! {
                                                        <tr>
                                                            <td><a href=href>{r.name}</a></td>
                                                            <td class="text-right">{r.count}</td>
                                                            <td class="text-right price-cell">{format!("¥{:.2}", r.total)}</td>
                                                        </tr>
                                                    }
                                                }).collect_view()}
                                            </tbody>
                                        </table>
                                    </div>
                                }.into_any(),
                                Some(Err(e)) => view! { <div class="notice notice-error"><span>{format!("汇总加载失败：{}", e.message)}</span></div> }.into_any(),
                                _ => view! { <p class="muted">"暂无数据"</p> }.into_any(),
                            }
                        })}
                    </Suspense>
                </section>

                <section class="card">
                    <div class="card-header">
                        <div>
                            <h2 class="card-title">"按标签汇总"</h2>
                            <p class="card-subtitle">"各标签物品数量与总值"</p>
                        </div>
                        <a class="btn btn-ghost btn-sm" href="/tags">"标签管理"</a>
                    </div>
                    <Suspense fallback={|| view! { <p class="loading-text">"加载中…"</p> }}>
                        {move || Suspend::new(async move {
                            match by_tag.get() {
                                Some(Ok(rows)) if !rows.is_empty() => view! {
                                    <div class="table-wrap">
                                        <table class="table table-compact">
                                            <thead><tr><th>"标签"</th><th class="text-right">"数量"</th><th class="text-right">"总值"</th></tr></thead>
                                            <tbody>
                                                {rows.into_iter().map(|r| view! {
                                                    <tr><td>{r.name}</td><td class="text-right">{r.count}</td><td class="text-right price-cell">{format!("¥{:.2}", r.total)}</td></tr>
                                                }).collect_view()}
                                            </tbody>
                                        </table>
                                    </div>
                                }.into_any(),
                                Some(Err(e)) => view! { <div class="notice notice-error"><span>{format!("汇总加载失败：{}", e.message)}</span></div> }.into_any(),
                                _ => view! { <p class="muted">"暂无数据"</p> }.into_any(),
                            }
                        })}
                    </Suspense>
                </section>
            </div>
        </div>
    }
}

/// 递归渲染位置树节点（点击跳转到位置详情）。
fn render_tree(item: &common::dto::TreeItem) -> AnyView {
    let href = format!("/locations/{}", item.id);
    let kids = item.children.clone();
    view! {
        <li class="tree-node">
            <a class="tree-row tree-link" href=href>
                <span class="tree-icon" aria-hidden="true">{loc_icon(&item.icon)}</span>
                <span class="tree-name">{item.name.clone()}</span>
                <span class="tree-count">{format!("{} 件物品", item.item_count)}</span>
            </a>
            {(!kids.is_empty()).then(|| view! { <ul class="tree-children">{kids.iter().map(render_tree).collect_view()}</ul> })}
        </li>
    }.into_any()
}
