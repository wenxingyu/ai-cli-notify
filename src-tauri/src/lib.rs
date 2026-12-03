use serde::Serialize;
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};
mod service;
use notify_config::{EnvStatus, Snapshot};
use notify_sources::SourceId;
use serde_json::Value;
use service::{
    ConfigPatch, ConfigWrite, DesktopError, DesktopService, HookAction, HookResult, NotifyTest,
    OpenResult, OpenTarget, Result, TestResult, WatchOptions, WatchUpdate,
};
use tauri::{Emitter, Manager};
use tauri_plugin_autostart::ManagerExt;

const TRAY_ICON: tauri::image::Image<'_> = tauri::include_image!("./icons/icon.png");

#[derive(Clone, Copy)]
struct LaunchState {
    silent_start_requested: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StartupStatus {
    autostart_enabled: bool,
    autostart_supported: bool,
    silent_start_requested: bool,
    autostart_error: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CloseBehavior {
    Ask,
    Tray,
    Exit,
}

impl CloseBehavior {
    fn from_config_value(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "tray" => Self::Tray,
            "exit" => Self::Exit,
            _ => Self::Ask,
        }
    }
}

fn restore_main_window(app: &tauri::AppHandle) {
    #[cfg(target_os = "macos")]
    let _ = app.show();

    if let Some(win) = app.get_webview_window("main") {
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
    }
}

fn hide_main_window_to_tray(app: &tauri::AppHandle) -> Result<()> {
    let tray = app
        .tray_by_id("main")
        .ok_or_else(|| DesktopError::new("TRAY_UNAVAILABLE", "System tray is unavailable", true))?;
    tray.set_visible(true).map_err(window_error)?;
    if let Some(win) = app.get_webview_window("main") {
        win.hide().map_err(window_error)?;
    }
    Ok(())
}

fn window_error(_: impl std::fmt::Display) -> DesktopError {
    DesktopError::new(
        "WINDOW_OPERATION_FAILED",
        "Desktop window operation failed",
        true,
    )
}

fn trusted(window: &tauri::WebviewWindow) -> Result<()> {
    if window.label() == "main" {
        Ok(())
    } else {
        Err(DesktopError::new(
            "PERMISSION_DENIED",
            "Only the main window can access the runtime",
            false,
        ))
    }
}

async fn run_blocking<T: Send + 'static>(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, DesktopService>,
    op: impl FnOnce(DesktopService) -> Result<T> + Send + 'static,
) -> Result<T> {
    trusted(&window)?;
    let service = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || op(service))
        .await
        .map_err(|_| DesktopError::new("RUNTIME_ERROR", "Desktop operation stopped", true))?
}

#[cfg(target_os = "macos")]
fn apply_dock_policy(hidden: bool) {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};

    let Some(marker) = MainThreadMarker::new() else {
        eprintln!("apply_dock_policy: not on main thread, skipping");
        return;
    };

    let app = NSApplication::sharedApplication(marker);
    let policy = if hidden {
        NSApplicationActivationPolicy::Accessory
    } else {
        NSApplicationActivationPolicy::Regular
    };
    app.setActivationPolicy(policy);
}

fn build_startup_status(app: &tauri::AppHandle, launch_state: LaunchState) -> StartupStatus {
    match app.autolaunch().is_enabled() {
        Ok(enabled) => StartupStatus {
            autostart_enabled: enabled,
            autostart_supported: true,
            silent_start_requested: launch_state.silent_start_requested,
            autostart_error: None,
        },
        Err(error) => StartupStatus {
            autostart_enabled: false,
            autostart_supported: false,
            silent_start_requested: launch_state.silent_start_requested,
            autostart_error: Some(error.to_string()),
        },
    }
}

#[tauri::command]
fn get_startup_status(
    window: tauri::WebviewWindow,
    app: tauri::AppHandle,
    launch_state: tauri::State<'_, LaunchState>,
) -> Result<StartupStatus> {
    trusted(&window)?;
    Ok(build_startup_status(&app, *launch_state.inner()))
}

#[tauri::command]
fn set_autostart_enabled(
    window: tauri::WebviewWindow,
    app: tauri::AppHandle,
    enabled: bool,
) -> Result<bool> {
    trusted(&window)?;
    let autostart = app.autolaunch();
    let result = if enabled {
        autostart.enable()
    } else {
        autostart.disable()
    };
    result.and_then(|_| autostart.is_enabled()).map_err(|_| {
        DesktopError::new(
            "AUTOSTART_FAILED",
            "Could not modify application autostart",
            true,
        )
    })
}

