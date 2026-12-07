#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod bridge;
mod config;
mod headless;

use bridge::{
    apply_global_shortcuts, hide_popover_window, show_main_window, tether_rpc,
    toggle_quickadd_window, AppRuntimeState, UiMutableState, WebSidebarDestination, TRAY_ID,
};
use config::{LaunchOptions, PreferencesStore};
use std::collections::HashMap;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use tauri::menu::{MenuBuilder, MenuItemBuilder};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
#[cfg(target_os = "macos")]
use tauri::{ActivationPolicy, TitleBarStyle};
use tauri::{Emitter, Manager, PhysicalPosition, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};
use tether_core::adapters::{AdapterHub, RemindersSyncService, SshTunnelManager, WindowFocuser};
use tether_core::handoff::{
    macos_notifications_auth_status, macos_notifications_init, macos_notifications_request_auth,
    HandoffExecutor, MacOsEnvironmentMonitor, MacOsNotificationDispatcher, WorkspaceUrlOpener,
};
use tether_core::ipc::{HubService, IpcError, IpcServer, SocketPathResolver};
use tether_core::storage::TetherStore;

fn position_popover_near_tray(
    pop: &tauri::WebviewWindow,
    rect: tauri::Rect,
) {
    let (rx, ry) = match rect.position {
        tauri::Position::Physical(p) => (p.x, p.y),
        tauri::Position::Logical(p) => (p.x as i32, p.y as i32),
    };
    let (rw, rh) = match rect.size {
        tauri::Size::Physical(s) => (s.width as i32, s.height as i32),
        tauri::Size::Logical(s) => (s.width as i32, s.height as i32),
    };
    let (pop_w, pop_h) = pop
        .outer_size()
        .map(|s| (s.width as i32, s.height as i32))
        .unwrap_or((380, 500));

    // Find the monitor containing the tray icon rect so we can clamp horizontally
    // and flip above the taskbar on Windows (where the tray usually sits at the bottom).
    let monitor_bounds = pop
        .available_monitors()
        .ok()
        .and_then(|monitors| {
            let cx = rx + rw / 2;
            let cy = ry + rh / 2;
            monitors
                .into_iter()
                .find(|m| {
                    let pos = m.position();
                    let sz = m.size();
                    cx >= pos.x
                        && cx < pos.x + sz.width as i32
                        && cy >= pos.y
                        && cy < pos.y + sz.height as i32
                })
                .or_else(|| pop.primary_monitor().ok().flatten())
        })
        .or_else(|| pop.current_monitor().ok().flatten());

    let mut x = rx + rw / 2 - pop_w / 2;
    let mut y = ry + rh + 6;

    if let Some(mon) = monitor_bounds {
        let mpos = mon.position();
        let msz = mon.size();
        let left = mpos.x + 8;
        let right = mpos.x + msz.width as i32 - pop_w - 8;
        let top = mpos.y + 8;
        let bottom = mpos.y + msz.height as i32;

        if right >= left {
            x = x.clamp(left, right);
        } else {
            x = left;
        }
        if y + pop_h + 8 > bottom {
            // Taskbar is at the bottom: place popover cleanly above the tray icon
            y = (ry - pop_h - 8).max(top);
        } else {
            y = y.max(top);
        }
    } else {
        x = x.max(8);
    }

    let _ = pop.set_position(PhysicalPosition::new(x, y));
}

