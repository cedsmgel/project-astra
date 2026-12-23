use serde::Serialize;
use std::collections::HashMap;
use std::sync::Mutex;
use tauri::{
    webview::{NewWindowResponse, PageLoadEvent},
    AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, PhysicalSize, Rect, State, Url,
    WebviewBuilder, WebviewUrl, Window, WindowEvent,
};

const TOOLBAR_HEIGHT: f64 = 44.0;
const DEFAULT_HOME_URL: &str = "https://www.google.com";
const CHROME_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

const CHILD_SHORTCUT_SCRIPT: &str = r#"
(function () {
  if (window.__astraShortcutsInstalled) return;
  window.__astraShortcutsInstalled = true;

  function trigger(cmd) {
    const prev = document.title;
    document.title = "__ASTRA_CMD__:" + cmd + ":" + Date.now();
    document.title = prev;
  }

  window.addEventListener(
    "keydown",
    function (e) {
      const key = e.key ? e.key.toLowerCase() : "";
      const ctrl = e.ctrlKey && !e.altKey && !e.metaKey;

      if (ctrl && key === "t") {
        e.preventDefault();
        e.stopPropagation();
        trigger("new-tab");
      } else if (ctrl && key === "w") {
        e.preventDefault();
        e.stopPropagation();
        trigger("close-tab");
      } else if (ctrl && key === "l") {
        e.preventDefault();
        e.stopPropagation();
        trigger("focus-address-bar");
      } else if ((ctrl && key === "r") || e.key === "F5") {
        e.preventDefault();
        e.stopPropagation();
        trigger("reload-tab");
      } else if (e.ctrlKey && e.key === "Tab") {
        e.preventDefault();
        e.stopPropagation();
        trigger(e.shiftKey ? "prev-tab" : "next-tab");
      } else if (e.altKey && !e.ctrlKey && e.key === "ArrowLeft") {
        e.preventDefault();
        e.stopPropagation();
        window.history.back();
      } else if (e.altKey && !e.ctrlKey && e.key === "ArrowRight") {
        e.preventDefault();
        e.stopPropagation();
        window.history.forward();
      }
    },
    true
  );
})();
"#;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TabInfo {
    pub id: String,
    pub url: String,
    pub title: String,
}

struct TabRecord {
    id: String,
    url: String,
    title: String,
}

pub struct BrowserState {
    tabs: Mutex<HashMap<String, TabRecord>>,
    tab_order: Mutex<Vec<String>>,
    active_tab_id: Mutex<Option<String>>,
    next_id: Mutex<u64>,
}

impl Default for BrowserState {
    fn default() -> Self {
        Self {
            tabs: Mutex::new(HashMap::new()),
            tab_order: Mutex::new(Vec::new()),
            active_tab_id: Mutex::new(None),
            next_id: Mutex::new(1),
        }
    }
}

fn normalize_url_or_search(raw: &str) -> Result<Url, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Url::parse(DEFAULT_HOME_URL).map_err(|e| e.to_string());
    }

    if let Ok(parsed) = Url::parse(trimmed) {
        if parsed.scheme() == "http" || parsed.scheme() == "https" {
            return Ok(parsed);
        }
    }

    let looks_like_host = !trimmed.contains(' ')
        && (trimmed.contains('.')
            || trimmed.starts_with("localhost")
            || trimmed.starts_with("127.0.0.1"));

    if looks_like_host {
        let candidate = format!("https://{trimmed}");
        if let Ok(parsed) = Url::parse(&candidate) {
            return Ok(parsed);
        }
    }

    let mut search_url =
        Url::parse("https://www.google.com/search").map_err(|e| e.to_string())?;
    search_url.query_pairs_mut().append_pair("q", trimmed);
    Ok(search_url)
}

fn display_title_from_url(url: &Url) -> String {
    url.host_str()
        .map(|h| h.strip_prefix("www.").unwrap_or(h).to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "New Tab".to_string())
}

