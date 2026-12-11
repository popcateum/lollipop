//! Native tray and a single orderly-exit path shared by the UI and OS Quit.
use crate::{AppResult, Desktop};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex,
};
use tauri::{
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, TrayIcon, TrayIconBuilder, TrayIconEvent},
    AppHandle, Emitter, Manager, RunEvent, State,
};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

#[derive(Default)]
pub struct Controls {
    pub exiting: AtomicBool,
    pub(crate) allow_exit: AtomicBool,
    prompting: AtomicBool,
    tray_busy: AtomicBool,
    tray_available: AtomicBool,
    tray: Mutex<Option<TrayIcon>>,
    menu_items: Mutex<Vec<MenuItem<tauri::Wry>>>,
    english: AtomicBool,
    // Keep the stopped profile locked until the desktop process actually exits.
    idle_lock: Mutex<Option<std::fs::File>>,
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeControls {
    tray_available: bool,
    close_to_tray: bool,
    exiting: bool,
    platform: &'static str,
}
fn status(state: &Desktop) -> RuntimeControls {
    let available = state.lifecycle.tray_available.load(Ordering::Acquire);
    RuntimeControls {
        tray_available: available,
        close_to_tray: available && !cfg!(target_os = "linux"),
        exiting: state.lifecycle.exiting.load(Ordering::Acquire),
        platform: std::env::consts::OS,
    }
}
#[tauri::command]
pub fn get_runtime_controls(state: State<'_, Desktop>) -> RuntimeControls {
    status(&state)
}
const TRAY_ITEMS: [(&str, &str, &str); 4] = [
    ("lollipop.show", "Lollipop 열기", "Open Lollipop"),
    ("lollipop.start", "노드 일괄 시작", "Start node group"),
    ("lollipop.stop", "모든 노드 중지", "Stop all nodes"),
    (
        "lollipop.quit",
        "모든 노드 중지 후 완전 종료",
        "Stop all nodes and quit",
    ),
];

impl Controls {
    fn text<'a>(&self, ko: &'a str, en: &'a str) -> &'a str {
        if self.english.load(Ordering::Acquire) {
            en
        } else {
            ko
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Locale {
    Ko,
    En,
}

#[tauri::command]
pub fn get_system_language() -> Locale {
    let tag = sys_locale::get_locale().unwrap_or_default();
    if tag
        .split(['-', '_', '.', '@'])
        .next()
        .is_some_and(|lang| lang.eq_ignore_ascii_case("ko"))
    {
        Locale::Ko
    } else {
        Locale::En
    }
}

#[tauri::command]
pub fn set_ui_language(app: AppHandle, state: State<'_, Desktop>, locale: Locale) -> AppResult<()> {
    let controls = &state.lifecycle;
    controls
        .english
        .store(matches!(locale, Locale::En), Ordering::Release);
    let items = controls.menu_items.lock().unwrap().clone();
    for (item, (_, ko, en)) in items.iter().zip(TRAY_ITEMS) {
        item.set_text(controls.text(ko, en))
            .map_err(|err| err.to_string())?;
    }
    broadcast(&app);
    Ok(())
}
fn broadcast(app: &AppHandle) {
    let state = app.state::<Desktop>();
    let _ = app.emit("lollipop-lifecycle", status(&state));
    if let Some(tray) = state.lifecycle.tray.lock().unwrap().as_ref() {
        let _ = tray.set_tooltip(Some(if state.lifecycle.exiting.load(Ordering::Acquire) {
            state
                .lifecycle
                .text("Lollipop · 노드 종료 중…", "Lollipop · Stopping nodes…")
        } else {
            state
                .lifecycle
                .text("Lollipop · 노드 관리", "Lollipop · Node manager")
        }));
    };
}
pub fn show(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}
fn report(app: &AppHandle, error: impl ToString) {
    show(app);
    let text = error.to_string();
    let state = app.state::<Desktop>();
    let text = if state.lifecycle.english.load(Ordering::Acquire) {
        // Native operations can also fail before the webview receives the result.
        static MESSAGES: std::sync::LazyLock<std::collections::HashMap<String, String>> =
            std::sync::LazyLock::new(|| {
                serde_json::from_str(include_str!("../../src/lib/backend-en.json"))
                    .expect("valid diagnostic catalog")
            });
        text.split(": ")
            .map(|cause| MESSAGES.get(cause).map(String::as_str).unwrap_or(cause))
            .collect::<Vec<_>>()
            .join(": ")
    } else {
        text
    };
    let mut dialog = app
        .dialog()
        .message(text)
        .title("Lollipop")
        .kind(MessageDialogKind::Error);
    if let Some(window) = app.get_webview_window("main") {
        dialog = dialog.parent(&window);
    }
    dialog.show(|_| {});
}
#[tauri::command]
pub fn hide_to_tray(app: AppHandle, state: State<'_, Desktop>) -> AppResult<()> {
    state.ensure_available().map_err(crate::message)?;
    if !status(&state).close_to_tray {
        return Err(
            state.lifecycle.text("이 환경에서는 창 최소화를 사용하세요. 완전 종료는 앱의 종료 버튼으로 할 수 있습니다.", "Minimize the window to keep nodes running. Use Quit to exit completely.").into(),
        );
    }
    if state.has_session() {
        return Err(state
            .lifecycle
            .text(
                "키 작업을 마치거나 취소한 뒤 창을 숨기세요.",
                "Finish or cancel the key operation before hiding the window.",
            )
            .into());
    }
    app.get_webview_window("main")
        .ok_or("앱 창을 찾을 수 없습니다.")?
        .hide()
        .map_err(|e| e.to_string())
}
pub fn close_window(app: &AppHandle) {
    let state = app.state::<Desktop>();
    if state.lifecycle.exiting.load(Ordering::Acquire) {
        show(app);
        return;
    }
    if status(&state).close_to_tray {
        if let Err(error) = hide_to_tray(app.clone(), state) {
            report(app, error);
        }
    } else {
        request_exit(app);
    }
}
#[tauri::command]
pub fn request_complete_exit(app: AppHandle) {
    request_exit(&app);
}

pub fn request_exit(app: &AppHandle) {
    let state = app.state::<Desktop>();
    if state.lifecycle.exiting.load(Ordering::Acquire) {
        show(app);
        return;
    }
    if let Err(error) = state.ensure_available() {
        cancel_native_exit(app);
        report(app, error);
        return;
    }
    if state.has_session() {
        cancel_native_exit(app);
        report(
            app,
            state.lifecycle.text(
                "키 작업을 마치거나 취소한 뒤 완전 종료하세요.",
                "Finish or cancel the key operation before quitting.",
            ),
        );
        return;
    }
    if state.lifecycle.prompting.swap(true, Ordering::AcqRel) {
        return;
    }
    show(app);
    let handle = app.clone();
    let mut dialog = app.dialog().message(state.lifecycle.text("현재 프로필의 검증자, 비콘, 실행 노드와 노드 관리자를 모두 정상 종료합니다.\n다음 부팅의 자동 시작 설정은 유지됩니다.", "Stop this profile’s validator, beacon node, execution node and node manager? Your boot settings will be preserved."))
        .title(state.lifecycle.text("Lollipop 완전 종료", "Quit Lollipop"))
        .buttons(MessageDialogButtons::OkCancelCustom(state.lifecycle.text("모두 중지하고 종료", "Stop all and quit").into(), state.lifecycle.text("취소", "Cancel").into()));
    if let Some(window) = app.get_webview_window("main") {
        dialog = dialog.parent(&window);
    }
    dialog.show(move |confirmed| {
        handle
            .state::<Desktop>()
            .lifecycle
            .prompting
            .store(false, Ordering::Release);
        if confirmed {
            begin_exit(handle);
        } else {
            cancel_native_exit(&handle);
        }
    });
}
fn begin_exit(app: AppHandle) {
    if app
        .state::<Desktop>()
        .lifecycle
        .exiting
        .swap(true, Ordering::AcqRel)
    {
        return;
    }
    broadcast(&app);
    tauri::async_runtime::spawn(async move {
        let state = app.state::<Desktop>();
        let _mutation = state.mutation.lock().await;
        let result: anyhow::Result<std::fs::File> = async {
            anyhow::ensure!(
                !state.maintenance.load(Ordering::Acquire),
                "{}",
                state.lifecycle.text(
                    "업데이트가 끝난 뒤 다시 시도하세요.",
                    "Wait for the update to finish and try again."
                )
            );
            anyhow::ensure!(
                !state.has_session(),
                "{}",
                state.lifecycle.text(
                    "키 작업을 마치거나 취소한 뒤 완전 종료하세요.",
                    "Finish or cancel the key operation before quitting."
                )
            );
            let prefs = state.settings.lock().await.clone();
            // Drain all clients before stopping the manager. Late polls fail
            // instead of spawning another manager. Keep log subscriptions so
            // they can resume automatically if shutdown fails.
            state.manager_gate.pause().await;
            state.manager(&prefs).shutdown_and_wait().await
        }
        .await;
        match result {
            Ok(lock) => {
                *state.lifecycle.idle_lock.lock().unwrap() = Some(lock);
                state.lifecycle.allow_exit.store(true, Ordering::Release);
                state.clear_sessions();
                #[cfg(target_os = "macos")]
                crate::macos_exit::finish(&app);
                #[cfg(not(target_os = "macos"))]
                app.exit(0);
            }
            Err(error) => {
                state.manager_gate.resume().await;
                state.lifecycle.exiting.store(false, Ordering::Release);
                cancel_native_exit(&app);
                broadcast(&app);
                report(
                    &app,
                    format!(
                        "{}\n{error:#}",
                        state.lifecycle.text(
                            "완전히 종료하지 못했습니다. 앱을 유지합니다.",
                            "Shutdown failed. Lollipop will remain open."
                        )
                    ),
                );
            }
        }
    });
}
fn control_nodes(app: &AppHandle, start: bool) {
    let state = app.state::<Desktop>();
    if state.lifecycle.exiting.load(Ordering::Acquire)
        || state.lifecycle.tray_busy.swap(true, Ordering::AcqRel)
    {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let result = crate::control_node_group(app.state(), start).await;
        app.state::<Desktop>()
            .lifecycle
            .tray_busy
            .store(false, Ordering::Release);
        if let Err(error) = result {
            report(&app, error);
        }
    });
}
fn make_tray(app: &AppHandle) -> tauri::Result<TrayIcon> {
    let state = app.state::<Desktop>();
    let controls = &state.lifecycle;
    let mut items = Vec::new();
    for (id, ko, en) in TRAY_ITEMS {
        items.push(MenuItem::with_id(
            app,
            id,
            controls.text(ko, en),
            true,
            None::<&str>,
        )?);
    }
    let menu = Menu::with_items(
        app,
        &[
            &items[0],
            &PredefinedMenuItem::separator(app)?,
            &items[1],
            &items[2],
            &PredefinedMenuItem::separator(app)?,
            &items[3],
        ],
    )?;
    *controls.menu_items.lock().unwrap() = items;
    #[cfg(target_os = "macos")]
    let icon = tauri::image::Image::from_bytes(include_bytes!("../icons/tray-template.png"))?;
    #[cfg(not(target_os = "macos"))]
    let icon = tauri::image::Image::from_bytes(include_bytes!("../icons/tray-color.png"))?;
    TrayIconBuilder::with_id("lollipop.tray")
        .icon(icon)
        .icon_as_template(cfg!(target_os = "macos"))
        .tooltip(controls.text("Lollipop · 노드 관리", "Lollipop · Node manager"))
        .menu(&menu)
        .show_menu_on_left_click(true)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "lollipop.show" => show(app),
            "lollipop.start" => control_nodes(app, true),
            "lollipop.stop" => control_nodes(app, false),
            "lollipop.quit" => request_exit(app),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if matches!(
                event,
                TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                }
            ) {
                show(tray.app_handle());
            }
        })
        .build(app)
}
fn cancel_native_exit(_app: &AppHandle) {
    #[cfg(target_os = "macos")]
    crate::macos_exit::cancel(_app);
}
pub fn install(app: &AppHandle) -> anyhow::Result<()> {
    app.state::<Desktop>().lifecycle.english.store(
        matches!(get_system_language(), Locale::En),
        Ordering::Release,
    );
    #[cfg(target_os = "macos")]
    crate::macos_exit::install(app)?;
    match make_tray(app) {
        Ok(tray) => {
            let state = app.state::<Desktop>();
            *state.lifecycle.tray.lock().unwrap() = Some(tray);
            state
                .lifecycle
                .tray_available
                .store(true, Ordering::Release);
        }
        Err(error) => {
            eprintln!("Lollipop tray unavailable; window controls remain available: {error}")
        }
    }
    Ok(())
}
pub fn run_event(app: &AppHandle, event: RunEvent) {
    match event {
        RunEvent::ExitRequested { api, code, .. } => {
            let state = app.state::<Desktop>();
            if state.lifecycle.allow_exit.load(Ordering::Acquire) {
                return;
            }
            // A verified updater has already stopped the manager before restart.
            if code == Some(tauri::RESTART_EXIT_CODE) && state.maintenance.load(Ordering::Acquire) {
                return;
            }
            api.prevent_exit();
            request_exit(app);
        }
        #[cfg(target_os = "macos")]
        RunEvent::Reopen { .. } => show(app),
        _ => {}
    }
}
