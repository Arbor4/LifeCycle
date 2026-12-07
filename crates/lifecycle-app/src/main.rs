#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use clap::Parser;
use lifecycle_core::compile::CompileKind;
use lifecycle_core::engine::ProfileStatus;
use lifecycle_core::process::State;
use lifecycle_core::workspace::{scan_projects, Workspace};
use tauri::menu::{Menu, MenuBuilder, MenuItem, SubmenuBuilder};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Manager, WindowEvent};
use tauri_plugin_notification::NotificationExt;

#[derive(Clone)]
enum TrayAction {
    Start {
        project: String,
        profile: String,
        wait: bool,
    },
    Stop {
        project: String,
        profile: String,
    },
    Restart {
        project: String,
        profile: String,
    },
    CompileQuick {
        project: String,
        profile: String,
    },
    StopAll,
}

fn build_tray_menu(
    app: &AppHandle,
    snapshots: &[(String, ProfileStatus)],
    actions: &Mutex<HashMap<String, TrayAction>>,
) -> tauri::Result<Menu<tauri::Wry>> {
    let mut map = HashMap::new();
    let mut next_id = 0usize;
    let mut register = |act: TrayAction| -> String {
        let id = format!("tray_act:{next_id}");
        next_id += 1;
        map.insert(id.clone(), act);
        id
    };

    let mut builder = MenuBuilder::new(app);
    let show = MenuItem::with_id(app, "show", "显示 LifeCycle", true, None::<&str>)?;
    builder = builder.item(&show);

    let running_count = snapshots
        .iter()
        .filter(|(_, s)| matches!(s.state, State::Running | State::Starting))
        .count();

    if !snapshots.is_empty() {
        builder = builder.separator();
        for (project, s) in snapshots.iter().take(24) {
            let dot = match s.state {
                State::Running => "●",
                State::Starting | State::Stopping => "◐",
                State::Crashed => "✕",
                State::Idle => "○",
            };
            let svc = if s.service.is_empty() {
                &s.profile
            } else {
                &s.service
            };
            let env_suffix = if s.env_name.is_empty() || s.env_name == "default" {
                String::new()
            } else {
                format!(" ({})", s.env_name)
            };
            let compile_suffix = if s.compiling.is_some() {
                " [编译中]"
            } else {
                ""
            };
            let title = format!("{dot} {project} / {svc}{env_suffix}{compile_suffix}");

            let mut sub = SubmenuBuilder::new(app, title);
            if matches!(s.state, State::Running | State::Starting) {
                let stop_id = register(TrayAction::Stop {
                    project: project.clone(),
                    profile: s.profile.clone(),
                });
                let restart_id = register(TrayAction::Restart {
                    project: project.clone(),
                    profile: s.profile.clone(),
                });
                sub = sub
                    .item(&MenuItem::with_id(app, stop_id, "停止", true, None::<&str>)?)
                    .item(&MenuItem::with_id(
                        app,
                        restart_id,
                        "重启",
                        true,
                        None::<&str>,
                    )?);
            } else {
                let start_id = register(TrayAction::Start {
                    project: project.clone(),
                    profile: s.profile.clone(),
                    wait: true,
                });
                let fast_id = register(TrayAction::Start {
                    project: project.clone(),
                    profile: s.profile.clone(),
                    wait: false,
                });
                sub = sub
                    .item(&MenuItem::with_id(app, start_id, "启动", true, None::<&str>)?)
                    .item(&MenuItem::with_id(
                        app,
                        fast_id,
                        "快速启动",
                        true,
                        None::<&str>,
                    )?);
            }
            if s.compile_quick.is_some() {
                let compile_id = register(TrayAction::CompileQuick {
                    project: project.clone(),
                    profile: s.profile.clone(),
                });
                sub = sub.separator().item(&MenuItem::with_id(
                    app,
                    compile_id,
                    "快速编译",
                    s.compiling.is_none(),
                    None::<&str>,
                )?);
            }
            let submenu = sub.build()?;
            builder = builder.item(&submenu);
        }
        if running_count > 0 {
            let stop_all_id = register(TrayAction::StopAll);
            builder = builder.separator().item(&MenuItem::with_id(
                app,
                stop_all_id,
                format!("全部停止 ({running_count} 运行中)"),
                true,
                None::<&str>,
            )?);
        }
    }

    let quit = MenuItem::with_id(app, "quit", "退出", true, None::<&str>)?;
    builder = builder.separator().item(&quit);

    if let Ok(mut guard) = actions.lock() {
        *guard = map;
    }
    builder.build()
}

