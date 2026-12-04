//! XDM — a professional download manager.

pub mod analysis;
#[cfg(target_os = "android")]
pub mod android;
pub mod browser;
pub mod commands;
pub mod core;
pub mod db;
pub mod engine;
pub mod ipc;
pub mod license;
pub mod media;
pub mod model;
pub mod net;
pub mod platform;
pub mod queue;
pub mod selftest;
pub mod startup;
pub mod testserver;
pub mod torrent;
pub mod torrents;
pub mod util;
pub mod ytdlp;

use crate::core::RunMode;
use commands::AppState;

use std::time::Duration;
use tauri::{Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

fn parse_mode(args: &[String]) -> RunMode {
    let arg_after = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).map(std::path::PathBuf::from);
    if let Some(p) = arg_after("--self-test") {
        return RunMode::SelfTest(p);
    }
    if let Some(p) = arg_after("--screenshot") {
        return RunMode::Screenshot(p);
    }
    RunMode::Normal
}

fn absolutize(p: std::path::PathBuf) -> std::path::PathBuf {
    if p.is_absolute() {
        p
    } else {
        std::env::current_dir().unwrap_or_default().join(p)
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    startup::install_panic_logger();
    let args: Vec<String> = std::env::args().collect();
    if ipc::is_native_host_invocation(&args) {
        std::process::exit(ipc::run_native_host());
    }
    if args.iter().any(|a| a == "--register-native-hosts") {
        let done = browser::register_all(&ipc::default_data_dir());
        println!("Registered XDM with: {}", if done.is_empty() { "no browsers found".to_string() } else { done.join(", ") });
        return;
    }
    let mode = match parse_mode(&args) {
        RunMode::SelfTest(p) => RunMode::SelfTest(absolutize(p)),
        RunMode::Screenshot(p) => RunMode::Screenshot(absolutize(p)),
        m => m,
    };
    let background = args.iter().any(|a| a == "--background");
    let test = mode.is_test();
    let data_dir = if test { std::env::temp_dir().join(format!("xdm-test-{}", uuid::Uuid::new_v4())) } else { ipc::default_data_dir() };

    #[allow(unused_mut)]
    let mut builder = tauri::Builder::default();
    #[cfg(desktop)]
    {
        if !test {
            builder = builder.plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.show();
                    let _ = w.unminimize();
                    let _ = w.set_focus();
                }
            }));
        }
        builder = builder
            .plugin(tauri_plugin_process::init())
            .plugin(tauri_plugin_updater::Builder::new().build())
            .plugin(tauri_plugin_autostart::init(tauri_plugin_autostart::MacosLauncher::LaunchAgent, Some(vec!["--background"])));
    }
    #[cfg(target_os = "android")]
    {
        builder = builder.plugin(android::plugin());
    }
    let mode2 = mode.clone();
    let app = builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .invoke_handler(tauri::generate_handler![
            commands::snapshot,
            commands::analyze,
            commands::add_download,
            commands::add_media,
            commands::add_playlist,
            commands::ytdlp_status,
            commands::ytdlp_install,
            commands::check_duplicate,
            commands::start_download,
            commands::pause_download,
            commands::delete_download,
            commands::start_all,
            commands::pause_all,
            commands::set_download_queue,
            commands::rename_download,
            commands::download_detail,
            commands::reveal_download,
            commands::open_download,
            commands::torrent_add,
            commands::torrent_pause,
            commands::torrent_resume,
            commands::torrent_remove,
            commands::torrent_seed,
            commands::detections_clear,
            commands::open_external,
            commands::selftest_torrent,
            commands::selftest_detect,
            commands::selftest_ytdlp_stub,
            commands::reveal_path,
            commands::create_magnet,
            commands::export_torrent,
            commands::get_settings,
            commands::save_settings,
            commands::list_queues,
            commands::save_queue,
            commands::delete_queue,
            commands::start_queue,
            commands::stop_queue,
            commands::net_interfaces,
            commands::set_network_mode,
            commands::usage_report,
            commands::export_report,
            commands::license_activate,
            commands::license_transfer,
            commands::license_trial,
            commands::license_validate,
            commands::license_deactivate,
            commands::license_history,
            commands::license_saved_key,
            commands::browser_statuses,
            commands::browser_register,
            commands::browser_unregister,
            commands::open_extensions_page,
            commands::extension_folder,
            commands::tools_status,
            commands::app_info,
            commands::selftest_env,
            commands::selftest_license_checks,
            commands::selftest_probe,
            commands::selftest_finish,
            commands::screenshot_ready,
            commands::platform_info,
            commands::take_shared_links,
        ])
        .setup(move |app| {
            // A phone app has no command line and no home folder: Android says where the
            // app's data, its programs and the shared Download folder are.
            #[cfg(target_os = "android")]
            let data_dir = {
                let _ = &data_dir;
                android::init(app.handle())?
            };
            let resource_dir = app.path().resource_dir().ok();
            let (core, notice) = startup::open_core(data_dir.clone(), resource_dir, mode2.clone())?;
            *core.startup_notice.lock().unwrap() = notice;
            core.license.set_server_url(&core.settings().license_server_url);
            {
                let h = app.handle().clone();
                core.set_notifier(Box::new(move |title, body| {
                    use tauri_plugin_notification::NotificationExt;
                    let _ = h.notification().builder().title(title).body(body).show();
                }));
                let h = app.handle().clone();
                core.set_emitter(Box::new(move |name, payload| {
                    if matches!(name, "external-add" | "show-window") {
                        if let Some(w) = h.get_webview_window("main") {
                            let _ = w.show();
                            let _ = w.set_focus();
                        }
                    }
                    let _ = h.emit(name, payload);
                }));
            }
            app.manage(AppState { core: core.clone() });

            #[cfg(target_os = "macos")]
            if mode2.is_test() {
                app.set_activation_policy(tauri::ActivationPolicy::Accessory);
            }
            #[allow(unused_mut)]
            let mut wb = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()));
            #[cfg(desktop)]
            {
                wb = wb.title("XDM").inner_size(1280.0, 800.0).min_inner_size(980.0, 620.0).focused(!mode2.is_test()).visible(!background || mode2.is_test());
            }
            let _ = background;
            #[cfg(target_os = "macos")]
            {
                wb = wb.title_bar_style(tauri::TitleBarStyle::Overlay).hidden_title(true);
            }
            #[cfg(target_os = "windows")]
            if mode2.is_test() {
                wb = wb.always_on_bottom(true);
            }
            wb.build()?;

            // Background services.
            let c = core.clone();
            tauri::async_runtime::spawn(async move {
                let mut n = 0u64;
                loop {
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    n += 1;
                    c.tick(n % 4 == 0);
                    if n % 4 == 0 {
                        c.scheduler_tick();
                    }
                    if n % 120 == 0 {
                        c.license.touch_clock(&c.db);
                    }
                }
            });
            let c = core.clone();
            tauri::async_runtime::spawn(async move {
                if let Err(e) = ipc::start_server(c.clone()).await {
                    eprintln!("browser connection unavailable: {e}");
                }
            });
            #[cfg(desktop)]
            {
                let c = core.clone();
                tauri::async_runtime::spawn(async move {
                    if let Err(e) = ipc::start_bootstrap(c).await {
                        eprintln!("extension auto-connect unavailable: {e}");
                    }
                });
            }
            let c = core.clone();
            let is_test = mode2.is_test();
            tauri::async_runtime::spawn(async move {
                c.net.probe_latency().await;
                if is_test {
                    return;
                }
                let mut k = 0u64;
                loop {
                    tokio::time::sleep(Duration::from_secs(60)).await;
                    k += 1;
                    c.net.probe_latency().await;
                    if k % 360 == 1 {
                        let _ = c.license.validate(&c.db).await;
                    }
                }
            });
            #[cfg(target_os = "android")]
            android::start_sync_loop(app.handle().clone(), core.clone());
            match &mode2 {
                RunMode::Normal => {
                    // Zero-configuration browser integration: register with every browser on
                    // this computer now, then keep looking, so a browser installed while XDM
                    // is open is connected too.
                    // (Desktop browsers only; Android has no browser extensions to register with.)
                    #[cfg(desktop)]
                    {
                        let dd = core.paths.data_dir.clone();
                        ipc::write_host_prefs(&dd, core.settings().browser_autostart);
                        std::thread::spawn(move || {
                            browser::register_all(&dd);
                            loop {
                                std::thread::sleep(Duration::from_secs(120));
                                browser::register_missing(&dd);
                            }
                        });
                    }
                    let c = core.clone();
                    tauri::async_runtime::spawn(async move {
                        let _ = c.license.validate(&c.db).await;
                        c.dispatch();
                    });
                }
                RunMode::SelfTest(path) => {
                    let p = path.clone();
                    let h = app.handle().clone();
                    tauri::async_runtime::spawn(async move {
                        tokio::time::sleep(Duration::from_secs(300)).await;
                        let out = serde_json::json!({"version": 1, "steps": [{"step": "act", "passed": false, "detail": "The self-test didn't finish within 5 minutes."}]});
                        let _ = std::fs::write(&p, out.to_string());
                        h.exit(2);
                    });
                }
                RunMode::Screenshot(_) => {
                    let c = core.clone();
                    tauri::async_runtime::spawn(async move {
                        if let Err(e) = selftest::seed_screenshot(&c).await {
                            eprintln!("screenshot setup: {e}");
                        }
                        c.emit("screenshot-seeded", serde_json::json!({}));
                    });
                    let h = app.handle().clone();
                    tauri::async_runtime::spawn(async move {
                        tokio::time::sleep(Duration::from_secs(90)).await;
                        h.exit(3);
                    });
                }
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while starting XDM");

    #[cfg_attr(not(target_os = "macos"), allow(unused_variables))]
    app.run(move |handle, event| {
        // Started in the background (at login, or by a browser), the window stays hidden
        // until it is asked for: clicking the Dock icon is asking.
        #[cfg(target_os = "macos")]
        if let tauri::RunEvent::Reopen { .. } = event {
            if let Some(w) = handle.get_webview_window("main") {
                let _ = w.show();
                let _ = w.unminimize();
                let _ = w.set_focus();
            }
        }
        if let tauri::RunEvent::Exit = event {
            if let Some(st) = handle.try_state::<AppState>() {
                st.core.shutdown();
                ipc::remove_ipc_file(&st.core.paths.data_dir);
                if st.core.mode.is_test() {
                    let _ = std::fs::remove_dir_all(&st.core.paths.data_dir);
                }
            }
        }
    });
    let _ = mode;
}
