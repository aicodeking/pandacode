//! A single on-demand, unprivileged browser surface. Guest JavaScript never receives an
//! application callback: the element picker is read through WebKit evaluation instead.
use base64::Engine;
use serde::{Deserialize, Serialize};
use std::{
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tauri::{Emitter, Manager, Webview};
#[cfg(any(target_os = "windows", target_os = "linux"))]
mod platform;

const LABEL: &str = "browser-guest";
const AGENT_LABEL: &str = "browser-agent";
const MAX_PNG: usize = 5 * 1024 * 1024;
const EVALUATION_BUDGET: Duration = Duration::from_secs(3);
type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
pub struct BrowserBounds {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserStatus {
    pub url: String,
    pub title: String,
    pub loading: bool,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub picking: bool,
}

#[derive(Default)]
pub struct BrowserState {
    status: Mutex<BrowserStatus>,
    document: Mutex<BrowserDocument>,
    #[cfg(target_os = "macos")]
    agent_status: Mutex<BrowserStatus>,
    lifecycle: tokio::sync::Mutex<()>,
    view_generation: AtomicU64,
    load_generation: AtomicU64,
    generation: AtomicU64,
    #[cfg(target_os = "macos")]
    agent_view_generation: AtomicU64,
    #[cfg(target_os = "macos")]
    agent_load_generation: AtomicU64,
    pick_key: Mutex<Option<String>>,
}

#[derive(Default)]
struct BrowserDocument {
    generation: u64,
    task_id: Option<String>,
    nonce: Option<String>,
}

impl BrowserDocument {
    fn invalidate(&mut self) {
        self.generation += 1;
        self.nonce = None;
    }

    fn observe(&mut self, generation: u64, nonce: &str) -> Result<u64> {
        if generation != self.generation {
            return Err(APPROVED_DOCUMENT_CHANGED.into());
        }
        if self.nonce.as_deref().is_some_and(|known| known != nonce) {
            self.invalidate();
        }
        self.nonce = Some(nonce.to_owned());
        Ok(self.generation)
    }

    fn require(&self, generation: u64, task_id: &str) -> Result<&str> {
        if self.task_id.as_deref() != Some(task_id) {
            return Err("The browser page is no longer open for the approved task.".into());
        }
        if self.generation != generation {
            return Err(APPROVED_DOCUMENT_CHANGED.into());
        }
        self.nonce
            .as_deref()
            .ok_or_else(|| APPROVED_DOCUMENT_CHANGED.into())
    }
}

#[derive(Debug)]
pub(crate) struct ApprovedDocument {
    pub url: String,
    pub generation: u64,
    pub task_id: String,
}

const DOCUMENT_INITIALIZER: &str = r#"
(() => {
    const bytes = crypto.getRandomValues(new Uint8Array(16));
    const nonce = Array.from(bytes, byte => byte.toString(16).padStart(2, '0')).join('');
    Object.defineProperty(document, '__pandacodeDocumentNonce', { value: nonce });
    const now = Date.now.bind(Date);
    Object.defineProperty(document, '__pandacodeBeforeDeadline', { value: deadline => now() < deadline });
})()
"#;

fn invalidate_document(app: &tauri::AppHandle) {
    let state = app.state::<BrowserState>();
    if let Ok(mut document) = state.document.lock() {
        document.invalidate();
    };
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn agent_bounds(inner_width: f64, inner_height: f64) -> BrowserBounds {
    let width = if inner_width.is_finite() {
        inner_width.clamp(1.0, 1280.0)
    } else {
        1.0
    };
    let height = if inner_height.is_finite() {
        inner_height.clamp(1.0, 800.0)
    } else {
        1.0
    };
    BrowserBounds {
        x: 0.0,
        y: 0.0,
        width,
        height,
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct BrowserElement {
    pub url: String,
    pub title: String,
    pub selector: String,
    pub tag: String,
    pub text: String,
    pub html: String,
    pub bounds: BrowserBounds,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserScreenshot {
    pub id: String,
    pub name: String,
    pub path: String,
    pub mime_type: &'static str,
    pub url: String,
    pub title: String,
    pub width: u32,
    pub height: u32,
    pub data_url: String,
}

fn guard(caller: &Webview) -> Result<()> {
    if caller.label() == "main" {
        Ok(())
    } else {
        Err("Browser content has no application access.".into())
    }
}

fn normalize_url(input: &str) -> Result<tauri::Url> {
    if input.chars().any(char::is_control) {
        return Err("Enter an HTTP or HTTPS URL.".into());
    }
    let input = input.trim();
    if input.is_empty() || input.len() > 4096 {
        return Err("Enter an HTTP or HTTPS URL.".into());
    }
    if !input.contains("://") && !input.starts_with('[') {
        if let Some((_, tail)) = input.split_once(':') {
            let port = tail.split('/').next().unwrap_or_default();
            if port.is_empty() || !port.chars().all(|c| c.is_ascii_digit()) {
                return Err("Only HTTP and HTTPS URLs can be opened.".into());
            }
        }
    }
    let candidate = if input.contains("://") {
        input.to_owned()
    } else if input.starts_with("localhost")
        || input.starts_with("127.")
        || input.starts_with("[::1]")
    {
        format!("http://{input}")
    } else {
        format!("https://{input}")
    };
    let url = tauri::Url::parse(&candidate).map_err(|_| "Enter a valid URL.".to_string())?;
    if !allowed_url(&url) || !url.username().is_empty() || url.password().is_some() {
        return Err("Only HTTP and HTTPS URLs without embedded credentials can be opened.".into());
    }
    Ok(url)
}

fn allowed_url(url: &tauri::Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none()
}

fn bounded(mut bounds: BrowserBounds, window: &tauri::Window) -> Result<BrowserBounds> {
    if ![bounds.x, bounds.y, bounds.width, bounds.height]
        .iter()
        .all(|v| v.is_finite())
        || bounds.x < 0.0
        || bounds.y < 0.0
        || bounds.width < 1.0
        || bounds.height < 1.0
    {
        return Err("Browser bounds are invalid.".into());
    }
    let scale = window.scale_factor().map_err(|e| e.to_string())?;
    let size = window
        .inner_size()
        .map_err(|e| e.to_string())?
        .to_logical::<f64>(scale);
    bounds.x = bounds.x.min((size.width - 1.0).max(0.0));
    bounds.y = bounds.y.min((size.height - 1.0).max(0.0));
    bounds.width = bounds.width.min((size.width - bounds.x).max(1.0));
    bounds.height = bounds.height.min((size.height - bounds.y).max(1.0));
    Ok(bounds)
}

fn update(app: &tauri::AppHandle, f: impl FnOnce(&mut BrowserStatus)) {
    if let Ok(mut status) = app.state::<BrowserState>().status.lock() {
        f(&mut status);
        let _ = app.emit_to("main", "browser-state", status.clone());
    }
}

#[cfg(target_os = "macos")]
fn update_agent(app: &tauri::AppHandle, f: impl FnOnce(&mut BrowserStatus)) {
    if let Ok(mut status) = app.state::<BrowserState>().agent_status.lock() {
        f(&mut status);
        let _ = app.emit_to("main", "browser-agent-state", status.clone());
    }
}

fn guest(app: &tauri::AppHandle) -> Result<Webview> {
    app.get_webview(LABEL)
        .ok_or_else(|| "Open a page in the browser first.".into())
}

fn current_view(app: &tauri::AppHandle, generation: u64) -> bool {
    app.state::<BrowserState>()
        .view_generation
        .load(Ordering::SeqCst)
        == generation
}

fn sync_status(view: &Webview, generation: u64) {
    #[cfg(target_os = "macos")]
    {
        let app = view.app_handle().clone();
        let _ = view.with_webview(move |platform| {
            if !current_view(&app, generation) {
                return;
            }
            // with_webview executes on the main thread; Tauri documents this handle as WKWebView.
            let native = unsafe { &*platform.inner().cast::<objc2_web_kit::WKWebView>() };
            unsafe {
                update(&app, |status| {
                    if let Some(url) = native.URL().and_then(|u| u.absoluteString()) {
                        status.url = url.to_string();
                    }
                    if let Some(title) = native.title() {
                        status.title = clip(&title.to_string(), 300);
                    }
                    status.loading = native.isLoading();
                    status.can_go_back = native.canGoBack();
                    status.can_go_forward = native.canGoForward();
                });
            }
        });
    }
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    platform::sync_status(view, generation);
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        if !current_view(view.app_handle(), generation) {
            return;
        }
        if let Ok(url) = view.url() {
            update(view.app_handle(), |s| s.url = url.to_string());
        }
    }
}

fn watch_loading(app: &tauri::AppHandle, generation: u64) {
    let watch = app
        .state::<BrowserState>()
        .load_generation
        .fetch_add(1, Ordering::SeqCst)
        + 1;
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        // Tauri has no load-failure callback. Read WebKit's loading flag only during navigation
        // so a failed request also settles the toolbar, without an idle browser polling loop.
        for _ in 0..60 {
            tokio::time::sleep(Duration::from_millis(500)).await;
            let state = app.state::<BrowserState>();
            if !current_view(&app, generation)
                || state.load_generation.load(Ordering::SeqCst) != watch
            {
                return;
            }
            if !state.status.lock().map(|s| s.loading).unwrap_or(false) {
                return;
            }
            if let Ok(view) = guest(&app) {
                sync_status(&view, generation);
            } else {
                return;
            }
        }
    });
}

#[tauri::command]
pub async fn browser_open(
    caller: Webview,
    app: tauri::AppHandle,
    url: String,
    bounds: BrowserBounds,
    task_id: Option<String>,
) -> Result<BrowserStatus> {
    guard(&caller)?;
    let url = app
        .state::<crate::file_preview::FilePreviews>()
        .navigation_url(&normalize_url(&url)?)?;
    let window = caller.window();
    let bounds = bounded(bounds, &window)?;
    let state = app.state::<BrowserState>();
    let _lifecycle = state.lifecycle.lock().await;
    {
        let mut document = state
            .document
            .lock()
            .map_err(|_| "Browser document is unavailable.")?;
        document.invalidate();
        document.task_id = task_id;
    }
    cancel_pick(&app);
    update(&app, |s| {
        s.url = url.to_string();
        s.title = url.host_str().unwrap_or_default().into();
        s.loading = true;
    });
    if let Some(view) = app.get_webview(LABEL) {
        position(&view, bounds)?;
        view.show().map_err(|e| e.to_string())?;
        raise(&view)?;
        view.navigate(url).map_err(|e| e.to_string())?;
    } else {
        let generation = state.view_generation.fetch_add(1, Ordering::SeqCst) + 1;
        let nav_app = app.clone();
        let builder = tauri::webview::WebviewBuilder::new(LABEL, tauri::WebviewUrl::External(url))
            .incognito(true)
            .devtools(false)
            .initialization_script(DOCUMENT_INITIALIZER)
            .on_navigation(move |url| {
                if !current_view(&nav_app, generation) || !allowed_url(url) {
                    return false;
                }
                invalidate_document(&nav_app);
                cancel_pick(&nav_app);
                update(&nav_app, |s| {
                    s.url = url.to_string();
                    s.loading = true;
                });
                watch_loading(&nav_app, generation);
                true
            })
            .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny)
            .on_download(|_, _| false)
            .on_document_title_changed(move |view, title| {
                if !current_view(view.app_handle(), generation) {
                    return;
                }
                update(view.app_handle(), |s| s.title = clip(&title, 300));
                sync_status(&view, generation);
            })
            .on_page_load(move |view, payload| {
                if !current_view(view.app_handle(), generation) {
                    return;
                }
                if matches!(payload.event(), tauri::webview::PageLoadEvent::Started) {
                    invalidate_document(view.app_handle());
                }
                update(view.app_handle(), |s| {
                    s.url = payload.url().to_string();
                    s.loading = matches!(payload.event(), tauri::webview::PageLoadEvent::Started);
                });
                sync_status(&view, generation);
            });
        let view = window
            .add_child(
                builder,
                tauri::LogicalPosition::new(bounds.x, bounds.y),
                tauri::LogicalSize::new(bounds.width, bounds.height),
            )
            .map_err(|e| {
                state.view_generation.fetch_add(1, Ordering::SeqCst);
                update(&app, |s| s.loading = false);
                format!("Could not open the browser: {e}")
            })?;
        // A recreated guest must not rely on a later host-webview timer to
        // become visible above the native appearance backing.
        view.show().map_err(|e| e.to_string())?;
        raise(&view)?;
    }
    state
        .status
        .lock()
        .map(|s| s.clone())
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn browser_agent_open(
    caller: Webview,
    app: tauri::AppHandle,
    url: String,
) -> Result<BrowserStatus> {
    guard(&caller)?;
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (app, url);
        Err("The background browser is unavailable on this platform.".into())
    }
    #[cfg(target_os = "macos")]
    {
        let url = app
            .state::<crate::file_preview::FilePreviews>()
            .navigation_url(&normalize_url(&url)?)?;
        let window = caller.window();
        let scale = window.scale_factor().map_err(|e| e.to_string())?;
        let size = window
            .inner_size()
            .map_err(|e| e.to_string())?
            .to_logical::<f64>(scale);
        let bounds = agent_bounds(size.width, size.height);
        let state = app.state::<BrowserState>();
        let _lifecycle = state.lifecycle.lock().await;
        update_agent(&app, |s| {
            s.url = url.to_string();
            s.title = url.host_str().unwrap_or_default().into();
            s.loading = true;
        });
        if let Some(view) = app.get_webview(AGENT_LABEL) {
            position(&view, bounds)?;
            view.show().map_err(|e| e.to_string())?;
            lower(&view)?;
            view.navigate(url).map_err(|e| e.to_string())?;
        } else {
            let generation = state.agent_view_generation.fetch_add(1, Ordering::SeqCst) + 1;
            let nav_app = app.clone();
            let builder =
                tauri::webview::WebviewBuilder::new(AGENT_LABEL, tauri::WebviewUrl::External(url))
                    .incognito(true)
                    .devtools(false)
                    .on_navigation(move |url| {
                        if !current_agent_view(&nav_app, generation) || !allowed_url(url) {
                            return false;
                        }
                        update_agent(&nav_app, |s| {
                            s.url = url.to_string();
                            s.loading = true;
                        });
                        watch_agent_loading(&nav_app, generation);
                        true
                    })
                    .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny)
                    .on_download(|_, _| false)
                    .on_document_title_changed(move |view, title| {
                        if current_agent_view(view.app_handle(), generation) {
                            update_agent(view.app_handle(), |s| s.title = clip(&title, 300));
                            sync_agent_status(&view, generation);
                        }
                    })
                    .on_page_load(move |view, payload| {
                        if current_agent_view(view.app_handle(), generation) {
                            update_agent(view.app_handle(), |s| {
                                s.url = payload.url().to_string();
                                s.loading = matches!(
                                    payload.event(),
                                    tauri::webview::PageLoadEvent::Started
                                );
                            });
                            sync_agent_status(&view, generation);
                        }
                    });
            let view = window
                .add_child(
                    builder,
                    tauri::LogicalPosition::new(bounds.x, bounds.y),
                    tauri::LogicalSize::new(bounds.width, bounds.height),
                )
                .map_err(|e| {
                    state.agent_view_generation.fetch_add(1, Ordering::SeqCst);
                    update_agent(&app, |s| s.loading = false);
                    format!("Could not open the browser: {e}")
                })?;
            view.show().map_err(|e| e.to_string())?;
            lower(&view)?;
        }
        state
            .agent_status
            .lock()
            .map(|s| s.clone())
            .map_err(|e| e.to_string())
    }
}

#[cfg(target_os = "macos")]
fn current_agent_view(app: &tauri::AppHandle, generation: u64) -> bool {
    app.state::<BrowserState>()
        .agent_view_generation
        .load(Ordering::SeqCst)
        == generation
}

#[cfg(target_os = "macos")]
fn lower(view: &Webview) -> Result<()> {
    #[cfg(target_os = "macos")]
    view.with_webview(|platform| {
        // Native guest sits below the app content so it stays invisible but keeps rendering.
        let native = unsafe { &*platform.inner().cast::<objc2_app_kit::NSView>() };
        if let Some(parent) = unsafe { native.superview() } {
            parent.addSubview_positioned_relativeTo(
                native,
                objc2_app_kit::NSWindowOrderingMode::Below,
                None,
            );
        }
    })
    .map_err(|e| e.to_string())?;
    #[cfg(not(target_os = "macos"))]
    let _ = view;
    Ok(())
}

#[cfg(target_os = "macos")]
fn sync_agent_status(view: &Webview, generation: u64) {
    if !current_agent_view(view.app_handle(), generation) {
        return;
    }
    if let Ok(url) = view.url() {
        update_agent(view.app_handle(), |s| s.url = url.to_string());
    }
}

#[cfg(target_os = "macos")]
fn watch_agent_loading(app: &tauri::AppHandle, generation: u64) {
    let watch = app
        .state::<BrowserState>()
        .agent_load_generation
        .fetch_add(1, Ordering::SeqCst)
        + 1;
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        for _ in 0..60 {
            tokio::time::sleep(Duration::from_millis(500)).await;
            let state = app.state::<BrowserState>();
            if !current_agent_view(&app, generation)
                || state.agent_load_generation.load(Ordering::SeqCst) != watch
            {
                return;
            }
            if !state
                .agent_status
                .lock()
                .map(|s| s.loading)
                .unwrap_or(false)
            {
                return;
            }
            if let Some(view) = app.get_webview(AGENT_LABEL) {
                sync_agent_status(&view, generation);
            } else {
                return;
            }
        }
    });
}