fn content_bounds_for_size(
    window: &Window,
    physical: PhysicalSize<u32>,
) -> Result<(LogicalPosition<f64>, LogicalSize<f64>), String> {
    let scale = window.scale_factor().map_err(|e| e.to_string())?;
    let logical = physical.to_logical::<f64>(scale);
    let width = logical.width.max(1.0);
    let height = (logical.height - TOOLBAR_HEIGHT).max(1.0);
    Ok((
        LogicalPosition::new(0.0, TOOLBAR_HEIGHT),
        LogicalSize::new(width, height),
    ))
}

fn content_bounds(window: &Window) -> Result<(LogicalPosition<f64>, LogicalSize<f64>), String> {
    let physical = window.inner_size().map_err(|e| e.to_string())?;
    content_bounds_for_size(window, physical)
}

fn resize_active_webview(app: &AppHandle, window: &Window, physical: PhysicalSize<u32>) {
    let state = app.state::<BrowserState>();
    let active_id = match state.active_tab_id.lock() {
        Ok(guard) => guard.clone(),
        Err(_) => return,
    };

    if let Some(tab_id) = active_id {
        if let Some(webview) = app.get_webview(&tab_id) {
            if let Ok((pos, size)) = content_bounds_for_size(window, physical) {
                let _ = webview.set_bounds(Rect {
                    position: pos.into(),
                    size: size.into(),
                });
            }
        }
    }
}

#[tauri::command]
async fn create_tab(
    app: AppHandle,
    state: State<'_, BrowserState>,
    url: Option<String>,
) -> Result<TabInfo, String> {
    let window = app
        .get_window("main")
        .ok_or_else(|| "Main window not found".to_string())?;

    let target_url = normalize_url_or_search(url.as_deref().unwrap_or(DEFAULT_HOME_URL))?;
    let title = display_title_from_url(&target_url);

    let tab_id = {
        let mut next = state.next_id.lock().map_err(|e| e.to_string())?;
        let id = format!("tab-{}", *next);
        *next += 1;
        id
    };

    // Hide currently active webview before showing the new one
    {
        let active = state.active_tab_id.lock().map_err(|e| e.to_string())?;
        if let Some(prev_id) = active.as_ref() {
            if let Some(prev_wv) = app.get_webview(prev_id) {
                let _ = prev_wv.hide();
            }
        }
    }

    let (pos, size) = content_bounds(&window)?;
    let app_for_load = app.clone();
    let app_for_new_window = app.clone();
    let app_for_title = app.clone();
    let load_tab_id = tab_id.clone();
    let title_tab_id = tab_id.clone();

    let builder = WebviewBuilder::new(&tab_id, WebviewUrl::External(target_url.clone()))
        .user_agent(CHROME_USER_AGENT)
        .initialization_script(CHILD_SHORTCUT_SCRIPT)
        .on_new_window(move |url, _features| {
            let _ = app_for_new_window.emit_to("main", "open-url-in-new-tab", url.to_string());
            NewWindowResponse::Deny
        })
        .on_document_title_changed(move |_webview, new_title| {
            if let Some(rest) = new_title.strip_prefix("__ASTRA_CMD__:") {
                let cmd = rest.split(':').next().unwrap_or("");
                if cmd == "focus-address-bar" {
                    if let Some(main_wv) = app_for_title.get_webview("main") {
                        let _ = main_wv.set_focus();
                    }
                }
                let _ = app_for_title.emit_to("main", "shortcut-triggered", cmd);
                return;
            }

            let trimmed = new_title.trim();
            if trimmed.is_empty() {
                return;
            }
            let browser_state = app_for_title.state::<BrowserState>();
            let current_url = if let Ok(mut tabs) = browser_state.tabs.lock() {
                if let Some(record) = tabs.get_mut(&title_tab_id) {
                    record.title = trimmed.to_string();
                    Some(record.url.clone())
                } else {
                    None
                }
            } else {
                None
            };
            if let Some(url) = current_url {
                let _ = app_for_title.emit_to(
                    "main",
                    "tab-updated",
                    TabInfo {
                        id: title_tab_id.clone(),
                        url,
                        title: trimmed.to_string(),
                    },
                );
            }
        })
        .on_page_load(move |webview, payload| {
            if matches!(payload.event(), PageLoadEvent::Finished) {
                let current_url = payload.url().to_string();
                let fallback_title = display_title_from_url(payload.url());
                let browser_state = app_for_load.state::<BrowserState>();
                let resolved_title = if let Ok(mut tabs) = browser_state.tabs.lock() {
                    if let Some(record) = tabs.get_mut(&load_tab_id) {
                        record.url = current_url.clone();
                        if record.title.is_empty() {
                            record.title = fallback_title.clone();
                        }
                        record.title.clone()
                    } else {
                        fallback_title
                    }
                } else {
                    fallback_title
                };
                let _ = app_for_load.emit_to(
                    "main",
                    "tab-updated",
                    TabInfo {
                        id: load_tab_id.clone(),
                        url: current_url,
                        title: resolved_title,
                    },
                );
                let _ = webview.set_focus();
            }
        });

    let child = window
        .add_child(builder, pos, size)
        .map_err(|e| format!("Failed to create child webview: {e}"))?;
    let _ = child.set_bounds(Rect {
        position: pos.into(),
        size: size.into(),
    });
    let _ = child.show();
    let _ = child.set_focus();

    let info = TabInfo {
        id: tab_id.clone(),
        url: target_url.to_string(),
        title: title.clone(),
    };

    {
        let mut tabs = state.tabs.lock().map_err(|e| e.to_string())?;
        tabs.insert(
            tab_id.clone(),
            TabRecord {
                id: tab_id.clone(),
                url: info.url.clone(),
                title,
            },
        );
    }
    {
        let mut order = state.tab_order.lock().map_err(|e| e.to_string())?;
        order.push(tab_id.clone());
    }
    {
        let mut active = state.active_tab_id.lock().map_err(|e| e.to_string())?;
        *active = Some(tab_id);
    }

    Ok(info)
}