#[tauri::command]
fn hide_to_tray(window: tauri::WebviewWindow, app: tauri::AppHandle) -> Result<()> {
    trusted(&window)?;
    hide_main_window_to_tray(&app)
}

#[tauri::command]
fn set_dock_hidden(
    window: tauri::WebviewWindow,
    app: tauri::AppHandle,
    hidden: bool,
) -> Result<()> {
    trusted(&window)?;
    #[cfg(target_os = "macos")]
    app.run_on_main_thread(move || apply_dock_policy(hidden))
        .map_err(window_error)?;
    #[cfg(not(target_os = "macos"))]
    let _ = (app, hidden);
    Ok(())
}

#[tauri::command]
fn desktop_reveal(window: tauri::WebviewWindow, app: tauri::AppHandle) -> Result<()> {
    trusted(&window)?;
    restore_main_window(&app);
    Ok(())
}

#[tauri::command]
fn desktop_quit(window: tauri::WebviewWindow, app: tauri::AppHandle) -> Result<()> {
    trusted(&window)?;
    app.exit(0);
    Ok(())
}

#[tauri::command]
fn desktop_notifications_ready(
    window: tauri::WebviewWindow,
    service: tauri::State<'_, DesktopService>,
) -> Result<()> {
    trusted(&window)?;
    service.notification_listener_ready();
    Ok(())
}

#[tauri::command]
async fn desktop_config_read(
    window: tauri::WebviewWindow,
    service: tauri::State<'_, DesktopService>,
) -> Result<Snapshot> {
    run_blocking(window, service, |service| service.config()).await
}

#[tauri::command]
async fn desktop_config_patch(
    window: tauri::WebviewWindow,
    service: tauri::State<'_, DesktopService>,
    request: ConfigPatch,
) -> Result<ConfigWrite> {
    run_blocking(window, service, move |service| {
        service.config_patch(request)
    })
    .await
}

#[tauri::command]
async fn desktop_env_status(
    window: tauri::WebviewWindow,
    service: tauri::State<'_, DesktopService>,
    create_example: bool,
) -> Result<EnvStatus> {
    run_blocking(window, service, move |service| {
        Ok(service.env_status(create_example))
    })
    .await
}

#[tauri::command]
fn desktop_paths(
    window: tauri::WebviewWindow,
    service: tauri::State<'_, DesktopService>,
) -> Result<Value> {
    trusted(&window)?;
    Ok(service.paths())
}

#[tauri::command]
async fn desktop_hook_status(
    window: tauri::WebviewWindow,
    service: tauri::State<'_, DesktopService>,
    source: Option<SourceId>,
) -> Result<Value> {
    run_blocking(window, service, move |service| {
        Ok(service.hooks_status(source))
    })
    .await
}

#[tauri::command]
async fn desktop_hook_action(
    window: tauri::WebviewWindow,
    service: tauri::State<'_, DesktopService>,
    action: HookAction,
    source: SourceId,
) -> Result<HookResult> {
    run_blocking(window, service, move |service| {
        Ok(service.hook_action(action, source))
    })
    .await
}

#[tauri::command]
async fn desktop_hook_preview(
    window: tauri::WebviewWindow,
    service: tauri::State<'_, DesktopService>,
    source: SourceId,
) -> Result<String> {
    run_blocking(window, service, move |service| service.hook_preview(source)).await
}

#[tauri::command]
async fn desktop_watch_start(
    window: tauri::WebviewWindow,
    service: tauri::State<'_, DesktopService>,
    options: WatchOptions,
) -> Result<WatchUpdate> {
    run_blocking(window, service, move |service| service.watch_start(options)).await
}

#[tauri::command]
async fn desktop_watch_stop(
    window: tauri::WebviewWindow,
    service: tauri::State<'_, DesktopService>,
) -> Result<WatchUpdate> {
    run_blocking(window, service, |service| Ok(service.watch_stop())).await
}

#[tauri::command]
async fn desktop_notification_test(
    window: tauri::WebviewWindow,
    service: tauri::State<'_, DesktopService>,
    request: NotifyTest,
) -> Result<TestResult> {
    run_blocking(window, service, move |service| {
        service.notification_test(request)
    })
    .await
}

#[tauri::command]
async fn desktop_telegram_check(
    window: tauri::WebviewWindow,
    service: tauri::State<'_, DesktopService>,
) -> Result<Value> {
    run_blocking(window, service, |service| Ok(service.telegram_check())).await
}

#[tauri::command]
async fn desktop_summary_test(
    window: tauri::WebviewWindow,
    service: tauri::State<'_, DesktopService>,
    notify: bool,
) -> Result<(Value, Option<notify_channels::DesktopNotice>)> {
    run_blocking(window, service, move |service| service.summary_test(notify)).await
}