#[tauri::command]
pub async fn browser_agent_inspect(
    caller: Webview,
    app: tauri::AppHandle,
    action: String,
    selector: Option<String>,
    text: Option<String>,
) -> Result<serde_json::Value> {
    guard(&caller)?;
    let view = app
        .get_webview(AGENT_LABEL)
        .ok_or("Open a page in the background browser first.")?;
    if !matches!(action.as_str(), "read" | "click" | "type") {
        return Err("Unknown browser operation.".into());
    }
    let selector = selector.unwrap_or_default();
    let text = text.unwrap_or_default();
    if selector.len() > 2048 || text.len() > 8192 {
        return Err("Browser input is too large.".into());
    }
    let args = serde_json::json!({"action":action,"selector":selector,"text":text});
    let script = include_str!("browser_agent.js").replace("__PANDACODE_ARGS__", &args.to_string());
    let raw = evaluate(&view, script).await?;
    if raw.len() > 128 * 1024 {
        return Err("Browser result is too large.".into());
    }
    let result: serde_json::Value =
        serde_json::from_str(&raw).map_err(|_| "Could not read the browser page.")?;
    let result = match result.as_str() {
        Some(inner) => serde_json::from_str(inner).map_err(|_| "Invalid browser result.")?,
        None => result,
    };
    if let Some(error) = result.get("error").and_then(serde_json::Value::as_str) {
        return Err(error.to_owned());
    }
    Ok(result)
}