#[tauri::command]
async fn switch_tab(
    app: AppHandle,
    state: State<'_, BrowserState>,
    tab_id: String,
) -> Result<TabInfo, String> {
    let window = app
        .get_window("main")
        .ok_or_else(|| "Main window not found".to_string())?;

    let info = {
        let tabs = state.tabs.lock().map_err(|e| e.to_string())?;
        let record = tabs
            .get(&tab_id)
            .ok_or_else(|| format!("Tab {tab_id} not found"))?;
        TabInfo {
            id: record.id.clone(),
            url: record.url.clone(),
            title: record.title.clone(),
        }
    };

    {
        let mut active = state.active_tab_id.lock().map_err(|e| e.to_string())?;
        if let Some(prev_id) = active.as_ref() {
            if prev_id != &tab_id {
                if let Some(prev_wv) = app.get_webview(prev_id) {
                    let _ = prev_wv.hide();
                }
            }
        }
        *active = Some(tab_id.clone());
    }

    if let Some(target_wv) = app.get_webview(&tab_id) {
        let (pos, size) = content_bounds(&window)?;
        target_wv
            .set_bounds(Rect {
                position: pos.into(),
                size: size.into(),
            })
            .map_err(|e| e.to_string())?;
        target_wv.show().map_err(|e| e.to_string())?;
        let _ = target_wv.set_focus();
    }

    Ok(info)
}

