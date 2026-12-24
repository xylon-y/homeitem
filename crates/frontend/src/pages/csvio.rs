//! CSV 导入导出页面（HomeBox 兼容格式）。

use leptos::ev;
use leptos::prelude::*;
use leptos::task::spawn_local;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;

use crate::api::{self, ImportPreview, ImportResult};

/// 预览行中的字段值转文本（标签数组按逗号拼接）。
fn field_text(v: Option<&serde_json::Value>) -> String {
    match v {
        Some(serde_json::Value::String(s)) => s.clone(),
        Some(serde_json::Value::Array(arr)) => arr
            .iter()
            .filter_map(|x| x.as_str())
            .collect::<Vec<_>>()
            .join(", "),
        Some(serde_json::Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

/// CSV 导出 / 导入。
#[component]
pub fn CsvPage() -> impl IntoView {
    let export_notice = RwSignal::new(None::<String>);
    let export_busy = RwSignal::new(false);
    let file_name = RwSignal::new(String::new());
    let file_bytes = RwSignal::new(Vec::<u8>::new());
    let preview = RwSignal::new(None::<ImportPreview>);
    let result = RwSignal::new(None::<ImportResult>);
    let error = RwSignal::new(None::<String>);
    let preview_busy = RwSignal::new(false);
    let import_busy = RwSignal::new(false);
    let file_reading = RwSignal::new(false);

    let on_export = move |_| {
        if export_busy.get_untracked() {
            return;
        }
        export_notice.set(None);
        error.set(None);
        export_busy.set(true);
        spawn_local(async move {
            export_busy.set(false);
            match api::export_csv().await {
                Ok(()) => export_notice.set(Some("已开始下载，请查看浏览器下载列表。".to_string())),
                Err(e) => error.set(Some(format!("导出失败：{}", e.message))),
            }
        });
    };

    let on_file_change = move |ev: ev::Event| {
        let input = match ev
            .target()
            .and_then(|t| t.dyn_into::<web_sys::HtmlInputElement>().ok())
        {
            Some(i) => i,
            None => return,
        };
        let file = match input.files().and_then(|list| list.get(0)) {
            Some(f) => f,
            None => return,
        };
        let name = file.name();
        preview.set(None);
        result.set(None);
        export_notice.set(None);
        error.set(None);
        file_reading.set(true);
        spawn_local(async move {
            match JsFuture::from(file.array_buffer()).await {
                Ok(buf) => {
                    file_bytes.set(js_sys::Uint8Array::new(&buf).to_vec());
                    file_name.set(name);
                    file_reading.set(false);
                }
                Err(_) => {
                    file_bytes.set(Vec::new());
                    file_name.set(String::new());
                    file_reading.set(false);
                    error.set(Some("读取文件失败，请重新选择文件".to_string()));
                }
            }
        });
    };

    let on_preview = move |_| {
        if preview_busy.get_untracked() || import_busy.get_untracked() || file_reading.get_untracked() {
            return;
        }
        error.set(None);
        preview.set(None);
        let name = file_name.get_untracked();
        let bytes = file_bytes.get_untracked();
        if name.is_empty() || bytes.is_empty() {
            error.set(Some("请先选择 CSV/TSV 文件".to_string()));
            return;
        }
        preview_busy.set(true);
        spawn_local(async move {
            preview_busy.set(false);
            match api::preview_import(&name, bytes).await {
                Ok(p) => preview.set(Some(p)),
                Err(e) => error.set(Some(format!("预览失败：{}", e.message))),
            }
        });
    };

    let on_import = move |_| {
        if import_busy.get_untracked() || preview_busy.get_untracked() || file_reading.get_untracked() {
            return;
        }
        error.set(None);
        result.set(None);
        let name = file_name.get_untracked();
        let bytes = file_bytes.get_untracked();
        if name.is_empty() || bytes.is_empty() {
            error.set(Some("请先选择 CSV/TSV 文件".to_string()));
            return;
        }
        import_busy.set(true);
        spawn_local(async move {
            let res = api::import_csv(&name, bytes).await;
            import_busy.set(false);
            match res {
                Ok(r) => result.set(Some(r)),
                Err(e) => error.set(Some(format!("导入失败：{}", e.message))),
            }
        });
    };

    let any_busy = move || preview_busy.get() || import_busy.get() || file_reading.get();

    view! {
        <div class="page">
            <div class="page-header">
                <div class="page-heading">
                    <h1 class="page-title">"CSV 导入导出"</h1>
                    <p class="page-subtitle">"与 HomeBox 兼容的 CSV 导出与导入，支持预览、去重更新与错误反馈。"</p>
                </div>
            </div>

            <Show when={move || error.get().is_some()}>
                <div class="notice notice-error" role="alert"><span>{error}</span></div>
            </Show>

            <div class="two-col csv-col">
                <section class="card">
                    <div class="card-header">
                        <div>
                            <h2 class="card-title">"导出"</h2>
                            <p class="card-subtitle">"导出所有物品为 CSV。"</p>
                        </div>
                    </div>
                    <div class="card-body-stack">
                        <p class="muted">"导出格式与上游 HomeBox 兼容（HB.* 列），可再导入本系统或 HomeBox。"</p>
                        <div>
                            <button type="button" class="btn btn-primary" disabled=move || export_busy.get() on:click=on_export>
                                {move || if export_busy.get() { "导出中…" } else { "下载 CSV" }}
                            </button>
                        </div>
                        <Show when={move || export_notice.get().is_some()}>
                            <div class="notice notice-success" role="status"><span>{export_notice}</span></div>
                        </Show>
                        <div class="csv-hint">
                            <h3 class="form-section-title">"包含列"</h3>
                            <p class="muted">"importRef（去重标识）、name、quantity、location（位置路径）、tags（分号分隔多个标签）、purchasePrice、purchaseDate、manufacturer、modelNumber、serialNumber、notes，以及实体自定义字段（HB.* 前缀）。"</p>
                        </div>
                    </div>
                </section>

                <section class="card">
                    <div class="card-header">
                        <div>
                            <h2 class="card-title">"导入"</h2>
                            <p class="card-subtitle">"选择文件后可先预览，再确认导入。"</p>
                        </div>
                    </div>
                    <div class="card-body-stack">
                        <p class="muted">"支持 CSV 与 TSV 文件（自动识别分隔符）。使用 HB.import_ref 可去重更新已有物品；HB.location 支持 Home / Office / Desk 嵌套路径；标签列接受 HB.tags / HB.labels / HB.label，分号或逗号分隔；日期列接受 2025-06-15、06/15/2025、2025/06/15 与 RFC3339。"</p>
                        <div class="upload-zone">
                            <label class="field">
                                <span class="field-label">"选择文件（.csv / .tsv）"</span>
                                <input type="file" accept=".csv,.tsv,text/csv" on:change=on_file_change />
                            </label>
                            <Show when={move || file_reading.get()}>
                                <p class="loading-text">"读取文件中…"</p>
                            </Show>
                            <Show when={move || !file_name.get().is_empty()}>
                                <p class="file-chip"><span aria-hidden="true">"📄"</span><span class="mono">{move || file_name.get()}</span><span class="muted">{move || format!("{} 字节", file_bytes.get().len())}</span></p>
                            </Show>
                            <div class="form-actions">
                                <button type="button" class="btn btn-secondary" disabled=move || any_busy() on:click=on_preview>
                                    {move || if preview_busy.get() { "预览中…" } else { "预览" }}
                                </button>
                                <button type="button" class="btn btn-primary" disabled=move || any_busy() on:click=on_import>
                                    {move || if import_busy.get() { "导入中…" } else { "确认导入" }}
                                </button>
                            </div>
                        </div>
                    </div>
                </section>
            </div>

            <section class="card">
                <div class="card-header">
                    <div>
                        <h2 class="card-title">"预览"</h2>
                        <p class="card-subtitle">"最多显示前 50 行。"</p>
                    </div>
                </div>
                {move || match preview.get() {
                    None => view! {
                        <div class="empty-state">
                            <span class="empty-icon" aria-hidden="true">"📋"</span>
                            <span class="empty-title">"尚未预览"</span>
                            <span class="empty-text">"在上方选择文件并点击「预览」后，这里会显示将要导入的行。"</span>
                        </div>
                    }.into_any(),
                    Some(p) => {
                        let rows = p
                            .preview
                            .iter()
                            .take(50)
                            .map(|row| {
                                let name = field_text(row.get("name"));
                                let quantity = field_text(row.get("quantity"));
                                let location = field_text(row.get("location"));
                                let labels = field_text(row.get("labels"));
                                let import_ref = field_text(row.get("importRef"));
                                let price = field_text(row.get("purchasePrice"));
                                view! {
                                    <tr>
                                        <td>{name}</td>
                                        <td class="text-right">{quantity}</td>
                                        <td>{location}</td>
                                        <td>{labels}</td>
                                        <td class="mono">{import_ref}</td>
                                        <td class="text-right price-cell">{if price.is_empty() { "—".to_string() } else { price }}</td>
                                    </tr>
                                }
                            })
                            .collect_view();
                        let shown = p.preview.len().min(50);
                        let total = p.total;
                        let warnings = p.warnings;
                        let empty_preview = rows.clone();
                        view! {
                            <div class="notice notice-info"><span>{format!("共 {total} 行，显示前 {shown} 行")}</span></div>
                            {(!warnings.is_empty()).then(|| view! {
                                <div class="notice notice-warning">
                                    <strong>"警告："</strong>
                                    <ul>{warnings.iter().map(|w| view! { <li>{w.clone()}</li> }).collect_view()}</ul>
                                </div>
                            })}
                            <div class="table-wrap">
                                <table class="table items-table csv-table">
                                    <thead>
                                        <tr>
                                            <th>"名称"</th>
                                            <th class="text-right">"数量"</th>
                                            <th>"位置"</th>
                                            <th>"标签"</th>
                                            <th>"importRef"</th>
                                            <th class="text-right">"购买价格"</th>
                                        </tr>
                                    </thead>
                                    <tbody>{empty_preview}</tbody>
                                </table>
                            </div>
                        }
                        .into_any()
                    }
                }}
            </section>

            <section class="card">
                <div class="card-header">
                    <div>
                        <h2 class="card-title">"导入结果"</h2>
                        <p class="card-subtitle">"最近一次导入的统计与错误详情。"</p>
                    </div>
                </div>
                {move || match result.get() {
                    None => view! {
                        <div class="empty-state">
                            <span class="empty-icon" aria-hidden="true">"📥"</span>
                            <span class="empty-title">"尚未导入"</span>
                            <span class="empty-text">"选择文件并确认导入后，这里会显示新增、更新与跳过的统计。"</span>
                        </div>
                    }.into_any(),
                    Some(r) => {
                        let created = r.created;
                        let updated = r.updated;
                        let skipped = r.skipped;
                        let errors = r.errors;
                        let warnings = r.warnings;
                        view! {
                            <div class="stat-grid import-result-grid">
                                <div class="stat-card"><span class="stat-label">"新增"</span><span class="stat-value">{created}</span></div>
                                <div class="stat-card"><span class="stat-label">"更新"</span><span class="stat-value">{updated}</span></div>
                                <div class="stat-card"><span class="stat-label">"跳过"</span><span class="stat-value">{skipped}</span></div>
                            </div>
                            {(!errors.is_empty()).then(|| view! {
                                <div class="notice notice-error" role="alert">
                                    <strong>"错误："</strong>
                                    <ul>{errors.iter().map(|e| view! { <li>{e.clone()}</li> }).collect_view()}</ul>
                                </div>
                            })}
                            {(!warnings.is_empty()).then(|| view! {
                                <div class="notice notice-warning">
                                    <strong>"警告："</strong>
                                    <ul>{warnings.iter().map(|w| view! { <li>{w.clone()}</li> }).collect_view()}</ul>
                                </div>
                            })}
                        }
                        .into_any()
                    }
                }}
            </section>
        </div>
    }
}