fn position(view: &Webview, bounds: BrowserBounds) -> Result<()> {
    view.set_bounds(tauri::Rect {
        position: tauri::LogicalPosition::new(bounds.x, bounds.y).into(),
        size: tauri::LogicalSize::new(bounds.width, bounds.height).into(),
    })
    .map_err(|e| e.to_string())
}

fn raise(view: &Webview) -> Result<()> {
    #[cfg(target_os = "macos")]
    view.with_webview(|platform| {
        // Native guest stays above the app's appearance backing after material changes.
        let native = unsafe { &*platform.inner().cast::<objc2_app_kit::NSView>() };
        if let Some(parent) = unsafe { native.superview() } {
            parent.addSubview_positioned_relativeTo(
                native,
                objc2_app_kit::NSWindowOrderingMode::Above,
                None,
            );
        }
    })
    .map_err(|e| e.to_string())?;
    #[cfg(not(target_os = "macos"))]
    let _ = view;
    Ok(())
}

#[tauri::command]
pub async fn browser_bounds(
    caller: Webview,
    app: tauri::AppHandle,
    bounds: BrowserBounds,
    visible: bool,
) -> Result<()> {
    guard(&caller)?;
    let state = app.state::<BrowserState>();
    let _lifecycle = state.lifecycle.lock().await;
    let generation = state.view_generation.load(Ordering::SeqCst);
    if let Some(view) = app.get_webview(LABEL) {
        if visible {
            position(&view, bounded(bounds, &caller.window())?)?;
            view.show().map_err(|e| e.to_string())?;
            raise(&view)?;
            sync_status(&view, generation);
        } else {
            invalidate_document(&app);
            cancel_pick(&app);
            view.hide().map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

pub(crate) fn approval_target(action: Option<&str>, current_url: Option<&str>) -> String {
    let current = current_url.unwrap_or("(visible page)");
    match action {
        Some("back") => format!("Browser history Back from {current} (navigates to history entry)"),
        Some("forward") => {
            format!("Browser history Forward from {current} (navigates to history entry)")
        }
        _ => format!("Browser {current}"),
    }
}

#[cfg(test)]
#[test]
fn browser_history_approval_identifies_the_current_url_as_the_source() {
    let url = "https://example.test/current";
    for (action, direction) in [("back", "Back"), ("forward", "Forward")] {
        assert_eq!(
            approval_target(Some(action), Some(url)),
            format!("Browser history {direction} from {url} (navigates to history entry)")
        );
    }
}

#[tauri::command]
pub async fn browser_action(caller: Webview, app: tauri::AppHandle, action: String) -> Result<()> {
    guard(&caller)?;
    if !matches!(action.as_str(), "back" | "forward" | "reload" | "stop") {
        return Err("Unknown browser action.".into());
    }
    if action != "stop" {
        invalidate_document(&app);
    }
    cancel_pick(&app);
    let generation = app
        .state::<BrowserState>()
        .view_generation
        .load(Ordering::SeqCst);
    let view = guest(&app)?;
    #[cfg(target_os = "macos")]
    view.with_webview(move |platform| unsafe {
        let native = &*platform.inner().cast::<objc2_web_kit::WKWebView>();
        match action.as_str() {
            "back" => {
                native.goBack();
            }
            "forward" => {
                native.goForward();
            }
            "reload" => {
                native.reload();
            }
            _ => native.stopLoading(),
        }
    })
    .map_err(|e| e.to_string())?;
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    platform::action(&view, &action)?;
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    view.eval(match action.as_str() {
        "back" => "history.back()",
        "forward" => "history.forward()",
        "reload" => "location.reload()",
        _ => "window.stop()",
    })
    .map_err(|e| e.to_string())?;
    sync_status(&view, generation);
    Ok(())
}

#[tauri::command]
pub async fn browser_agent_action(
    caller: Webview,
    app: tauri::AppHandle,
    action: String,
) -> Result<()> {
    guard(&caller)?;
    if !matches!(action.as_str(), "back" | "forward" | "reload" | "stop") {
        return Err("Unknown browser action.".into());
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (app, action);
        Err("The background browser is unavailable on this platform.".into())
    }
    #[cfg(target_os = "macos")]
    {
        let view = app
            .get_webview(AGENT_LABEL)
            .ok_or("Open a page in the background browser first.")?;
        view.with_webview(move |platform| unsafe {
            let native = &*platform.inner().cast::<objc2_web_kit::WKWebView>();
            match action.as_str() {
                "back" => {
                    native.goBack();
                }
                "forward" => {
                    native.goForward();
                }
                "reload" => {
                    native.reload();
                }
                _ => native.stopLoading(),
            }
        })
        .map_err(|e| e.to_string())?;
        Ok(())
    }
}

#[tauri::command]
pub async fn browser_agent_capture(
    caller: Webview,
    app: tauri::AppHandle,
) -> Result<BrowserScreenshot> {
    guard(&caller)?;
    #[cfg(not(target_os = "macos"))]
    {
        let _ = app;
        Err("The background browser is unavailable on this platform.".into())
    }
    #[cfg(target_os = "macos")]
    {
        let state = app.state::<BrowserState>();
        let generation = state.agent_view_generation.load(Ordering::SeqCst);
        let navigation = state.agent_load_generation.load(Ordering::SeqCst);
        let view = app
            .get_webview(AGENT_LABEL)
            .ok_or("Open a page in the background browser first.")?;
        let url = view.url().map_err(|e| e.to_string())?.to_string();
        let _ = evaluate(&view, "null".into()).await?;
        if !current_agent_view(&app, generation)
            || state.agent_load_generation.load(Ordering::SeqCst) != navigation
            || view.url().map(|u| u.as_str() != url).unwrap_or(true)
        {
            return Err(
                "The page changed while taking the screenshot. Take another screenshot.".into(),
            );
        }
        let status = state
            .agent_status
            .lock()
            .map_err(|e| e.to_string())?
            .clone();
        let (bytes, width, height) = capture(&view).await?;
        if bytes.len() > MAX_PNG {
            return Err(
                "This screenshot exceeds 5 MB. Reduce the browser panel size and try again.".into(),
            );
        }
        let id = uuid::Uuid::new_v4().to_string();
        let dir = app
            .path()
            .app_cache_dir()
            .map_err(|e| e.to_string())?
            .join("browser-captures");
        tokio::fs::create_dir_all(&dir)
            .await
            .map_err(|e| e.to_string())?;
        cleanup_captures(&dir).await;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            tokio::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))
                .await
                .map_err(|e| e.to_string())?;
        }
        let path = dir.join(format!("{id}.png"));
        tokio::fs::write(&path, &bytes)
            .await
            .map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            tokio::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
                .await
                .map_err(|e| e.to_string())?;
        }
        Ok(BrowserScreenshot {
            id,
            name: "Browser screenshot.png".into(),
            path: path.to_string_lossy().into(),
            mime_type: "image/png",
            url,
            title: status.title,
            width,
            height,
            data_url: format!(
                "data:image/png;base64,{}",
                base64::engine::general_purpose::STANDARD.encode(bytes)
            ),
        })
    }
}