#[tauri::command]
async fn desktop_open(
    window: tauri::WebviewWindow,
    service: tauri::State<'_, DesktopService>,
    target: OpenTarget,
) -> Result<OpenResult> {
    run_blocking(window, service, move |service| service.open(target)).await
}

pub fn run() {
    let stop = Arc::new(AtomicBool::new(false));
    let shutdown = Arc::clone(&stop);
    let context = tauri::generate_context!();
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            restore_main_window(app);
        }))
        .plugin(
            tauri_plugin_autostart::Builder::new()
                .args(["--silent-start"])
                .build(),
        )
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .invoke_handler(tauri::generate_handler![
            get_startup_status,
            set_autostart_enabled,
            hide_to_tray,
            set_dock_hidden,
            desktop_reveal,
            desktop_quit,
            desktop_notifications_ready,
            desktop_config_read,
            desktop_config_patch,
            desktop_env_status,
            desktop_paths,
            desktop_hook_status,
            desktop_hook_action,
            desktop_hook_preview,
            desktop_watch_start,
            desktop_watch_stop,
            desktop_notification_test,
            desktop_telegram_check,
            desktop_summary_test,
            desktop_open,
        ])
        .setup(move |app| {
            let runtime = DesktopService::system()?;
            app.manage(runtime.clone());
            let launch_state = LaunchState {
                silent_start_requested: std::env::args().any(|arg| arg == "--silent-start"),
            };
            let should_stay_hidden =
                launch_state.silent_start_requested || runtime.ui_setting("silentStart") == true;

            #[cfg(target_os = "macos")]
            let hide_dock = runtime.ui_setting("hideDockIcon") == true;
            #[cfg(target_os = "macos")]
            apply_dock_policy(hide_dock);

            app.manage(launch_state);

            // Build system tray
            let tray_menu = tauri::menu::MenuBuilder::new(app)
                .text("show", "Show")
                .separator()
                .text("quit", "Quit")
                .build()?;

            let tray = tauri::tray::TrayIconBuilder::with_id("main")
                .icon(TRAY_ICON.clone())
                .menu(&tray_menu)
                .tooltip("AI CLI Complete Notify")
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id().as_ref() {
                    "show" => {
                        restore_main_window(app);
                    }
                    "quit" => {
                        app.exit(0);
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let tauri::tray::TrayIconEvent::Click {
                        button: tauri::tray::MouseButton::Left,
                        ..
                    } = event
                    {
                        let app = tray.app_handle();
                        restore_main_window(app);
                    }
                })
                .build(app)?;

            let _ = tray.set_visible(true);

            let handle = app.handle().clone();
            std::thread::Builder::new()
                .name("desktop-status".into())
                .spawn(move || {
                    let mut previous = None;
                    while !stop.load(Ordering::Acquire) {
                        let status = runtime.watch_tick();
                        let key = (status.running, status.daemon_reachable);
                        if previous != Some(key) || !status.lines.is_empty() {
                            let _ = handle.emit_to("main", "desktop-watch-status", &status);
                            previous = Some(key);
                        }
                        if let Some(revision) = runtime.config_change() {
                            let _ = handle.emit_to("main", "desktop-config-changed", revision);
                        }
                        for notice in runtime.desktop_notifications() {
                            let _ = handle.emit_to("main", "desktop-platform-notice", notice);
                        }
                        std::thread::sleep(Duration::from_secs(1));
                    }
                })?;

            if !should_stay_hidden {
                restore_main_window(app.handle());
            }

            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();

                let setting = window.state::<DesktopService>().ui_setting("closeBehavior");
                match CloseBehavior::from_config_value(setting.as_str().unwrap_or_default()) {
                    CloseBehavior::Tray => {
                        let _ = hide_main_window_to_tray(window.app_handle());
                    }
                    CloseBehavior::Exit => {
                        window.app_handle().exit(0);
                    }
                    CloseBehavior::Ask => {
                        let _ = window.emit("app-close-requested", ());
                    }
                }
            }
        })
        .build(context)
        .expect("error while building tauri application")
        .run(move |app, event| {
            if matches!(event, tauri::RunEvent::Exit) {
                shutdown.store(true, Ordering::Release);
                if let Some(service) = app.try_state::<DesktopService>() {
                    service.close();
                }
            }
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen {
                has_visible_windows,
                ..
            } = event
            {
                if !has_visible_windows {
                    restore_main_window(app);
                }
            }

            #[cfg(not(target_os = "macos"))]
            let _ = (app, event);
        });
}