#[tauri::command]
async fn close_tab(
    app: AppHandle,
    state: State<'_, BrowserState>,
    tab_id: String,
) -> Result<Option<String>, String> {
    if let Some(wv) = app.get_webview(&tab_id) {
        wv.close().map_err(|e| e.to_string())?;
    }

    let next_active = {
        let mut tabs = state.tabs.lock().map_err(|e| e.to_string())?;
        tabs.remove(&tab_id);

        let mut order = state.tab_order.lock().map_err(|e| e.to_string())?;
        let removed_idx = order.iter().position(|id| id == &tab_id);
        if let Some(idx) = removed_idx {
            order.remove(idx);
        }

        let mut active = state.active_tab_id.lock().map_err(|e| e.to_string())?;
        if active.as_deref() == Some(tab_id.as_str()) {
            let candidate = if order.is_empty() {
                None
            } else {
                let idx = removed_idx.unwrap_or(0).min(order.len() - 1);
                Some(order[idx].clone())
            };
            *active = candidate.clone();
            candidate
        } else {
            active.clone()
        }
    };

    if let Some(ref active_id) = next_active {
        if let (Some(window), Some(wv)) = (app.get_window("main"), app.get_webview(active_id)) {
            if let Ok((pos, size)) = content_bounds(&window) {
                let _ = wv.set_bounds(Rect {
                    position: pos.into(),
                    size: size.into(),
                });
            }
            let _ = wv.show();
            let _ = wv.set_focus();
        }
    }

    Ok(next_active)
}

#[tauri::command]
async fn navigate_to(
    app: AppHandle,
    state: State<'_, BrowserState>,
    input: String,
) -> Result<TabInfo, String> {
    let active_id = {
        let active = state.active_tab_id.lock().map_err(|e| e.to_string())?;
        active
            .clone()
            .ok_or_else(|| "No active tab to navigate".to_string())?
    };

    let target_url = normalize_url_or_search(&input)?;
    let title = display_title_from_url(&target_url);

    let webview = app
        .get_webview(&active_id)
        .ok_or_else(|| format!("Active webview {active_id} not found"))?;
    webview
        .navigate(target_url.clone())
        .map_err(|e| format!("Navigation failed: {e}"))?;

    let info = TabInfo {
        id: active_id.clone(),
        url: target_url.to_string(),
        title: title.clone(),
    };

    {
        let mut tabs = state.tabs.lock().map_err(|e| e.to_string())?;
        if let Some(record) = tabs.get_mut(&active_id) {
            record.url = info.url.clone();
            record.title = title;
        }
    }

    Ok(info)
}

#[tauri::command]
async fn go_back(app: AppHandle, state: State<'_, BrowserState>) -> Result<(), String> {
    let active_id = state
        .active_tab_id
        .lock()
        .map_err(|e| e.to_string())?
        .clone()
        .ok_or_else(|| "No active tab".to_string())?;
    if let Some(wv) = app.get_webview(&active_id) {
        wv.eval("window.history.back()")
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
async fn go_forward(app: AppHandle, state: State<'_, BrowserState>) -> Result<(), String> {
    let active_id = state
        .active_tab_id
        .lock()
        .map_err(|e| e.to_string())?
        .clone()
        .ok_or_else(|| "No active tab".to_string())?;
    if let Some(wv) = app.get_webview(&active_id) {
        wv.eval("window.history.forward()")
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
async fn reload_tab(app: AppHandle, state: State<'_, BrowserState>) -> Result<(), String> {
    let active_id = state
        .active_tab_id
        .lock()
        .map_err(|e| e.to_string())?
        .clone()
        .ok_or_else(|| "No active tab".to_string())?;
    if let Some(wv) = app.get_webview(&active_id) {
        wv.eval("window.location.reload()")
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(BrowserState::default())
        .on_window_event(|window, event| {
            if window.label() == "main" {
                if let WindowEvent::Resized(size) = event {
                    resize_active_webview(window.app_handle(), window, *size);
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            create_tab,
            switch_tab,
            close_tab,
            navigate_to,
            go_back,
            go_forward,
            reload_tab
        ])
        .run(tauri::generate_context!())
        .expect("error while running Astra browser");
}