fn cancel_pick(app: &tauri::AppHandle) {
    let state = app.state::<BrowserState>();
    state.generation.fetch_add(1, Ordering::SeqCst);
    if let Ok(mut key) = state.pick_key.lock() {
        if let (Some(key), Some(view)) = (key.take(), app.get_webview(LABEL)) {
            let key = serde_json::to_string(&key).unwrap_or_default();
            let _ = view.eval(format!("{{const s=globalThis[{key}];if(s&&typeof s.cancel==='function')s.cancel();delete globalThis[{key}];}}"));
        }
    }
    update(app, |s| s.picking = false);
}

const APPROVED_DOCUMENT_CHANGED: &str =
    "The browser document changed before the approved action executed.";
const APPROVED_PAGE_CHANGED: &str =
    "Browser navigated away from the approved page before action executed";

fn browser_agent_script(
    action: &str,
    selector: &str,
    text: &str,
    expected_url: Option<&str>,
    current_url: Option<&str>,
    document_nonce: Option<&str>,
) -> Result<String> {
    browser_script(
        action,
        selector,
        text,
        expected_url,
        current_url,
        document_nonce,
        None,
    )
}

fn browser_script(
    action: &str,
    selector: &str,
    text: &str,
    expected_url: Option<&str>,
    current_url: Option<&str>,
    document_nonce: Option<&str>,
    dispatch: Option<&crate::agent_tools::BrowserDispatch<'_>>,
) -> Result<String> {
    if expected_url.is_some() && expected_url != current_url {
        return Err(APPROVED_PAGE_CHANGED.into());
    }
    let args = serde_json::json!({
        "action": action, "selector": selector, "text": text,
        "expectedUrl": expected_url, "expectedNonce": document_nonce,
        "urlError": APPROVED_PAGE_CHANGED, "documentError": APPROVED_DOCUMENT_CHANGED,
        "requestId": dispatch.map(|dispatch| dispatch.request_id),
        "revocationToken": dispatch.map(|dispatch| dispatch.token.as_str()),
        "deadlineMs": dispatch.map(|dispatch| crate::storage::now().max(0) as u64
            + dispatch.expires.saturating_duration_since(std::time::Instant::now()).as_millis() as u64),
        "requestError": APPROVED_REQUEST_INACTIVE,
    });
    Ok(include_str!("browser_agent.js").replace("__PANDACODE_ARGS__", &args.to_string()))
}