#[derive(Parser)]
#[command(name = "lifecycle", about = "LifeCycle 桌面 App")]
struct Cli {
    /// lifecycle.toml 路径，可多次指定
    #[arg(long = "config", short)]
    configs: Vec<PathBuf>,
    /// 扫描目录自动发现项目
    #[arg(long)]
    scan: Option<PathBuf>,
    /// 本地 API 端口
    #[arg(long, default_value_t = 39517)]
    port: u16,
    /// 以 MCP stdio 服务器运行（供 Claude / Cursor 等客户端拉起），不启动界面
    #[arg(long)]
    mcp_stdio: bool,
}

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "warn".into()),
        )
        .with_writer(std::io::stderr)
        .init();

    let cli = Cli::parse();
    let scan_dir = cli.scan.clone();
    let mut configs = cli.configs;
    if let Some(dir) = cli.scan {
        configs.extend(scan_projects(&dir));
    }
    if configs.is_empty() {
        if let Some(p) = lifecycle_core::yaml_config::resolve_project_config(std::path::Path::new(".")) {
            configs.push(p);
        }
    }
    if cli.mcp_stdio {
        let runtime = tokio::runtime::Runtime::new().expect("创建 tokio 运行时失败");
        if let Err(e) = runtime.block_on(lifecycle_mcp::serve_stdio(configs)) {
            eprintln!("MCP stdio 服务失败: {e}");
            std::process::exit(1);
        }
        return;
    }

    let ws = match Workspace::load_console(&configs) {
        Ok(ws) => Arc::new(ws),
        Err(e) => {
            eprintln!("加载项目失败: {e}");
            std::process::exit(1);
        }
    };
    let port = cli.port;

    tauri::Builder::default()
        .plugin(tauri_plugin_notification::init())
        .setup(move |app| {
            let handle = app.handle().clone();
            let ws_http = ws.clone();
            tauri::async_runtime::spawn(async move {
                if let Err(e) = lifecycle_http::serve(ws_http, port).await {
                    eprintln!("HTTP 服务失败: {e}");
                }
            });

            let tray_actions: Arc<Mutex<HashMap<String, TrayAction>>> =
                Arc::new(Mutex::new(HashMap::new()));
            let menu = build_tray_menu(&handle, &[], &tray_actions)?;
            let logo = tauri::image::Image::from_bytes(include_bytes!(
                "../icons/trayTemplate.png"
            ))?;
            let tray_actions_click = tray_actions.clone();
            let ws_tray = ws.clone();
            let tray = TrayIconBuilder::new()
                .icon(logo.clone())
                .icon_as_template(true)
                .menu(&menu)
                .show_menu_on_left_click(true)
                .on_menu_event(move |app, event| {
                    let id = event.id.as_ref();
                    if id == "show" {
                        if let Some(w) = app.get_webview_window("main") {
                            let _ = w.unminimize();
                            let _ = w.show();
                            let _ = w.set_focus();
                        }
                        return;
                    }
                    if id == "quit" {
                        app.exit(0);
                        return;
                    }
                    let act = tray_actions_click
                        .lock()
                        .ok()
                        .and_then(|m| m.get(id).cloned());
                    let Some(act) = act else { return };
                    let ws_run = ws_tray.clone();
                    let app_handle = app.clone();
                    tauri::async_runtime::spawn(async move {
                        let res: Result<(), String> = match act {
                            TrayAction::Start {
                                project,
                                profile,
                                wait,
                            } => match ws_run.engine(&project) {
                                Ok(eng) => eng
                                    .lock()
                                    .await
                                    .start(&profile, wait)
                                    .await
                                    .map(|_| ())
                                    .map_err(|e| format!("{project}/{profile} 启动失败：{e}")),
                                Err(e) => Err(e.to_string()),
                            },
                            TrayAction::Stop { project, profile } => match ws_run.engine(&project) {
                                Ok(eng) => eng
                                    .lock()
                                    .await
                                    .stop(&profile)
                                    .await
                                    .map(|_| ())
                                    .map_err(|e| format!("{project}/{profile} 停止失败：{e}")),
                                Err(e) => Err(e.to_string()),
                            },
                            TrayAction::Restart { project, profile } => {
                                match ws_run.engine(&project) {
                                    Ok(eng) => eng
                                        .lock()
                                        .await
                                        .restart(&profile, true)
                                        .await
                                        .map(|_| ())
                                        .map_err(|e| format!("{project}/{profile} 重启失败：{e}")),
                                    Err(e) => Err(e.to_string()),
                                }
                            }
                            TrayAction::CompileQuick { project, profile } => {
                                match ws_run.engine(&project) {
                                    Ok(eng) => {
                                        let run = {
                                            eng.lock().await.compile_begin(
                                                &profile,
                                                CompileKind::Quick,
                                                &[],
                                                Arc::new(tokio::sync::Notify::new()),
                                            )
                                        };
                                        match run {
                                            Ok(mut r) => {
                                                match lifecycle_core::engine::Engine::compile_wait(
                                                    &mut r,
                                                )
                                                .await
                                                {
                                                    Ok(out) => {
                                                        match eng.lock().await.compile_end(r, out) {
                                                            Ok(b) if !b.success => Err(format!(
                                                                "{project}/{profile} 编译失败（{} 错误）",
                                                                b.errors.len()
                                                            )),
                                                            Ok(_) => Ok(()),
                                                            Err(e) => Err(e.to_string()),
                                                        }
                                                    }
                                                    Err(e) => {
                                                        eng.lock().await.compile_abort(r);
                                                        Err(e.to_string())
                                                    }
                                                }
                                            }
                                            Err(e) => Err(e.to_string()),
                                        }
                                    }
                                    Err(e) => Err(e.to_string()),
                                }
                            }
                            TrayAction::StopAll => {
                                for name in ws_run.names() {
                                    let Ok(eng) = ws_run.engine(&name) else { continue };
                                    let mut guard = eng.lock().await;
                                    let Ok(list) = guard.list() else { continue };
                                    for s in list {
                                        if matches!(s.state, State::Running | State::Starting) {
                                            let _ = guard.stop(&s.profile).await;
                                        }
                                    }
                                }
                                Ok(())
                            }
                        };
                        if let Err(msg) = res {
                            let _ = app_handle
                                .notification()
                                .builder()
                                .title("LifeCycle 快捷操作失败")
                                .body(msg)
                                .show();
                        }
                    });
                })
                .build(app)?;

            // 自动发现：扫描目录中的项目已加载，提示用户确认导入。
            if let Some(dir) = scan_dir.clone() {
                let found = scan_projects(&dir);
                if !found.is_empty() {
                    let names: Vec<String> = found
                        .iter()
                        .filter_map(|p| {
                            lifecycle_core::Config::load(p)
                                .ok()
                                .map(|c| c.project.name)
                        })
                        .collect();
                    let _ = handle
                        .notification()
                        .builder()
                        .title("LifeCycle：发现项目")
                        .body(format!("已导入 {} 个项目：{}", names.len(), names.join(", ")))
                        .show();
                }
            }

            // 孤儿清理：上次残留的死进程记录清掉，活着的孤儿提示用户。
            let ws_orphan = ws.clone();
            let handle_orphan = handle.clone();
            tauri::async_runtime::spawn(async move {
                for name in ws_orphan.names() {
                    let Ok(engine) = ws_orphan.engine(&name) else { continue };
                    let mut guard = engine.lock().await;
                    let Ok(statuses) = guard.list() else { continue };
                    for s in statuses {
                        match s.state {
                            lifecycle_core::process::State::Crashed => {
                                let _ = guard.stop(&s.profile).await;
                            }
                            lifecycle_core::process::State::Running
                            | lifecycle_core::process::State::Starting => {
                                let _ = handle_orphan
                                    .notification()
                                    .builder()
                                    .title("LifeCycle：发现残留进程")
                                    .body(format!(
                                        "{}/{} 仍在运行 (pid {:?})，已重新纳入管理",
                                        name, s.profile, s.pid
                                    ))
                                    .show();
                            }
                            _ => {}
                        }
                    }
                }
            });

            // 崩溃/编译失败通知 + 托盘运行计数 + 动态托盘服务快捷菜单。
            let ws_monitor = ws.clone();
            let tray_actions_mon = tray_actions.clone();
            tauri::async_runtime::spawn(async move {
                let mut prev: HashMap<String, (String, Option<u64>, bool)> = HashMap::new();
                let mut prev_running: Option<usize> = None;
                let mut prev_menu_sig = String::new();
                let mut first = true;
                loop {
                    if !first {
                        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                    }
                    first = false;
                    let notifications_on = std::fs::read_to_string(
                        dirs_settings_path(),
                    )
                    .ok()
                    .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
                    .and_then(|v| v.get("notifications").and_then(|n| n.as_bool()))
                    .unwrap_or(true);

                    let mut running = 0usize;
                    let mut snapshots: Vec<(String, ProfileStatus)> = Vec::new();
                    let mut menu_sig = String::new();
                    for name in ws_monitor.names() {
                        let Ok(engine) = ws_monitor.engine(&name) else { continue };
                        let Ok(statuses) = engine.lock().await.list() else { continue };
                        for s in statuses {
                            let key = format!("{}/{}", name, s.profile);
                            let state = format!("{:?}", s.state);
                            if state == "Running" || state == "Starting" {
                                running += 1;
                            }
                            menu_sig.push_str(&format!(
                                "{}|{}|{}|{}|{}|{}|{};",
                                name,
                                s.profile,
                                s.service,
                                s.env_name,
                                state,
                                s.compiling.is_some(),
                                s.compile_quick.is_some(),
                            ));
                            let build_ts = s.last_build.as_ref().map(|b| b.finished_at_ms);
                            let build_ok = s.last_build.as_ref().map(|b| b.success).unwrap_or(true);
                            let err_count = s.last_build.as_ref().map(|b| b.error_count).unwrap_or(0);
                            if let Some((prev_state, prev_ts, _)) = prev.get(&key) {
                                if notifications_on {
                                    if state == "Crashed" && prev_state != "Crashed" {
                                        let _ = handle
                                            .notification()
                                            .builder()
                                            .title("LifeCycle：进程崩溃")
                                            .body(format!("{key} 意外退出"))
                                            .show();
                                    }
                                    if build_ts != *prev_ts && !build_ok {
                                        let _ = handle
                                            .notification()
                                            .builder()
                                            .title("LifeCycle：编译失败")
                                            .body(format!("{key} 有 {err_count} 个错误"))
                                            .show();
                                    }
                                }
                            }
                            prev.insert(key, (state, build_ts, build_ok));
                            snapshots.push((name.clone(), s));
                        }
                    }
                    if menu_sig != prev_menu_sig {
                        if let Ok(new_menu) = build_tray_menu(&handle, &snapshots, &tray_actions_mon) {
                            let _ = tray.set_menu(Some(new_menu));
                            prev_menu_sig = menu_sig;
                        }
                    }
                    // 运行中只显 ▶n（更窄、信息更直接），全部停止时回落到 logo。
                    if prev_running != Some(running) {
                        match (prev_running.unwrap_or(0) > 0, running > 0) {
                            (false, true) => {
                                let _ = tray.set_icon(None);
                            }
                            (true, false) => {
                                let _ = tray.set_icon(Some(logo.clone()));
                                let _ = tray.set_icon_as_template(true);
                            }
                            _ => {}
                        }
                        let _ = tray.set_title(if running > 0 {
                            Some(format!("▶{running}"))
                        } else {
                            None
                        });
                        prev_running = Some(running);
                    }
                }
            });

            Ok(())
        })
        .on_window_event(|window, event| {
            // 关闭按钮 = 隐藏到后台/托盘，进程与编译不受影响。
            if let WindowEvent::CloseRequested { api, .. } = event {
                let _ = window.hide();
                api.prevent_close();
            }
        })
        .build(tauri::generate_context!())
        .expect("启动 LifeCycle 失败")
        .run(|app, event| {
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen {
                has_visible_windows,
                ..
            } = event
            {
                if !has_visible_windows {
                    if let Some(w) = app.get_webview_window("main") {
                        let _ = w.unminimize();
                        let _ = w.show();
                        let _ = w.set_focus();
                    }
                }
            }
            let _ = (app, event);
        });
}

fn dirs_settings_path() -> PathBuf {
    std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."))
        .join(".lifecycle")
        .join("settings.json")
}