fn main() -> ExitCode {
    let options = LaunchOptions::parse_env_and_args();
    if options.is_headless {
        return ExitCode::from(headless::run_headless(options));
    }

    let env: HashMap<String, String> = std::env::vars().collect();
    let suppress_activation = LaunchOptions::suppresses_activation(&env);
    let prefs = PreferencesStore::from_env(&env);
    let initial_language = prefs.resolve_initial_language(&env);
    let initial_appearance = prefs.resolve_initial_appearance(&env);
    let initial_onboarding_completed = prefs.resolve_onboarding_completed(&env);
    let initial_shortcuts = prefs.resolve_shortcuts();

    let store = match TetherStore::open(options.db_path.as_deref()) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("Tether startup failed: {e}");
            return ExitCode::from(1);
        }
    };

    let adapter_hub = Arc::new(AdapterHub::default());
    let focuser = Arc::new(WindowFocuser::new(Arc::clone(&adapter_hub)));
    let url_opener = Arc::new(WorkspaceUrlOpener);
    let notification_dispatcher = Arc::new(MacOsNotificationDispatcher);
    let executor = Arc::new(HandoffExecutor::new(
        notification_dispatcher,
        url_opener.clone(),
        focuser.clone(),
        Arc::new(MacOsEnvironmentMonitor),
    ));
    let hub_service = HubService::new(store.clone(), executor, adapter_hub, Some(focuser));
    let reminders_sync = Arc::new(RemindersSyncService::macos_default());
    let initial_hooks_status = hub_service.codex_hooks_status(None, None);
    let initial_agy_hooks_status = hub_service.antigravity_hooks_status(None, None);

    let resolved_socket = SocketPathResolver::resolve(options.socket_path.as_deref());
    let runtime_state = Arc::new(AppRuntimeState {
        hub_service: Arc::clone(&hub_service),
        reminders_sync,
        url_opener,
        ipc_server: Mutex::new(None),
        prefs,
        suppress_activation,
        ui: Mutex::new(UiMutableState {
            language: initial_language,
            appearance: initial_appearance,
            shortcuts: initial_shortcuts.clone(),
            selected_destination: WebSidebarDestination::All,
            selected_task_id: None,
            codex_hooks_status: Some(initial_hooks_status),
            last_hooks_install_result: None,
            antigravity_hooks_status: Some(initial_agy_hooks_status),
            last_antigravity_hooks_install_result: None,
            last_import_summary: None,
            last_import_warnings: Vec::new(),
            ipc_warning_message: None,
            error_message: None,
            is_refreshing_wild_sessions: false,
            is_importing_targets: false,
            is_syncing_reminders: false,
            onboarding_completed: initial_onboarding_completed,
            remote_hosts: Vec::new(),
            is_inspecting_remote_hosts: false,
            installing_remote_host: None,
            notification_auth_status: if suppress_activation {
                "unsupported".to_string()
            } else if cfg!(windows) {
                "authorized".to_string()
            } else {
                "not_determined".to_string()
            },
        }),
    });

    let rt_for_setup = Arc::clone(&runtime_state);
    let rt_for_exit = Arc::clone(&runtime_state);
    let rt_for_shortcut = Arc::clone(&runtime_state);
    let socket_for_setup = resolved_socket.clone();

    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(move |app, shortcut, event| {
                    if event.state() == ShortcutState::Pressed {
                        let sc = rt_for_shortcut.ui.lock().unwrap().shortcuts.clone();
                        let matches_acc = |acc: &str| {
                            let trimmed = acc.trim();
                            !trimmed.is_empty()
                                && trimmed
                                    .parse::<Shortcut>()
                                    .ok()
                                    .is_some_and(|parsed| parsed.id() == shortcut.id())
                        };
                        if matches_acc(&sc.quick_add) {
                            toggle_quickadd_window(app, suppress_activation);
                        } else if matches_acc(&sc.show_app) {
                            hide_popover_window(app);
                            show_main_window(app, suppress_activation);
                        }
                    }
                })
                .build(),
        )
        .manage(Arc::clone(&runtime_state))
        .invoke_handler(tauri::generate_handler![tether_rpc])
        .setup(move |app| {
            // Initialize native OS notification delegate & click-to-focus handler (macOS UNUserNotificationCenter / Windows Toast)
            if !suppress_activation && MacOsNotificationDispatcher::is_bundled_app_process() {
                let app_for_click = app.handle().clone();
                let rt_for_click = Arc::clone(&rt_for_setup);
                macos_notifications_init(Some(Arc::new(move |task_id, session_id| {
                    let app_h = app_for_click.clone();
                    let rt_c = Arc::clone(&rt_for_click);
                    tauri::async_runtime::spawn(async move {
                        if let Some(sid) = session_id {
                            let focused = rt_c
                                .hub_service
                                .focus_session(Some(&sid), None, None, None)
                                .await
                                .map(|(ok, _)| ok)
                                .unwrap_or(false);
                            if focused {
                                return;
                            }
                        }
                        if let Some(tid) = task_id {
                            {
                                let mut ui = rt_c.ui.lock().unwrap();
                                ui.selected_destination = WebSidebarDestination::All;
                                ui.selected_task_id = Some(tid.clone());
                            }
                            show_main_window(&app_h, false);
                            let _ = app_h.emit(
                                "tether-event",
                                serde_json::json!({
                                    "type": "navigate",
                                    "payload": {
                                        "destination": { "kind": "all" },
                                        "taskId": tid
                                    }
                                }),
                            );
                        } else {
                            show_main_window(&app_h, false);
                        }
                    });
                })));

                let app_for_auth = app.handle().clone();
                let rt_for_auth = Arc::clone(&rt_for_setup);
                tauri::async_runtime::spawn(async move {
                    let status = tokio::task::spawn_blocking(|| {
                        let st = macos_notifications_auth_status();
                        if st == "not_determined" {
                            macos_notifications_request_auth()
                        } else {
                            st
                        }
                    })
                    .await
                    .unwrap_or_else(|_| "unsupported".to_string());
                    rt_for_auth.ui.lock().unwrap().notification_auth_status = status;
                    let _ = rt_for_auth.emit_state(&app_for_auth, false);
                });
            }

            // Respect TETHER_TEST_NO_ACTIVATE=1 / TETHER_E2E_BACKGROUND=1
            #[cfg(target_os = "macos")]
            {
                if suppress_activation {
                    app.set_activation_policy(ActivationPolicy::Accessory);
                } else {
                    app.set_activation_policy(ActivationPolicy::Regular);
                }
            }

            // Register OS termination signals cleanly before binding IPC
            let app_handle_sig = app.handle().clone();
            let rt_for_sig = Arc::clone(&rt_for_setup);
            #[cfg(unix)]
            {
                let (mut sigterm, mut sigint) = tauri::async_runtime::block_on(async {
                    (
                        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                            .ok(),
                        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
                            .ok(),
                    )
                });
                tauri::async_runtime::spawn(async move {
                    tokio::select! {
                        _ = async {
                            if let Some(ref mut s) = sigint {
                                s.recv().await;
                            } else {
                                let _ = tokio::signal::ctrl_c().await;
                            }
                        } => {}
                        _ = async {
                            if let Some(ref mut s) = sigterm {
                                s.recv().await;
                            } else {
                                std::future::pending::<()>().await;
                            }
                        } => {}
                    }
                    rt_for_sig.shutdown();
                    app_handle_sig.exit(0);
                });
            }
            #[cfg(not(unix))]
            {
                tauri::async_runtime::spawn(async move {
                    let _ = tokio::signal::ctrl_c().await;
                    rt_for_sig.shutdown();
                    app_handle_sig.exit(0);
                });
            }

            // Start IPC server inside Tauri's Tokio runtime
            let hub_for_ipc = Arc::clone(&rt_for_setup.hub_service);
            let server = IpcServer::new(
                Some(&socket_for_setup),
                Arc::new(move |req| {
                    let h = Arc::clone(&hub_for_ipc);
                    Box::pin(async move { h.handle(req).await })
                }),
            );
            let start_res = tauri::async_runtime::block_on(async { server.start() });
            let tunnel_target = match start_res {
                Ok(()) => {
                    let target = server.ssh_forward_target();
                    *rt_for_setup.ipc_server.lock().unwrap() = Some(server);
                    target
                }
                Err(IpcError::DaemonAlreadyRunning(path)) => {
                    rt_for_setup.ui.lock().unwrap().ipc_warning_message = Some(format!(
                        "Another Tether daemon is already listening on {path}"
                    ));
                    socket_for_setup.clone()
                }
                Err(e) => {
                    rt_for_setup.ui.lock().unwrap().ipc_warning_message =
                        Some(format!("IPC server unavailable: {e}"));
                    socket_for_setup.clone()
                }
            };

            // Start self-healing SSH reverse tunnels + background wild-session polling
            let tunnel_mgr = SshTunnelManager::new(&tunnel_target);
            let app_for_tunnel = app.handle().clone();
            let rt_for_tunnel = Arc::clone(&rt_for_setup);
            tunnel_mgr.set_on_state_change(Arc::new(move || {
                let _ = rt_for_tunnel.emit_state(&app_for_tunnel, false);
            }));
            rt_for_setup.hub_service.attach_tunnel_manager(tunnel_mgr);

            let hub_for_init = Arc::clone(&rt_for_setup.hub_service);
            tauri::async_runtime::spawn(async move {
                hub_for_init.start_tunnels_for_known_hosts();
                hub_for_init.start_wild_session_polling(2.0);
            });

            // 1. Main window (macOS: Overlay full-bleed title bar; Windows: native decorated title bar)
            #[allow(unused_mut)]
            let mut main_builder = WebviewWindowBuilder::new(
                app,
                "main",
                WebviewUrl::App("index.html".into()),
            )
            .title("Tether")
            .inner_size(1120.0, 720.0)
            .min_inner_size(920.0, 540.0)
            .resizable(true)
            .decorations(true)
            .visible(!suppress_activation)
            .focused(!suppress_activation);

            #[cfg(target_os = "macos")]
            {
                main_builder = main_builder
                    .title_bar_style(TitleBarStyle::Overlay)
                    .hidden_title(true);
            }

            let main_win = main_builder.build()?;

            let main_win_clone = main_win.clone();
            main_win.on_window_event(move |event| {
                if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                    // Closing main window hides to system tray instead of terminating
                    api.prevent_close();
                    let _ = main_win_clone.hide();
                }
            });

            // 2. Quick Inbox Popover window (380x500, borderless, hidden until tray click)
            let popover_win = WebviewWindowBuilder::new(
                app,
                "popover",
                WebviewUrl::App("index.html?surface=popover".into()),
            )
            .title("Tether Inbox")
            .inner_size(380.0, 500.0)
            .resizable(false)
            .decorations(false)
            .always_on_top(true)
            .skip_taskbar(true)
            .visible(false)
            .focused(false)
            .build()?;

            let popover_blur = popover_win.clone();
            popover_win.on_window_event(move |event| {
                if let tauri::WindowEvent::Focused(false) = event {
                    let _ = popover_blur.hide();
                }
            });

            // 3. Floating Quick Add Spotlight window (540x340, Cmd+Shift+Space / Alt+Shift+Space)
            let quickadd_win = WebviewWindowBuilder::new(
                app,
                "quickadd",
                WebviewUrl::App("index.html?surface=quickadd".into()),
            )
            .title("Quick Add")
            .inner_size(540.0, 340.0)
            .resizable(false)
            .decorations(false)
            .always_on_top(true)
            .skip_taskbar(true)
            .visible(false)
            .focused(false)
            .build()?;

            let quickadd_blur = quickadd_win.clone();
            quickadd_win.on_window_event(move |event| {
                if let tauri::WindowEvent::Focused(false) = event {
                    let _ = quickadd_blur.hide();
                }
            });

            // 4. System Tray / Menu Bar icon with live counts & right-click context menu
            let initial_counts = rt_for_setup
                .hub_service
                .current_snapshot(true)
                .map(|s| s.counts)
                .unwrap_or_default();
            let initial_summary = format!(
                "🔔 {} · ⚡ {} · ✅ {}",
                initial_counts.attention, initial_counts.running, initial_counts.in_review
            );

            let open_item = MenuItemBuilder::with_id("tray_open", "Open Tether").build(app)?;
            let quickadd_item = MenuItemBuilder::with_id(
                "tray_quickadd",
                if cfg!(target_os = "macos") {
                    "Quick Add (⌘⇧Space)"
                } else {
                    "Quick Add (Alt+Shift+Space)"
                },
            )
            .build(app)?;
            let quit_item = MenuItemBuilder::with_id("tray_quit", "Quit Tether").build(app)?;
            let tray_menu = MenuBuilder::new(app)
                .item(&open_item)
                .item(&quickadd_item)
                .separator()
                .item(&quit_item)
                .build()?;

            let mut tray_builder = TrayIconBuilder::with_id(TRAY_ID)
                .tooltip(format!("Tether — {initial_summary}"))
                .menu(&tray_menu)
                .show_menu_on_left_click(false);

            #[cfg(target_os = "macos")]
            {
                tray_builder = tray_builder.title(&initial_summary);
            }

            #[cfg(windows)]
            let tray_icon_bytes: &[u8] = include_bytes!("../icons/icon.png");
            #[cfg(not(windows))]
            let tray_icon_bytes: &[u8] = include_bytes!("../icons/tray.png");

            if let Ok(icon) = tauri::image::Image::from_bytes(tray_icon_bytes) {
                tray_builder = tray_builder.icon(icon);
            }

            let rt_for_menu = Arc::clone(&rt_for_setup);
            let _tray = tray_builder
                .on_menu_event(move |app_handle, event| match event.id().as_ref() {
                    "tray_open" => {
                        hide_popover_window(app_handle);
                        show_main_window(app_handle, suppress_activation);
                    }
                    "tray_quickadd" => {
                        hide_popover_window(app_handle);
                        toggle_quickadd_window(app_handle, suppress_activation);
                    }
                    "tray_quit" => {
                        rt_for_menu.shutdown();
                        app_handle.exit(0);
                    }
                    _ => {}
                })
                .on_tray_icon_event(move |tray, event| match event {
                    TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        rect,
                        ..
                    } => {
                        let app_handle = tray.app_handle();
                        if let Some(pop) = app_handle.get_webview_window("popover") {
                            if pop.is_visible().unwrap_or(false) {
                                hide_popover_window(app_handle);
                            } else {
                                position_popover_near_tray(&pop, rect);
                                let _ = pop.show();
                                if !suppress_activation {
                                    let _ = pop.set_focus();
                                }
                            }
                        }
                    }
                    TrayIconEvent::DoubleClick {
                        button: MouseButton::Left,
                        ..
                    } => {
                        let app_handle = tray.app_handle();
                        hide_popover_window(app_handle);
                        show_main_window(app_handle, suppress_activation);
                    }
                    _ => {}
                })
                .build(app)?;

            // 5. Register customizable global shortcuts (Quick Add + Switch to Tether)
            if !suppress_activation
                && apply_global_shortcuts(app.handle(), &initial_shortcuts, suppress_activation)
                    .is_err()
            {
                // Fallback: register each valid global shortcut independently so one OS conflict doesn't block the other
                let _ = app.global_shortcut().unregister_all();
                if let Ok(sc) = initial_shortcuts.quick_add.trim().parse::<Shortcut>() {
                    let _ = app.global_shortcut().register(sc);
                }
                if let Ok(sc) = initial_shortcuts.show_app.trim().parse::<Shortcut>() {
                    let _ = app.global_shortcut().register(sc);
                }
            }

            // 6. Subscribe to live HubService events -> emit "tether-event" & refresh tray counts
            let app_handle = app.handle().clone();
            let rt_for_events = Arc::clone(&rt_for_setup);
            let mut rx = rt_for_setup.hub_service.subscribe();
            tauri::async_runtime::spawn(async move {
                loop {
                    match rx.recv().await {
                        Ok(_) => {
                            let _ = rt_for_events.emit_state(&app_handle, false);
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            let _ = rt_for_events.emit_state(&app_handle, false);
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            });

            // 7. Periodic background Apple Reminders bidirectional sync (macOS only; every 20s when mapped & authorized)
            #[cfg(target_os = "macos")]
            if std::env::var("TETHER_E2E_ISOLATED").as_deref() != Ok("1") {
                let app_handle_rem = app.handle().clone();
                let rt_for_rem = Arc::clone(&rt_for_setup);
                tauri::async_runtime::spawn(async move {
                    let mut interval = tokio::time::interval(std::time::Duration::from_secs(20));
                    // Skip immediate tick so startup stays instant
                    interval.tick().await;
                    loop {
                        interval.tick().await;
                        let has_enabled = rt_for_rem
                            .hub_service
                            .store
                            .list_reminders_mappings()
                            .ok()
                            .is_some_and(|ms| ms.iter().any(|m| m.enabled));
                        if !has_enabled {
                            continue;
                        }
                        let sync_svc = Arc::clone(&rt_for_rem.reminders_sync);
                        let hub = Arc::clone(&rt_for_rem.hub_service);
                        if let Ok(res) =
                            tokio::task::spawn_blocking(move || sync_svc.sync_all(&hub)).await
                        {
                            if res.has_changes() {
                                let _ = rt_for_rem.emit_state(&app_handle_rem, false);
                            }
                        }
                    }
                });
            }

            Ok(())
        });

    let app = match builder.build(tauri::generate_context!()) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("Tether Tauri build failed: {e}");
            rt_for_exit.shutdown();
            return ExitCode::from(1);
        }
    };

    app.run(move |_app_handle, event| match event {
        #[cfg(target_os = "macos")]
        tauri::RunEvent::Reopen {
            has_visible_windows,
            ..
        } => {
            if !has_visible_windows {
                show_main_window(_app_handle, suppress_activation);
            }
        }
        tauri::RunEvent::Exit => {
            rt_for_exit.shutdown();
        }
        _ => {}
    });

    ExitCode::from(0)
}