#[test]
fn browser_mutations_reject_an_unavailable_or_changed_approved_url() {
    let approved = "https://example.test/approved";
    for action in ["read", "click", "type"] {
        for current in [None, Some("https://example.test/other")] {
            assert_eq!(
                browser_agent_script(action, "#submit", "", Some(approved), current, None)
                    .unwrap_err(),
                APPROVED_PAGE_CHANGED
            );
        }
        let script =
            browser_agent_script(action, "#submit", "", Some(approved), Some(approved), None)
                .unwrap();
        assert!(
            script.find("location.href !==").unwrap()
                < script.find("querySelector(a.selector)").unwrap()
        );
    }
    assert!(browser_agent_script("read", "", "", Some(approved), None, None).is_err());
}

const APPROVED_REQUEST_INACTIVE: &str = "The approved browser action was cancelled or expired.";

fn check_browser_request(
    request_id: Option<String>,
    is_active: impl FnOnce(String) -> bool,
) -> Result<()> {
    if request_id.is_some_and(|id| !is_active(id)) {
        return Err(APPROVED_REQUEST_INACTIVE.into());
    }
    Ok(())
}

#[test]
fn browser_mutations_reject_inactive_approval_on_the_approved_page() {
    let url = Some("https://example.test/approved");
    for action in ["read", "click", "type"] {
        assert!(browser_agent_script(action, "#field", "test", url, url, None).is_ok());
        let id = Some("cancelled-request".to_owned());
        assert_eq!(
            check_browser_request(id.clone(), |_| false).unwrap_err(),
            APPROVED_REQUEST_INACTIVE
        );
        assert!(check_browser_request(id, |id| id == "cancelled-request").is_ok());
    }
}

pub(crate) async fn approved_document(
    app: &tauri::AppHandle,
    task_id: &str,
) -> Result<ApprovedDocument> {
    let view = guest(app)?;
    let (identity, generation) = inspect_document(app, &view, "document").await?;
    let url = identity["url"]
        .as_str()
        .ok_or(APPROVED_DOCUMENT_CHANGED)?
        .to_owned();
    app.state::<BrowserState>()
        .document
        .lock()
        .map_err(|_| APPROVED_DOCUMENT_CHANGED)?
        .require(generation, task_id)?;
    Ok(ApprovedDocument {
        url,
        generation,
        task_id: task_id.to_owned(),
    })
}

pub(crate) fn check_approved_document(
    app: &tauri::AppHandle,
    approved: &ApprovedDocument,
) -> Result<()> {
    let view = guest(app)?;
    let url = view.url().map_err(|_| APPROVED_PAGE_CHANGED)?;
    if approved.url != url.as_str() {
        return Err(APPROVED_PAGE_CHANGED.into());
    }
    app.state::<BrowserState>()
        .document
        .lock()
        .map_err(|_| APPROVED_DOCUMENT_CHANGED)?
        .require(approved.generation, &approved.task_id)?;
    Ok(())
}

async fn inspect_document(
    app: &tauri::AppHandle,
    view: &Webview,
    action: &str,
) -> Result<(serde_json::Value, u64)> {
    let state = app.state::<BrowserState>();
    let generation = state
        .document
        .lock()
        .map_err(|_| APPROVED_DOCUMENT_CHANGED)?
        .generation;
    let script = browser_agent_script(action, "", "", None, None, None)?;
    let mut result = browser_result(evaluate(view, script).await?)?;
    let url = view.url().map_err(|_| APPROVED_PAGE_CHANGED)?;
    if result["url"].as_str() != Some(url.as_str()) {
        return Err(APPROVED_PAGE_CHANGED.into());
    }
    let nonce = result
        .as_object_mut()
        .and_then(|object| object.remove("documentNonce"))
        .and_then(|nonce| nonce.as_str().map(str::to_owned))
        .filter(|nonce| nonce.len() == 32 && nonce.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .ok_or(APPROVED_DOCUMENT_CHANGED)?;
    let generation = state
        .document
        .lock()
        .map_err(|_| APPROVED_DOCUMENT_CHANGED)?
        .observe(generation, &nonce)?;
    Ok((result, generation))
}

#[test]
fn browser_approval_rejects_task_mismatch_and_same_url_reload() {
    let mut document = BrowserDocument {
        task_id: Some("approved-task".into()),
        ..Default::default()
    };
    let generation = document.observe(0, "first document").unwrap();
    assert!(
        document
            .require(generation, "other-task")
            .unwrap_err()
            .contains("approved task")
    );
    let replacement = document.observe(generation, "reloaded document").unwrap();
    assert!(replacement > generation);
    assert_eq!(
        document.require(generation, "approved-task").unwrap_err(),
        APPROVED_DOCUMENT_CHANGED
    );
    assert_eq!(
        document.require(replacement, "approved-task").unwrap(),
        "reloaded document"
    );
    document.invalidate();
    assert_eq!(
        document.require(replacement, "approved-task").unwrap_err(),
        APPROVED_DOCUMENT_CHANGED
    );
    let url = "https://example.test/same";
    for (action, entry) in [
        ("read", "if (a.action === 'read')"),
        ("click", "document.querySelector(a.selector)"),
    ] {
        let script = browser_agent_script(
            action,
            "#submit",
            "",
            Some(url),
            Some(url),
            Some("first document"),
        )
        .unwrap();
        assert!(
            script
                .find("document.__pandacodeDocumentNonce !==")
                .unwrap()
                < script.find(entry).unwrap()
        );
    }
}

/// A finite browser interface for approved agent actions. Never evaluates code
/// supplied by the agent or grants remote pages application IPC permissions.
// Keep request fields flat to preserve the existing Tauri IPC payload.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn browser_inspect(
    caller: Webview,
    app: tauri::AppHandle,
    action: String,
    selector: Option<String>,
    text: Option<String>,
    expected_url: Option<String>,
    request_id: Option<String>,
    expected_document_generation: Option<u64>,
    expected_task_id: Option<String>,
) -> Result<serde_json::Value> {
    guard(&caller)?;
    let view = guest(&app)?;
    if !matches!(action.as_str(), "read" | "click" | "type") {
        return Err("Unknown browser operation.".into());
    }
    let state = app.state::<BrowserState>();
    let mut nonce = match (expected_document_generation, expected_task_id.as_deref()) {
        (Some(generation), Some(task_id)) if expected_url.is_some() && request_id.is_some() => {
            Some(
                state
                    .document
                    .lock()
                    .map_err(|_| APPROVED_DOCUMENT_CHANGED)?
                    .require(generation, task_id)?
                    .to_owned(),
            )
        }
        (None, None) => None,
        _ => {
            return Err(
                "Browser action is missing its approved page, document, task or request.".into(),
            );
        }
    };
    let check_request = || {
        check_browser_request(request_id.clone(), |id| {
            crate::agent_tools::agent_ui_request_active(app.state(), id)
        })
    };
    if action == "read" && nonce.is_none() && expected_url.is_none() && request_id.is_none() {
        check_request()?;
        let (mut result, generation) = inspect_document(&app, &view, "read").await?;
        check_request()?;
        result["documentGeneration"] = serde_json::json!(generation);
        return Ok(result);
    }
    let selector = selector.unwrap_or_default();
    let text = text.unwrap_or_default();
    if selector.len() > 2048 || text.len() > 8192 {
        return Err("Browser input is too large.".into());
    }
    let mut task = expected_task_id;
    let mut generation = expected_document_generation;
    let mut expected_url = expected_url;
    if request_id.is_some() && nonce.is_none() {
        let current = state
            .document
            .lock()
            .map_err(|_| APPROVED_DOCUMENT_CHANGED)?
            .task_id
            .clone()
            .ok_or("Open the browser in the current task before using it.")?;
        let approved = approved_document(&app, &current).await?;
        nonce = Some(
            state
                .document
                .lock()
                .map_err(|_| APPROVED_DOCUMENT_CHANGED)?
                .require(approved.generation, &current)?
                .to_owned(),
        );
        task = Some(current);
        generation = Some(approved.generation);
        expected_url.get_or_insert(approved.url);
    }
    let current_url = if expected_url.is_some() {
        view.url().ok()
    } else {
        None
    };
    let current_url = current_url.as_ref().map(|url| url.as_str());
    if expected_url.is_some() && expected_url.as_deref() != current_url {
        return Err(APPROVED_PAGE_CHANGED.into());
    }
    let raw = if let Some(id) = request_id.as_deref() {
        let target = crate::agent_tools::BrowserTarget {
            task_id: task.clone().ok_or(APPROVED_DOCUMENT_CHANGED)?,
            url: expected_url.clone().ok_or(APPROVED_PAGE_CHANGED)?,
            generation: generation.ok_or(APPROVED_DOCUMENT_CHANGED)?,
            nonce: nonce.clone().ok_or(APPROVED_DOCUMENT_CHANGED)?,
        };
        let requests = app.state::<crate::agent_tools::UiRequests>();
        let mut dispatch = crate::agent_tools::agent_ui_request_commit(
            &requests,
            id,
            &action,
            &selector,
            &text,
            target,
            EVALUATION_BUDGET,
        )?;
        let script = browser_script(
            &action,
            &selector,
            &text,
            expected_url.as_deref(),
            current_url,
            nonce.as_deref(),
            Some(&dispatch),
        )?;
        tokio::time::timeout_at(tokio::time::Instant::from_std(dispatch.expires), async {
            browser_result(evaluate(&view, script).await?)?;
            (&mut dispatch.reply)
                .await
                .map_err(|_| APPROVED_REQUEST_INACTIVE.to_owned())
        })
        .await
        .map_err(|_| "Browser script timed out.".to_owned())??
    } else {
        evaluate(
            &view,
            browser_agent_script(
                &action,
                &selector,
                &text,
                expected_url.as_deref(),
                current_url,
                nonce.as_deref(),
            )?,
        )
        .await?
    };
    let mut result = browser_result(raw)?;
    if action == "read" {
        check_request()?;
        result
            .as_object_mut()
            .ok_or(APPROVED_DOCUMENT_CHANGED)?
            .remove("documentNonce");
        if let Some((generation, task_id)) = generation.zip(task.as_deref()) {
            state
                .document
                .lock()
                .map_err(|_| APPROVED_DOCUMENT_CHANGED)?
                .require(generation, task_id)?;
            result["documentGeneration"] = serde_json::json!(generation);
        }
    }
    Ok(result)
}

// This is the guest's only IPC entry point. A random, one-use ticket is delivered
// by eval to one approved document; the page cannot mint tickets or use other IPC.
#[tauri::command]
pub async fn browser_dispatch_exchange(
    caller: Webview,
    app: tauri::AppHandle,
    request_id: String,
    revocation_token: String,
    document_nonce: String,
    result: Option<String>,
) -> Result<u64> {
    if caller.label() != LABEL {
        return Err(APPROVED_REQUEST_INACTIVE.into());
    }
    let url = if result.is_none() {
        caller.url().ok()
    } else {
        None
    };
    crate::agent_tools::browser_dispatch_exchange(
        &app.state(),
        &request_id,
        &revocation_token,
        result,
        |target| {
            let state = app.state::<BrowserState>();
            let document = state
                .document
                .lock()
                .map_err(|_| APPROVED_DOCUMENT_CHANGED)?;
            if document.require(target.generation, &target.task_id)? != document_nonce
                || target.nonce != document_nonce
            {
                return Err(APPROVED_DOCUMENT_CHANGED.into());
            }
            if url.as_ref().is_none_or(|url| url.as_str() != target.url) {
                return Err(APPROVED_PAGE_CHANGED.into());
            }
            Ok(())
        },
    )
}

fn browser_result(raw: String) -> Result<serde_json::Value> {
    if raw.len() > 128 * 1024 {
        return Err("Browser result is too large.".into());
    }
    // Platform evaluate callbacks may encode the returned JSON string once.
    let result: serde_json::Value =
        serde_json::from_str(&raw).map_err(|_| "Could not read the browser page.")?;
    let result = match result.as_str() {
        Some(inner) => serde_json::from_str(inner).map_err(|_| "Invalid browser result.")?,
        None => result,
    };
    if let Some(error) = result.get("error").and_then(serde_json::Value::as_str) {
        return Err(error.to_owned());
    }
    Ok(result)
}

async fn evaluate(view: &Webview, script: String) -> Result<String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let tx = Mutex::new(Some(tx));
    view.eval_with_callback(script, move |value| {
        if let Ok(mut tx) = tx.lock() {
            if let Some(tx) = tx.take() {
                let _ = tx.send(value);
            }
        }
    })
    .map_err(|e| e.to_string())?;
    tokio::time::timeout(EVALUATION_BUDGET, rx)
        .await
        .map_err(|_| "Browser script timed out.".to_string())?
        .map_err(|_| "Browser closed.".into())
}

#[tauri::command]
pub async fn browser_pick(caller: Webview, app: tauri::AppHandle, enabled: bool) -> Result<()> {
    guard(&caller)?;
    cancel_pick(&app);
    if !enabled {
        return Ok(());
    }
    let view = guest(&app)?;
    let state = app.state::<BrowserState>();
    let generation = state.generation.load(Ordering::SeqCst);
    let key = format!("__pandacode_pick_{}", uuid::Uuid::new_v4().simple());
    *state.pick_key.lock().map_err(|e| e.to_string())? = Some(key.clone());
    let encoded = serde_json::to_string(&key).map_err(|e| e.to_string())?;
    view.eval(include_str!("browser/picker.js").replace("__PANDACODE_PICK_KEY__", &encoded))
        .map_err(|e| e.to_string())?;
    update(&app, |s| s.picking = true);
    view.set_focus().map_err(|e| e.to_string())?;
    tauri::async_runtime::spawn(async move {
        // Poll only during a user-armed selection, with a one minute lifetime.
        for _ in 0..240 {
            tokio::time::sleep(Duration::from_millis(250)).await;
            if app
                .state::<BrowserState>()
                .generation
                .load(Ordering::SeqCst)
                != generation
            {
                return;
            }
            let script = format!(
                "(()=>{{const s=globalThis[{encoded}];return s?s.result:{{cancelled:true}}}})()"
            );
            let Ok(raw) = evaluate(&view, script).await else {
                break;
            };
            if app
                .state::<BrowserState>()
                .generation
                .load(Ordering::SeqCst)
                != generation
            {
                return;
            }
            if raw.len() > 24_000 {
                break;
            }
            let Ok(value) = serde_json::from_str::<serde_json::Value>(&raw) else {
                break;
            };
            if value.is_null() {
                continue;
            }
            if value.get("cancelled").and_then(|v| v.as_bool()) == Some(true) {
                break;
            }
            if let Ok(element) = serde_json::from_value::<BrowserElement>(value) {
                if let Some(element) = validate_element(element) {
                    let _ = app.emit_to("main", "browser-element", element);
                }
            }
            break;
        }
        if app
            .state::<BrowserState>()
            .generation
            .load(Ordering::SeqCst)
            == generation
        {
            cancel_pick(&app);
        }
    });
    Ok(())
}

fn clip(value: &str, max: usize) -> String {
    value
        .chars()
        .filter(|c| !c.is_control())
        .take(max)
        .collect()
}

fn validate_element(mut element: BrowserElement) -> Option<BrowserElement> {
    if !allowed_url(&tauri::Url::parse(&element.url).ok()?)
        || element.url.len() > 4096
        || ![
            element.bounds.x,
            element.bounds.y,
            element.bounds.width,
            element.bounds.height,
        ]
        .iter()
        .all(|v| v.is_finite())
    {
        return None;
    }
    element.title = clip(&element.title, 300);
    element.selector = clip(&element.selector, 1000);
    element.tag = clip(&element.tag, 80);
    element.text = clip(&element.text, 1200);
    element.html = clip(&element.html, 3000);
    Some(element)
}

#[tauri::command]
pub async fn browser_capture(caller: Webview, app: tauri::AppHandle) -> Result<BrowserScreenshot> {
    guard(&caller)?;
    cancel_pick(&app);
    let state = app.state::<BrowserState>();
    let generation = state.view_generation.load(Ordering::SeqCst);
    let navigation = state.load_generation.load(Ordering::SeqCst);
    let view = guest(&app)?;
    let url = view.url().map_err(|e| e.to_string())?.to_string();
    // Wait for picker removal before asking WebKit to capture its next rendered frame.
    let _ = evaluate(&view, "null".into()).await?;
    ensure_capture_context(&app, &view, generation, navigation, &url)?;
    let mut status = app
        .state::<BrowserState>()
        .status
        .lock()
        .map_err(|e| e.to_string())?
        .clone();
    status.url = url.clone();
    let (bytes, width, height) = capture(&view).await?;
    ensure_capture_context(&app, &view, generation, navigation, &url)?;
    if bytes.len() > MAX_PNG {
        return Err(
            "This screenshot exceeds 5 MB. Reduce the browser panel size and try again.".into(),
        );
    }
    let id = uuid::Uuid::new_v4().to_string();
    let dir = app
        .path()
        .app_cache_dir()
        .map_err(|e| e.to_string())?
        .join("browser-captures");
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| e.to_string())?;
    cleanup_captures(&dir).await;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tokio::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))
            .await
            .map_err(|e| e.to_string())?;
    }
    let path = dir.join(format!("{id}.png"));
    tokio::fs::write(&path, &bytes)
        .await
        .map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tokio::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
            .await
            .map_err(|e| e.to_string())?;
    }
    if let Err(error) = ensure_capture_context(&app, &view, generation, navigation, &url) {
        let _ = tokio::fs::remove_file(&path).await;
        return Err(error);
    }
    Ok(BrowserScreenshot {
        id,
        name: "Browser screenshot.png".into(),
        path: path.to_string_lossy().into(),
        mime_type: "image/png",
        url: status.url,
        title: status.title,
        width,
        height,
        data_url: format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(bytes)
        ),
    })
}

fn ensure_capture_context(
    app: &tauri::AppHandle,
    view: &Webview,
    generation: u64,
    navigation: u64,
    url: &str,
) -> Result<()> {
    if !current_view(app, generation)
        || app
            .state::<BrowserState>()
            .load_generation
            .load(Ordering::SeqCst)
            != navigation
        || view
            .url()
            .map(|current| current.as_str() != url)
            .unwrap_or(true)
    {
        return Err(
            "The page changed while taking the screenshot. Take another screenshot.".into(),
        );
    }
    Ok(())
}

async fn cleanup_captures(dir: &std::path::Path) {
    let Ok(mut entries) = tokio::fs::read_dir(dir).await else {
        return;
    };
    let cutoff = std::time::SystemTime::now() - Duration::from_secs(7 * 24 * 60 * 60);
    while let Ok(Some(entry)) = entries.next_entry().await {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("png")
            || path
                .file_stem()
                .and_then(|s| s.to_str())
                .and_then(|s| uuid::Uuid::parse_str(s).ok())
                .is_none()
        {
            continue;
        }
        let Ok(metadata) = tokio::fs::symlink_metadata(&path).await else {
            continue;
        };
        if metadata.is_file() && metadata.modified().is_ok_and(|time| time < cutoff) {
            let _ = tokio::fs::remove_file(path).await;
        }
    }
}

#[cfg(target_os = "macos")]
async fn capture(view: &Webview) -> Result<(Vec<u8>, u32, u32)> {
    use objc2::AnyThread;
    use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSImage};
    use objc2_foundation::{MainThreadMarker, NSDictionary, NSError, NSNumber};
    use objc2_web_kit::{WKSnapshotConfiguration, WKWebView};
    let (tx, rx) = tokio::sync::oneshot::channel();
    view.with_webview(move |platform| {
        let Some(mtm) = MainThreadMarker::new() else { let _ = tx.send(Err("Snapshot must run on the main thread.".into())); return; };
        let tx = Mutex::new(Some(tx));
        let completion = block2::RcBlock::new(move |image: *mut NSImage, error: *mut NSError| {
            let result = (|| {
                if !error.is_null() || image.is_null() { return Err("The page could not be captured. Wait for it to finish loading and try again.".into()); }
                let image = unsafe { &*image };
                let tiff = image.TIFFRepresentation().ok_or("Snapshot image is unavailable.")?;
                let bitmap = NSBitmapImageRep::initWithData(NSBitmapImageRep::alloc(), &tiff).ok_or("Snapshot could not be encoded.")?;
                let png = unsafe { bitmap.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new()) }.ok_or("Snapshot could not be encoded as PNG.")?;
                let bytes = png.to_vec();
                let width = bitmap.pixelsWide().max(0) as u32;
                let height = bitmap.pixelsHigh().max(0) as u32;
                Ok((bytes, width, height))
            })();
            if let Ok(mut tx) = tx.lock() { if let Some(tx) = tx.take() { let _ = tx.send(result); } }
        });
        unsafe {
            let native = &*platform.inner().cast::<WKWebView>();
            let config = WKSnapshotConfiguration::new(mtm);
            // WKWebView captures only its visible viewport. Bound output to avoid huge agent images.
            config.setSnapshotWidth(Some(&NSNumber::new_f64(native.bounds().size.width.min(1280.0))));
            native.takeSnapshotWithConfiguration_completionHandler(Some(&config), &completion);
        }
    }).map_err(|e| e.to_string())?;
    tokio::time::timeout(Duration::from_secs(10), rx)
        .await
        .map_err(|_| "Browser screenshot timed out.".to_string())?
        .map_err(|_| "Browser closed before taking a screenshot.".to_string())?
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
async fn capture(view: &Webview) -> Result<(Vec<u8>, u32, u32)> {
    platform::capture(view).await
}
#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
async fn capture(_: &Webview) -> Result<(Vec<u8>, u32, u32)> {
    Err("Browser screenshots are unavailable on this platform.".into())
}

#[tauri::command]
pub async fn browser_close(caller: Webview, app: tauri::AppHandle) -> Result<()> {
    guard(&caller)?;
    let state = app.state::<BrowserState>();
    let _lifecycle = state.lifecycle.lock().await;
    {
        let mut document = state
            .document
            .lock()
            .map_err(|_| "Browser document is unavailable.")?;
        document.invalidate();
        document.task_id = None;
    }
    state.view_generation.fetch_add(1, Ordering::SeqCst);
    cancel_pick(&app);
    if let Some(view) = app.get_webview(LABEL) {
        view.close().map_err(|e| e.to_string())?;
    }
    crate::memory_release::evict(&app, LABEL);
    update(&app, |s| *s = BrowserStatus::default());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn agent_bounds_are_clamped() {
        assert_eq!(agent_bounds(2000.0, 1200.0).width, 1280.0);
        assert_eq!(agent_bounds(2000.0, 1200.0).height, 800.0);
        assert_eq!(agent_bounds(500.0, 300.0).width, 500.0);
        assert_eq!(agent_bounds(500.0, 300.0).height, 300.0);
        assert_eq!(agent_bounds(0.0, -1.0).width, 1.0);
        assert_eq!(agent_bounds(f64::NAN, f64::INFINITY).height, 1.0);
    }
    #[tokio::test]
    async fn capture_cleanup_keeps_recent_and_unmanaged_files() {
        let dir = std::env::temp_dir().join(format!("pandacode-captures-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let old = dir.join(format!("{}.png", uuid::Uuid::new_v4()));
        let recent = dir.join(format!("{}.png", uuid::Uuid::new_v4()));
        let unmanaged = dir.join("keep.png");
        let cutoff = std::time::SystemTime::now() - Duration::from_secs(8 * 24 * 60 * 60);
        for path in [&old, &recent, &unmanaged] {
            std::fs::write(path, b"test").unwrap();
        }
        for path in [&old, &unmanaged] {
            std::fs::File::options()
                .write(true)
                .open(path)
                .unwrap()
                .set_times(std::fs::FileTimes::new().set_modified(cutoff))
                .unwrap();
        }
        cleanup_captures(&dir).await;
        assert!(!old.exists());
        assert!(recent.exists());
        assert!(unmanaged.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn accepts_web_urls_and_local_servers_only() {
        assert_eq!(
            normalize_url("localhost:3000/page").unwrap().as_str(),
            "http://localhost:3000/page"
        );
        assert_eq!(
            normalize_url("example.com").unwrap().as_str(),
            "https://example.com/"
        );
        for input in [
            "",
            "javascript:alert(1)",
            "file:///etc/passwd",
            "file:/etc/passwd",
            "tauri://localhost",
            "https://user:pass@example.com",
            "data:text/html,hi",
            "https://example.com\n",
        ] {
            assert!(normalize_url(input).is_err(), "{input}");
        }
    }
    #[test]
    fn element_metadata_is_bounded_and_non_web_origins_are_rejected() {
        let mut element = BrowserElement {
            url: "https://example.com/".into(),
            title: "x".repeat(500),
            selector: "x".repeat(1500),
            tag: "button".into(),
            text: "x".repeat(4000),
            html: "x".repeat(5000),
            bounds: BrowserBounds {
                x: 0.,
                y: 0.,
                width: 100.,
                height: 20.,
            },
        };
        element = validate_element(element).unwrap();
        assert_eq!(element.title.len(), 300);
        assert_eq!(element.text.len(), 1200);
        assert_eq!(element.html.len(), 3000);
        element.url = "file:///tmp/private".into();
        assert!(validate_element(element).is_none());
    }
}
