#![cfg_attr(
    all(not(debug_assertions), target_os = "windows"),
    windows_subsystem = "windows"
)]

//! `AeroNote` desktop GPUI application, native system tray, single-instance IPC,
//! and official MCP server CLI entrypoint.

mod assets;
mod autostart;
mod cli;
mod hyprland;
mod markdown;
mod store;
mod theme;
mod tray;
mod update;
mod views;
mod windows;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use aeronote_app::{
    AeroNoteEngine, IpcRequest, IpcResponse, IpcServer, default_ipc_endpoint, default_vault_dir,
    send_ipc_request,
};
use clap::Parser;
use gpui::{App, AppContext, MenuItem, QuitMode};
use serde_json::json;
use tracing::{error, info, warn};
use tracing_subscriber::EnvFilter;

use crate::assets::{OrbitAssets, register_bundled_fonts};
use crate::cli::{Cli, Command};
use crate::store::{AppStore, AsyncUiEvent, spawn_store_pump};
use crate::theme::apply_palette;
use crate::tray::{
    TrayLockVault, TrayNewNote, TrayOpenExpanded, TrayQuit, TraySyncNow, TrayToggle, install_tray,
};
use crate::windows::WindowController;

fn resolve_ipc_endpoint() -> PathBuf {
    std::env::var_os("AERONOTE_IPC_SOCKET")
        .filter(|v| !v.is_empty())
        .map_or_else(default_ipc_endpoint, PathBuf::from)
}

fn init_tracing() {
    // Always log to stderr so `aeronote mcp --stdio` never corrupts JSON-RPC on stdout.
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("aeronote=info,aeronote_sync=warn,warn"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_target(false)
        .try_init();
}

fn main() -> ExitCode {
    init_tracing();

    let cli = Cli::parse();
    let vault_path = cli.vault.unwrap_or_else(default_vault_dir);
    let ipc_endpoint = resolve_ipc_endpoint();

    let Ok(runtime) = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    else {
        error!("failed to create Tokio runtime");
        return ExitCode::FAILURE;
    };

    match cli.command {
        Some(Command::Mcp { stdio, http, port }) => {
            let code = run_mcp_command(&runtime, vault_path, ipc_endpoint, stdio, http, port);
            runtime.shutdown_timeout(Duration::from_millis(250));
            code
        }
        Some(Command::Toggle { expanded }) => {
            // Fast path: toggle the already-running AeroNote desktop instance over local IPC.
            let toggled = runtime.block_on(async {
                tokio::time::timeout(
                    Duration::from_millis(500),
                    send_ipc_request(&ipc_endpoint, &IpcRequest::Toggle { expanded }),
                )
                .await
            });
            if matches!(toggled, Ok(Ok(IpcResponse::Ok { .. }))) {
                return ExitCode::SUCCESS;
            }
            // No running instance yet - launch directly into the requested surface.
            run_desktop_gui(runtime, &vault_path, ipc_endpoint, expanded, false)
        }
        None => {
            let expanded = cli.expanded;
            // Single-instance check: focus/show existing instance instead of spawning a duplicate.
            let req = if cli.background {
                IpcRequest::Ping
            } else {
                IpcRequest::Show { expanded }
            };
            let existing = runtime.block_on(async {
                tokio::time::timeout(
                    Duration::from_millis(400),
                    send_ipc_request(&ipc_endpoint, &req),
                )
                .await
            });
            if matches!(existing, Ok(Ok(IpcResponse::Ok { .. }))) {
                return ExitCode::SUCCESS;
            }
            run_desktop_gui(runtime, &vault_path, ipc_endpoint, expanded, cli.background)
        }
    }
}

fn run_mcp_command(
    runtime: &tokio::runtime::Runtime,
    vault_path: PathBuf,
    ipc_endpoint: PathBuf,
    stdio_flag: bool,
    http_flag: bool,
    port_override: Option<u16>,
) -> ExitCode {
    let run_stdio = stdio_flag || !http_flag;
    let result = runtime.block_on(async move {
        let mut http_handle = None;
        if http_flag {
            let engine = AeroNoteEngine::open(&vault_path)?;
            let settings = engine.settings()?;
            let port = port_override.unwrap_or(settings.mcp_http_port);
            let token = settings.mcp_http_token;
            let handle = aeronote_mcp::start_http_server(engine, port, token).await?;
            info!(
                endpoint = %handle.endpoint_url(),
                "AeroNote MCP Streamable HTTP listening on loopback"
            );
            http_handle = Some(handle);
        }

        let res = if run_stdio {
            aeronote_mcp::serve_stdio(vault_path, ipc_endpoint).await
        } else {
            let _ = tokio::signal::ctrl_c().await;
            Ok(())
        };

        if let Some(handle) = http_handle {
            handle.shutdown().await;
        }
        res
    });

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            error!("MCP server exited with error: {err}");
            ExitCode::FAILURE
        }
    }
}

#[allow(clippy::too_many_lines)]
fn run_desktop_gui(
    runtime: tokio::runtime::Runtime,
    vault_path: &Path,
    ipc_endpoint: PathBuf,
    open_expanded: bool,
    start_background: bool,
) -> ExitCode {
    let tokio_handle = runtime.handle().clone();

    // Enter Tokio runtime before opening AeroNoteEngine so `notify` watcher and
    // Private Vault auto-lock watchdog spawn onto the runtime cleanly.
    let engine = {
        let _guard = runtime.enter();
        match AeroNoteEngine::open(vault_path) {
            Ok(engine) => engine,
            Err(err) => {
                error!(
                    vault = %vault_path.display(),
                    "failed to open AeroNote vault: {err}"
                );
                return ExitCode::FAILURE;
            }
        }
    };

    let (async_tx, async_rx) = tokio::sync::mpsc::unbounded_channel::<AsyncUiEvent>();

    // Bind single-instance local IPC server (`aeronote toggle`, `aeronote mcp --stdio`).
    let engine_ipc = engine.clone();
    let tx_ipc = async_tx.clone();
    let endpoint_ipc = ipc_endpoint;
    tokio_handle.spawn(async move {
        match IpcServer::bind(&endpoint_ipc).await {
            Ok(server) => {
                info!(socket = %server.endpoint().display(), "AeroNote IPC listener ready");
                loop {
                    let eng = engine_ipc.clone();
                    let tx = tx_ipc.clone();
                    let accept_res = server
                        .accept_one(move |req| async move {
                            match req {
                                IpcRequest::Ping => IpcResponse::Ok {
                                    payload: json!({
                                        "pong": true,
                                        "vault_path": eng.vault_path().display().to_string(),
                                    }),
                                },
                                IpcRequest::Toggle { expanded } => {
                                    let _ = tx.send(AsyncUiEvent::IpcToggle { expanded });
                                    IpcResponse::Ok {
                                        payload: json!({ "toggled": true, "expanded": expanded }),
                                    }
                                }
                                IpcRequest::Show { expanded } => {
                                    let _ = tx.send(AsyncUiEvent::IpcShow { expanded });
                                    IpcResponse::Ok {
                                        payload: json!({ "shown": true, "expanded": expanded }),
                                    }
                                }
                                IpcRequest::Hide => {
                                    let _ = tx.send(AsyncUiEvent::IpcHide);
                                    IpcResponse::Ok {
                                        payload: json!({ "hidden": true }),
                                    }
                                }
                                IpcRequest::McpForward { action, params } => {
                                    aeronote_mcp::handle_ipc_mcp_forward(&eng, &action, params)
                                }
                            }
                        })
                        .await;
                    if let Err(err) = accept_res {
                        warn!("IPC accept error: {err}");
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                }
            }
            Err(err) => {
                warn!("unable to bind single-instance IPC socket: {err}");
            }
        }
    });

    let engine_shutdown = engine.clone();

    // Ensure host OS startup registration and Hyprland expanded-window pin preference match settings.
    if let Ok(settings) = engine.settings() {
        hyprland::set_expanded_pinned_preference(settings.pin_expanded_window);
        if let Err(err) = autostart::sync_startup_registration(settings.start_on_startup) {
            warn!("failed to synchronize startup autostart registration: {err}");
        }
    }

    // Install and watch Hyprland 0.55+/0.57+ dynamic floating/tray-popover Lua window rules.
    hyprland::spawn_rule_watcher(&tokio_handle);

    // Keep the process alive in the system tray when windows are closed or swapped.
    let app = gpui_platform::application()
        .with_assets(OrbitAssets)
        .with_quit_mode(QuitMode::Explicit);

    app.run(move |cx: &mut App| {
        gpui_component::init(cx);
        register_bundled_fonts(cx);

        let store =
            cx.new(|_| AppStore::new(engine.clone(), tokio_handle.clone(), async_tx.clone()));
        apply_palette(store.read(cx).is_dark(), &store.read(cx).theme(), cx);
        WindowController::init(store.clone(), cx);

        // Bind global system tray actions
        cx.on_action(|_: &TrayToggle, cx| {
            WindowController::toggle(false, true, cx);
        });
        cx.on_action(|_: &TrayOpenExpanded, cx| {
            WindowController::show_expanded(cx);
        });
        let store_new = store.clone();
        cx.on_action(move |_: &TrayNewNote, cx| {
            store_new.update(cx, |s, cx| s.create_note(s.in_vault, cx));
            WindowController::show_for_new_note(cx);
        });
        let store_sync = store.clone();
        cx.on_action(move |_: &TraySyncNow, cx| {
            store_sync.update(cx, AppStore::sync_all_paired_peers);
        });
        let store_lock = store.clone();
        cx.on_action(move |_: &TrayLockVault, cx| {
            store_lock.update(cx, AppStore::lock_vault);
        });
        let store_quit = store.clone();
        let engine_quit = engine.clone();
        cx.on_action(move |_: &TrayQuit, cx| {
            store_quit.update(cx, |s, _| {
                s.finalize_leaving_active_note();
                s.stop_all_background_services();
            });
            engine_quit.shutdown();
            cx.quit();
        });

        // Install native OS system tray (`StatusNotifierItem` on Linux, `Shell_NotifyIconW` on Windows).
        let store_tray = store.clone();
        let initial_theme = store.read(cx).theme();
        let tray_ok = install_tray(&initial_theme, cx, move |cx| {
            let vault_unlocked = store_tray.read(cx).vault_unlocked;
            let mut items = vec![
                MenuItem::action("Toggle AeroNote", TrayToggle),
                MenuItem::action("Open expanded window", TrayOpenExpanded),
                MenuItem::action("New Note", TrayNewNote),
                MenuItem::separator(),
                MenuItem::action("Sync Devices Now", TraySyncNow),
            ];
            if vault_unlocked {
                items.push(MenuItem::action("Lock Private Notes", TrayLockVault));
            }
            items.push(MenuItem::separator());
            items.push(MenuItem::action("Quit AeroNote", TrayQuit));
            items
        });

        // Pump EngineEvents, background LAN/MCP async events, 1s timer, and IPC commands.
        spawn_store_pump(
            &store,
            async_rx,
            |expanded, cx| WindowController::toggle(expanded, false, cx),
            WindowController::show,
            WindowController::hide_all,
            cx,
        );

        // Start user-configured background LAN sync / loopback MCP HTTP services.
        store.update(cx, |s, _| s.start_configured_services());

        // Open initial window unless launched explicitly with `--background` and tray is available.
        if !start_background || !tray_ok {
            WindowController::show(open_expanded, cx);
        }
    });

    runtime.block_on(async {
        let _ =
            tokio::time::timeout(Duration::from_millis(500), engine_shutdown.stop_lan_sync()).await;
    });
    engine_shutdown.shutdown();
    runtime.shutdown_timeout(Duration::from_millis(250));
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use aeronote_app::crypto::KdfParams;
    use aeronote_app::{AeroNoteEngine, CreateNoteRequest, EngineOptions};
    use aeronote_domain::DeviceKind;
    use gpui::{AppContext, AssetSource, TestAppContext, VisualTestContext, px, size};
    use gpui_component::Root;

    use crate::assets::OrbitAssets;
    use crate::store::{AppStore, AsyncUiEvent, EditorViewMode, NavDestination, NoteTab};
    use crate::theme::{OrbitTheme, sync_gpui_component_theme};
    use crate::tray::rasterize_aeronote_tray_icon;
    use crate::views::compact::CompactView;
    use crate::views::expanded::ExpandedView;
    use crate::windows::{COMPACT_HEIGHT, COMPACT_WIDTH, EXPANDED_HEIGHT, EXPANDED_WIDTH};

    fn test_engine(dir: &std::path::Path) -> AeroNoteEngine {
        AeroNoteEngine::open_with_options(&EngineOptions {
            vault_path: dir.to_path_buf(),
            device_kind: DeviceKind::Desktop,
            enable_watcher: false,
            enable_auto_lock: false,
            kdf_params: KdfParams {
                argon2_version: 0x13,
                memory_kib: 1_024,
                time_cost: 1,
                parallelism: 1,
            },
        })
        .expect("open test engine")
    }

    #[test]
    fn orbit_assets_loads_mark_and_canonical_icons() {
        let mark_bytes = OrbitAssets
            .load("icons/aeronote-mark.svg")
            .expect("load mark")
            .expect("mark exists");
        let mark_svg = std::str::from_utf8(&mark_bytes).expect("utf8");
        assert!(mark_svg.contains(r#"fill="currentColor""#));
        assert!(mark_svg.contains("M6 48Q4 40 12 38L17 36 27 93Z"));

        let all = OrbitAssets.list("icons").expect("list icons");
        assert!(all.len() >= 55);
        for name in [
            "grid",
            "grid-filled",
            "lock",
            "lock-filled",
            "unlock",
            "unlock-filled",
            "wifi",
            "mcp",
            "mcp-filled",
            "settings",
            "settings-filled",
            "expand",
            "collapse",
            "minus",
            "plus",
            "pin",
            "pin-filled",
            "trash",
            "down",
        ] {
            let path = format!("icons/{name}.svg");
            let bytes = OrbitAssets
                .load(&path)
                .expect("load icon")
                .expect("icon present");
            let svg = std::str::from_utf8(&bytes).expect("utf8");
            assert!(svg.contains("<svg"), "missing <svg> in {path}");

            let padded_path = format!("icons-padded/{name}.svg");
            let padded_bytes = OrbitAssets
                .load(&padded_path)
                .expect("load padded icon")
                .expect("padded icon present");
            let padded_svg = std::str::from_utf8(&padded_bytes).expect("utf8");
            assert!(
                padded_svg.contains(r#"viewBox="-720 -720 2400 2400""#),
                "missing expanded viewBox in {padded_path}"
            );
        }
    }

    #[test]
    fn orbit_theme_and_tray_icon_integrity() {
        let light = OrbitTheme::light();
        let dark = OrbitTheme::dark();
        assert_ne!(light.surface, dark.surface);
        assert_ne!(light.tile(0), light.tile(1));
        assert_ne!(dark.tile(2), dark.tile(3));
        assert_eq!(light.tag_fg("linux"), light.tag_teal);
        assert_eq!(dark.tag_fg("travel"), dark.tag_blue);

        assert!(rasterize_aeronote_tray_icon().is_ok());
        assert!(crate::tray::rasterize_aeronote_tray_icon_rgb((0xff, 0x55, 0x48)).is_ok());
    }

    #[test]
    fn sync_nav_tooltip_explains_sync_status() {
        use aeronote_domain::{DeviceKind, PeerId, PeerInfo, SyncState};

        let offline = PeerInfo {
            id: PeerId::new("peer-1".to_owned()).expect("id"),
            name: "Pebble Panda".to_owned(),
            device_kind: DeviceKind::Mobile,
            paired: true,
            online: false,
            local_ip: None,
            paired_at: None,
            last_synced_at: None,
        };
        let mut online = offline.clone();
        online.online = true;

        assert_eq!(
            crate::views::sync_nav_tooltip(false, &SyncState::Idle, &[]),
            "Sync · Off"
        );
        assert_eq!(
            crate::views::sync_nav_tooltip(true, &SyncState::Idle, std::slice::from_ref(&offline)),
            "Sync · Ready"
        );
        assert_eq!(
            crate::views::sync_nav_tooltip(true, &SyncState::Idle, std::slice::from_ref(&online)),
            "Sync · Pebble Panda online"
        );
        assert_eq!(
            crate::views::sync_nav_tooltip(
                true,
                &SyncState::Syncing {
                    peer_name: Some("Pebble Panda".to_owned()),
                },
                &[],
            ),
            "Sync · Syncing with Pebble Panda…"
        );
        assert_eq!(
            crate::views::sync_nav_tooltip(
                true,
                &SyncState::Error {
                    message: "incompatible sync protocol version".to_owned(),
                },
                &[],
            ),
            "Sync · Couldn't sync: incompatible sync protocol version"
        );
    }

    #[test]
    fn contextual_placeholders_and_labels_follow_active_scope() {
        use crate::store::NoteTab;

        assert_eq!(
            crate::views::search_placeholder(NoteTab::Active, false, None),
            "Search notes…"
        );
        assert_eq!(
            crate::views::search_placeholder(NoteTab::Archive, false, None),
            "Search archive…"
        );
        assert_eq!(
            crate::views::search_placeholder(NoteTab::Active, true, None),
            "Search private notes…"
        );
        assert_eq!(
            crate::views::search_placeholder(NoteTab::Archive, true, None),
            "Search private archive…"
        );
        assert_eq!(
            crate::views::search_placeholder(NoteTab::Active, false, Some("linux")),
            "Search in #linux…"
        );
        assert_eq!(
            crate::views::search_placeholder(NoteTab::Archive, true, Some("keys")),
            "Search private archive in #keys…"
        );
        assert_eq!(
            crate::views::body_placeholder(false),
            "What’s on your mind?"
        );
        assert_eq!(
            crate::views::body_placeholder(true),
            "Write something private…"
        );
        assert_eq!(
            crate::views::all_notes_filter_label(NoteTab::Active, true),
            "All private notes"
        );
        assert_eq!(
            crate::views::all_notes_filter_label(NoteTab::Archive, false),
            "All archived notes"
        );
    }

    #[gpui::test]
    fn matugen_guards_manual_dark_mode_toggle_and_preserves_distinct_tiles(
        cx: &mut TestAppContext,
    ) {
        let dir = tempfile::tempdir().expect("tempdir");
        let engine = test_engine(dir.path());
        engine
            .update_settings(|s| {
                s.matugen = true;
                s.theme_mode = aeronote_app::ThemeMode::Dark;
            })
            .expect("enable matugen");

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel::<AsyncUiEvent>();

        cx.update(|cx| {
            gpui_component::init(cx);
            sync_gpui_component_theme(true, cx);
        });

        let store = cx.new(|_| AppStore::new(engine.clone(), rt.handle().clone(), tx));
        let before_mode = store.read_with(cx, |s, _| s.settings.theme_mode);
        store.update(cx, AppStore::toggle_dark_mode);
        store.read_with(cx, |s, _| {
            assert!(
                s.settings.matugen,
                "toggle_dark_mode must not disable Dux Matugen while locked"
            );
            assert_eq!(s.settings.theme_mode, before_mode);
            let theme = s.theme();
            let expected = OrbitTheme::resolve(s.is_dark());
            for idx in [0u8, 64, 128, 192] {
                assert_eq!(
                    theme.tile(idx),
                    expected.tile(idx),
                    "note tiles must keep their dynamic OKLCH colors under Dux Matugen"
                );
            }
        });

        engine.shutdown();
    }

    #[gpui::test]
    fn expanded_tag_filter_never_crushes_search_input_and_compact_tooltip_never_overflows(
        cx: &mut TestAppContext,
    ) {
        let dir = tempfile::tempdir().expect("tempdir");
        let engine = test_engine(dir.path());
        engine
            .create_note(CreateNoteRequest {
                title: "Astra portfolio".to_owned(),
                content: "Notes for portfolio".to_owned(),
                tags: vec!["portfolio".to_owned(), "ideas".to_owned()],
                pinned: false,
                done: false,
                private: false,
            })
            .expect("create note");

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel::<AsyncUiEvent>();

        cx.update(|cx| {
            gpui_component::init(cx);
            sync_gpui_component_theme(true, cx);
        });

        let store = cx.new(|_| AppStore::new(engine.clone(), rt.handle().clone(), tx));
        store.update(cx, |s, cx| {
            s.set_tag_filter(Some("portfolio".to_owned()), cx);
        });

        let expanded = cx.open_window(size(px(EXPANDED_WIDTH), px(EXPANDED_HEIGHT)), |w, cx| {
            let view = cx.new(|cx| ExpandedView::new(store.clone(), w, cx));
            Root::new(view, w, cx)
        });
        let mut expanded_vcx = VisualTestContext::from_window(expanded.into(), cx);
        expanded_vcx.run_until_parked();

        let search_bounds = expanded_vcx
            .debug_bounds("expanded-search-pill")
            .expect("search pill bounds");
        let tag_bounds = expanded_vcx
            .debug_bounds("expanded-active-tag-chip")
            .expect("tag chip bounds");
        assert!(
            search_bounds.size.width >= px(200.0),
            "search bar must not shrink when a tag filter is active: {search_bounds:?}"
        );
        assert!(
            tag_bounds.left() > search_bounds.right(),
            "active tag chip must sit cleanly to the right of search: search={search_bounds:?}, tag={tag_bounds:?}"
        );

        // Verify long tooltips wrap inside the 396px Compact window without overflowing right edge.
        let _ = expanded.update(cx, |_, w, _| w.remove_window());
        store.update(cx, |s, cx| {
            let _ = s.engine.update_settings(|cfg| cfg.matugen = true);
            s.settings.matugen = true;
            s.set_nav(NavDestination::Settings, cx);
        });
        let compact = cx.open_window(size(px(COMPACT_WIDTH), px(COMPACT_HEIGHT)), |w, cx| {
            let view = cx.new(|cx| CompactView::new(store.clone(), w, cx));
            Root::new(view, w, cx)
        });
        let mut compact_vcx = VisualTestContext::from_window(compact.into(), cx);
        compact_vcx.run_until_parked();

        // Simulate hovering the disabled Dark mode switch on the right side of the 396px window.
        let switch_bounds = compact_vcx
            .debug_bounds("set-dark-sw")
            .expect("disabled dark switch bounds");
        compact_vcx.simulate_mouse_move(switch_bounds.center(), None, gpui::Modifiers::default());
        compact_vcx
            .background_executor
            .advance_clock(std::time::Duration::from_millis(400));
        compact_vcx.run_until_parked();

        let tip_bounds = compact_vcx
            .debug_bounds("orbit-tooltip-pill")
            .expect("disabled dark switch tooltip must appear on hover");
        assert!(
            tip_bounds.left() >= px(8.0) && tip_bounds.right() <= px(COMPACT_WIDTH - 8.0),
            "tooltip must stay strictly inside Compact bounds: {tip_bounds:?}"
        );
        assert!(
            tip_bounds.size.width <= px(282.0),
            "tooltip must respect max_w wrapping cap: {tip_bounds:?}"
        );

        engine.shutdown();
    }

    #[gpui::test]
    fn expanded_search_scales_only_with_window_width(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().expect("tempdir");
        let engine = test_engine(dir.path());
        let _note = engine
            .create_note(CreateNoteRequest {
                title: "Archived note".to_owned(),
                content: "Keep me archived while blurring search".to_owned(),
                tags: vec!["work".to_owned()],
                pinned: false,
                done: true,
                private: false,
            })
            .expect("create archived note");

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel::<AsyncUiEvent>();

        cx.update(|cx| {
            gpui_component::init(cx);
            sync_gpui_component_theme(true, cx);
        });

        let store = cx.new(|_| AppStore::new(engine.clone(), rt.handle().clone(), tx));
        store.update(cx, |s, cx| s.set_tab(NoteTab::Archive, cx));

        let default_win = cx.open_window(size(px(EXPANDED_WIDTH), px(EXPANDED_HEIGHT)), |w, cx| {
            let view = cx.new(|cx| ExpandedView::new(store.clone(), w, cx));
            Root::new(view, w, cx)
        });
        let mut default_vcx = VisualTestContext::from_window(default_win.into(), cx);
        default_vcx.run_until_parked();
        let default_bounds = default_vcx
            .debug_bounds("expanded-search-pill")
            .expect("default expanded search bounds");
        assert!(
            default_bounds.size.width >= px(260.0),
            "default Expanded search bar must give long contextual placeholders room: {default_bounds:?}"
        );
        let _ = default_win.update(cx, |_, w, _| w.remove_window());

        let wide_win = cx.open_window(size(px(1600.0), px(800.0)), |w, cx| {
            let view = cx.new(|cx| ExpandedView::new(store.clone(), w, cx));
            Root::new(view, w, cx)
        });
        let mut wide_vcx = VisualTestContext::from_window(wide_win.into(), cx);
        wide_vcx.run_until_parked();
        // Let the page itself finish entering before measuring focus changes.
        wide_vcx
            .background_executor
            .advance_clock(std::time::Duration::from_secs(1));
        wide_vcx.update(gpui::Window::simulate_next_frame);
        wide_vcx.run_until_parked();
        let rest_bounds = wide_vcx
            .debug_bounds("expanded-search-pill")
            .expect("wide resting search bounds");
        assert!(
            rest_bounds.size.width >= px(380.0),
            "wide Expanded search bar should grow naturally into open header space: {rest_bounds:?}"
        );

        let tools = wide_vcx.debug_bounds("expanded-shelf-tools");
        let check_stable = |view: &mut VisualTestContext| {
            for _ in 0..24 {
                view.background_executor
                    .advance_clock(std::time::Duration::from_millis(16));
                view.update(gpui::Window::simulate_next_frame);
                view.run_until_parked();
                assert_eq!(view.debug_bounds("expanded-search-pill"), Some(rest_bounds));
                assert_eq!(view.debug_bounds("expanded-shelf-tools"), tools);
            }
        };
        wide_vcx.simulate_keystrokes("ctrl-k");
        check_stable(&mut wide_vcx);
        wide_vcx.simulate_input("archived");
        check_stable(&mut wide_vcx);
        assert_eq!(
            store.read_with(cx, |s, _| s.search_query.clone()),
            "archived"
        );

        // Escape clears and blurs search without leaving Archive.
        wide_vcx.simulate_keystrokes("escape");
        check_stable(&mut wide_vcx);
        assert!(store.read_with(cx, |s, _| s.search_query.is_empty()));
        assert_eq!(store.read_with(cx, |s, _| s.tab), NoteTab::Archive);

        // Switching from populated Archive to empty Active must not vertically shift the AeroNote header.
        let populated_brand = wide_vcx
            .debug_bounds("expanded-brand-title")
            .expect("populated brand bounds");
        store.update(cx, |s, cx| s.set_tab(NoteTab::Active, cx));
        wide_vcx.run_until_parked();
        let empty_brand = wide_vcx
            .debug_bounds("expanded-brand-title")
            .expect("empty brand bounds");
        assert_eq!(
            populated_brand.origin, empty_brand.origin,
            "AeroNote header must not shift between populated and empty collections: populated={populated_brand:?}, empty={empty_brand:?}"
        );

        engine.shutdown();
    }

    #[gpui::test]
    fn expanded_search_bar_stays_stationary_across_active_and_archived(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().expect("tempdir");
        let engine = test_engine(dir.path());
        for (collection, done) in [("Active", false), ("Archived", true)] {
            for i in 0..5 {
                engine
                    .create_note(CreateNoteRequest {
                        title: format!("{collection} note {i}"),
                        content: "body".to_owned(),
                        tags: vec![],
                        pinned: false,
                        done,
                        private: false,
                    })
                    .expect("create test note");
            }
        }

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel::<AsyncUiEvent>();
        cx.update(|cx| {
            gpui_component::init(cx);
            sync_gpui_component_theme(true, cx);
        });
        let store = cx.new(|_| AppStore::new(engine.clone(), rt.handle().clone(), tx));

        for win_w in [
            crate::windows::EXPANDED_MIN_WIDTH,
            930.0,
            EXPANDED_WIDTH,
            1600.0,
        ] {
            let win = cx.open_window(size(px(win_w), px(EXPANDED_HEIGHT)), |w, cx| {
                let view = cx.new(|cx| ExpandedView::new(store.clone(), w, cx));
                Root::new(view, w, cx)
            });
            let mut vcx = VisualTestContext::from_window(win.into(), cx);
            store.update(cx, |s, cx| s.set_tab(NoteTab::Active, cx));
            vcx.run_until_parked();
            let active_bounds = vcx
                .debug_bounds("expanded-search-pill")
                .expect("active search bounds");
            let active_tools = vcx
                .debug_bounds("expanded-shelf-tools")
                .expect("active tools bounds");
            let active_chevrons = vcx
                .debug_bounds("expanded-shelf-chevrons")
                .expect("active chevrons bounds");
            assert!(
                active_tools.size.width >= px(72.)
                    && active_tools.right() <= active_chevrons.left()
            );
            store.update(cx, |s, cx| s.set_search_query("Active note 1".into(), cx));
            vcx.run_until_parked();
            assert_eq!(
                vcx.debug_bounds("expanded-search-pill"),
                Some(active_bounds)
            );
            store.update(cx, |s, cx| s.set_search_query(String::new(), cx));
            vcx.run_until_parked();

            store.update(cx, |s, cx| s.set_tab(NoteTab::Archive, cx));
            // Verify zero mid-spring wobble as well as final settled position.
            for _ in 0..10 {
                vcx.background_executor
                    .advance_clock(std::time::Duration::from_millis(16));
                vcx.run_until_parked();
                assert_eq!(
                    vcx.debug_bounds("expanded-search-pill"),
                    Some(active_bounds),
                    "search bar must not wobble mid-transition at width {win_w}"
                );
            }
            let archived_bounds = vcx
                .debug_bounds("expanded-search-pill")
                .expect("archived search bounds");
            let archived_tools = vcx
                .debug_bounds("expanded-shelf-tools")
                .expect("archived tools bounds");
            let archived_chevrons = vcx
                .debug_bounds("expanded-shelf-chevrons")
                .expect("archived chevrons bounds");

            assert_eq!(
                active_bounds, archived_bounds,
                "search bar must not move or resize between Active and Archived at width {win_w}: active={active_bounds:?}, archived={archived_bounds:?}"
            );
            assert_eq!(
                active_tools, archived_tools,
                "select and tag filter buttons must stay anchored next to search between Active and Archived at width {win_w}: active={active_tools:?}, archived={archived_tools:?}"
            );
            assert_eq!(
                active_chevrons, archived_chevrons,
                "shelf pagination chevrons must stay anchored between Active and Archived at width {win_w}: active={active_chevrons:?}, archived={archived_chevrons:?}"
            );
            let _ = win.update(cx, |_, w, _| w.remove_window());
        }

        engine.shutdown();
    }

    #[gpui::test]
    fn compact_and_expanded_share_single_store_without_state_loss(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().expect("tempdir");
        let engine = test_engine(dir.path());
        let note = engine
            .create_note(CreateNoteRequest {
                title: "Hyprland workspace rules".to_owned(),
                content: "Bind `aeronote toggle` to Super+N.\n- [ ] Verify layer-shell".to_owned(),
                tags: vec!["linux".to_owned(), "hyprland".to_owned()],
                pinned: true,
                done: false,
                private: false,
            })
            .expect("create note");

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel::<AsyncUiEvent>();

        cx.update(|cx| {
            gpui_component::init(cx);
            sync_gpui_component_theme(false, cx);
        });

        let store = cx.new(|_| AppStore::new(engine.clone(), rt.handle().clone(), tx));

        // 1. Mount Compact Tray Popover (396×550) and mutate shared state.
        let compact_handle =
            cx.open_window(size(px(COMPACT_WIDTH), px(COMPACT_HEIGHT)), |w, cx| {
                let view = cx.new(|cx| CompactView::new(store.clone(), w, cx));
                Root::new(view, w, cx)
            });
        let mut compact_vcx = VisualTestContext::from_window(compact_handle.into(), cx);
        compact_vcx.run_until_parked();

        store.update(&mut compact_vcx, |s, cx| {
            s.select_note(note.id(), true, cx);
            s.save_active_edits(
                Some("Hyprland workspace rules (edited)".to_owned()),
                Some("Edited inside Compact Popover\n- [x] Persisted across Expand".to_owned()),
                cx,
            );
            s.set_editor_mode(EditorViewMode::Preview, cx);
            s.set_search_query("Hyprland".to_owned(), cx);
            s.toggle_dark_mode(cx);
        });
        compact_vcx.run_until_parked();

        // 2. Close Compact and open Expanded window (1080×700) on the SAME Entity<AppStore>.
        let _ = compact_handle.update(cx, |_, window, _| window.remove_window());
        let expanded_handle =
            cx.open_window(size(px(EXPANDED_WIDTH), px(EXPANDED_HEIGHT)), |w, cx| {
                let view = cx.new(|cx| ExpandedView::new(store.clone(), w, cx));
                Root::new(view, w, cx)
            });
        let mut expanded_vcx = VisualTestContext::from_window(expanded_handle.into(), cx);
        expanded_vcx.run_until_parked();

        // Verify zero state loss across Compact -> Expanded transition.
        store.read_with(&expanded_vcx, |s, _| {
            assert_eq!(s.selected_note_id, Some(note.id()));
            assert_eq!(s.editor_mode, EditorViewMode::Preview);
            assert_eq!(s.search_query, "Hyprland");
            assert!(s.is_dark());
            let active = s.active_note.as_ref().expect("active note preserved");
            assert_eq!(
                active.frontmatter.title,
                "Hyprland workspace rules (edited)"
            );
            assert!(active.body.contains("Persisted across Expand"));
        });

        // Exercise every Expanded destination to guarantee clean rendering across all panels.
        for dest in [
            NavDestination::Sync,
            NavDestination::Mcp,
            NavDestination::Settings,
            NavDestination::Notes,
        ] {
            store.update(&mut expanded_vcx, |s, cx| s.set_nav(dest, cx));
            expanded_vcx.run_until_parked();
        }

        engine.shutdown();
    }

    #[gpui::test]
    #[allow(clippy::too_many_lines)]
    fn expanded_window_enforces_body_only_vertical_scrolling_invariant(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().expect("tempdir");
        let engine = test_engine(dir.path());

        let mut long_body = String::from("# Very Long Markdown Document\n\n");
        for i in 1..=180 {
            let _ = writeln!(
                long_body,
                "Paragraph line {i}: testing that Expanded chrome stays strictly pinned while only the body scrolls."
            );
        }
        let note = engine
            .create_note(CreateNoteRequest {
                title: "Scrolling Invariant Stress Test".to_owned(),
                content: long_body,
                tags: vec!["architecture".to_owned(), "orbit".to_owned()],
                pinned: false,
                done: false,
                private: false,
            })
            .expect("create long note");

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel::<AsyncUiEvent>();

        cx.update(|cx| {
            gpui_component::init(cx);
            sync_gpui_component_theme(false, cx);
        });

        let store = cx.new(|_| AppStore::new(engine.clone(), rt.handle().clone(), tx));
        let expanded_handle =
            cx.open_window(size(px(EXPANDED_WIDTH), px(EXPANDED_HEIGHT)), |w, cx| {
                let view = cx.new(|cx| ExpandedView::new(store.clone(), w, cx));
                Root::new(view, w, cx)
            });
        let mut vcx = VisualTestContext::from_window(expanded_handle.into(), cx);
        store.update(&mut vcx, |s, cx| {
            s.select_note(note.id(), false, cx);
            s.set_editor_mode(EditorViewMode::Edit, cx);
        });
        vcx.run_until_parked();

        // Check exact pixel geometry in Edit mode (pinned title header above rope Editor)
        // AND Preview mode (wrapping title header at top inside scrollable reading container).
        for mode in [EditorViewMode::Edit, EditorViewMode::Preview] {
            store.update(&mut vcx, |s, cx| s.set_editor_mode(mode, cx));
            vcx.run_until_parked();

            let rail = vcx
                .debug_bounds("expanded-orbit-rail")
                .expect("rail bounds");
            let shelf = vcx
                .debug_bounds("expanded-notes-shelf")
                .expect("shelf bounds");
            let inspector = vcx
                .debug_bounds("expanded-inspector")
                .expect("inspector bounds");
            let title = vcx
                .debug_bounds("expanded-title-header")
                .expect("title bounds");
            let body = vcx
                .debug_bounds("expanded-body-scroll")
                .expect("body scroll bounds");

            // 1. Rail stays pinned at exact 74px width & full window height.
            assert_eq!(rail.size.width, px(74.0));
            assert!(rail.bottom() <= px(EXPANDED_HEIGHT + 1.0));

            // 2. Shelf sits strictly at top right of rail, never pushed off-screen.
            assert!(shelf.origin.y >= px(0.0));
            assert!(shelf.bottom() < px(240.0));

            // 3. Inspector sits pinned directly below shelf, constrained to window height.
            assert!(inspector.origin.y >= shelf.bottom() - px(1.0));
            assert!(inspector.bottom() <= px(EXPANDED_HEIGHT + 1.0));

            // 4. Title sits cleanly below shelf with full descender height.
            assert!(title.origin.y >= shelf.bottom() - px(1.0));
            assert!(
                title.size.height >= px(58.0),
                "Expanded title header must have full height for descenders in {mode:?}: {title:?}"
            );
            if mode == EditorViewMode::Edit {
                assert!(body.origin.y >= title.bottom() - px(1.0));
                let fmt = vcx
                    .debug_bounds("expanded-format-strip")
                    .expect("format strip bounds");
                assert!(
                    fmt.origin.y >= body.bottom() - px(1.0),
                    "Expanded format bar should sit cleanly below body: body={body:?}, fmt={fmt:?}"
                );
            } else {
                // Option A: in Preview mode, the wrapping title sits inside the top of `expanded-body-scroll`
                // so long titles wrap naturally and scroll with the note instead of clipping!
                assert!(
                    title.origin.y >= body.origin.y - px(1.0)
                        && title.bottom() <= body.bottom() + px(1.0),
                    "Preview title should sit inside scrollable body: title={title:?}, body={body:?}"
                );
            }

            // 5. Critical invariant: even with 180 lines of body text, body viewport stays
            // strictly bounded inside the 700px expanded window without pushing chrome off-screen!
            assert!(
                body.size.height > px(160.0),
                "body scroll area must remain visible in {mode:?}: {body:?}"
            );
            assert!(
                body.bottom() <= px(EXPANDED_HEIGHT + 1.0),
                "body overflowed past 700px expanded window in {mode:?}: body={body:?}"
            );
        }

        engine.shutdown();
    }

    #[gpui::test]
    fn scroll_survives_back_and_remote_edits(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().expect("tempdir");
        let engine = test_engine(dir.path());
        for i in 0..18 {
            engine
                .create_note(CreateNoteRequest {
                    title: format!("Note {i}"),
                    content: "Line of text\n".repeat(90),
                    tags: vec![],
                    pinned: false,
                    done: false,
                    private: false,
                })
                .expect("create scrollable note");
        }
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        cx.update(|cx| {
            gpui_component::init(cx);
            sync_gpui_component_theme(false, cx);
        });
        let store = cx.new(|_| AppStore::new(engine.clone(), rt.handle().clone(), tx));
        let id = store.read_with(cx, |s, _| s.notes[6].id);
        let compact = cx.open_window(size(px(COMPACT_WIDTH), px(COMPACT_HEIGHT)), |w, cx| {
            let view = cx.new(|cx| CompactView::new(store.clone(), w, cx));
            Root::new(view, w, cx)
        });
        let mut feed = VisualTestContext::from_window(compact.into(), cx);
        feed.run_until_parked();
        let bounds = feed
            .debug_bounds("compact-list-scroll")
            .expect("list bounds");
        feed.simulate_event(gpui::ScrollEvent {
            position: bounds.center(),
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-600.))),
            ..Default::default()
        });
        feed.run_until_parked();
        let before = feed
            .debug_bounds("compact-feed")
            .expect("feed before")
            .origin
            .y;
        assert!(before < bounds.top() - px(300.));
        store.update(&mut feed, |s, cx| s.select_note(id, true, cx));
        feed.run_until_parked();
        assert!(feed.debug_bounds("compact-feed").is_none());
        store.update(&mut feed, AppStore::leave_compact_editor);
        feed.run_until_parked();
        let after = feed
            .debug_bounds("compact-feed")
            .expect("feed after")
            .origin
            .y;
        // The list entrance animation can translate the content by up to 6px.
        assert!((before - after).abs() <= px(6.));
        store.update(cx, |s, cx| s.set_editor_mode(EditorViewMode::Edit, cx));
        let mut editor = None;
        let expanded = cx.open_window(size(px(EXPANDED_WIDTH), px(EXPANDED_HEIGHT)), |w, cx| {
            let view = cx.new(|cx| ExpandedView::new(store.clone(), w, cx));
            editor = Some(view.read(cx).editor_for_test());
            Root::new(view, w, cx)
        });
        let editor = editor.expect("expanded editor");
        let mut canvas = VisualTestContext::from_window(expanded.into(), cx);
        canvas.run_until_parked();
        editor.update(&mut canvas, |ed, cx| {
            ed.set_selected_range_with_direction(13..17, true, cx);
            ed.set_scroll_y_f64(-613., cx);
        });
        canvas.run_until_parked();
        let y = editor.read_with(&canvas, |ed, _| ed.scroll_offset().y);
        assert!(y < px(-600.));
        engine
            .append_to_note(id, "Added via phone")
            .expect("remote append");
        store.update(&mut canvas, |s, cx| {
            s.reload_notes_sync();
            cx.notify();
        });
        canvas.run_until_parked();
        editor.read_with(&canvas, |ed, _| {
            assert!(ed.value().contains("Added via phone"));
            assert_eq!(ed.scroll_offset().y, y);
            assert_eq!(ed.selected_range(), 13..17);
            assert!(ed.is_selection_reversed());
        });
        engine.shutdown();
    }

    #[gpui::test]
    fn typing_at_end_of_note_never_resets_cursor_to_start(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().expect("tempdir");
        let engine = test_engine(dir.path());
        let note = engine
            .create_note(CreateNoteRequest {
                title: "Scratch".to_owned(),
                content: "line1\nline2\n".to_owned(),
                tags: Vec::new(),
                pinned: false,
                done: false,
                private: false,
            })
            .expect("create note");

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel::<AsyncUiEvent>();

        cx.update(|cx| {
            gpui_component::init(cx);
            sync_gpui_component_theme(false, cx);
        });

        let store = cx.new(|_| AppStore::new(engine.clone(), rt.handle().clone(), tx));
        store.update(cx, |s, cx| s.select_note(note.id(), true, cx));
        let rev_before = store.read_with(cx, |s, _| s.note_revision);

        // Simulate typing characters at the end (no trailing newline yet) - serializer writes
        // POSIX trailing `\n` on disk, which previously caused `reload_notes_sync()` to bump
        // `note_revision` and reset the editor cursor back to offset 0!
        store.update(cx, |s, cx| {
            s.save_active_edits(None, Some("line1\nline2\nabc".to_owned()), cx);
        });
        assert_eq!(
            store.read_with(cx, |s, _| s.note_revision),
            rev_before,
            "local keystroke must not bump note_revision"
        );

        // Even a subsequent file-watcher reload must ignore the single POSIX trailing `\n`!
        store.update(cx, |s, _| s.reload_notes_sync());
        assert_eq!(
            store.read_with(cx, |s, _| s.note_revision),
            rev_before,
            "POSIX trailing newline normalization must not bump note_revision"
        );
        assert_eq!(
            store.read_with(cx, |s, _| {
                s.active_note.as_ref().map_or_default(|n| n.body.clone())
            }),
            "line1\nline2\nabc"
        );

        engine.shutdown();
    }

    #[gpui::test]
    #[allow(clippy::too_many_lines)]
    fn vault_gate_opens_as_modal_dialog_and_caps_pin_at_four_digits(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().expect("tempdir");
        let engine = test_engine(dir.path());
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel::<AsyncUiEvent>();

        cx.update(|cx| {
            gpui_component::init(cx);
            sync_gpui_component_theme(false, cx);
        });

        let store = cx.new(|_| AppStore::new(engine.clone(), rt.handle().clone(), tx));
        store.update(cx, |s, cx| {
            s.create_note(false, cx);
            s.save_active_edits(Some("Public".to_owned()), Some("Keep me".to_owned()), cx);
        });
        store.update(cx, AppStore::toggle_vault_lock);

        // Stays on unified Notes behind modal dialog rather than switching to a separate Vault page.
        assert_eq!(store.read_with(cx, |s, _| s.nav), NavDestination::Notes);
        assert!(matches!(
            store.read_with(cx, |s, _| s.dialog.clone()),
            Some(crate::store::ActiveDialog::VaultGate { .. })
        ));

        // Pushing 7 digits strictly caps at 4 digits.
        store.update(cx, |s, cx| {
            for ch in ['1', '2', '3', '4', '5', '6', '7'] {
                s.vault_push_digit(ch, cx);
            }
        });
        assert_eq!(
            store.read_with(cx, |s, _| s.vault_pin_input.clone()),
            "1234"
        );

        // Setup confirm step also caps at 4 digits and unlocks in-place on unified Notes.
        store.update(cx, AppStore::vault_submit_pin);
        assert!(store.read_with(cx, |s, _| s.vault_setup_confirming));
        store.update(cx, |s, cx| {
            for ch in ['1', '2', '3', '4', '9', '9'] {
                s.vault_push_digit(ch, cx);
            }
        });
        assert_eq!(
            store.read_with(cx, |s, _| s.vault_pin_confirm.clone()),
            "1234"
        );
        store.update(cx, AppStore::vault_submit_pin);

        assert!(store.read_with(cx, |s, _| s.vault_unlocked));
        assert_eq!(store.read_with(cx, |s, _| s.nav), NavDestination::Notes);
        assert!(store.read_with(cx, |s, _| s.dialog.is_none()));

        // 3-step dialpad Change PIN flow reuses VaultGate: wrong current -> right current -> mismatch -> match!
        store.update(cx, AppStore::open_change_pin);
        assert_eq!(
            store.read_with(cx, |s, _| s.vault_gate_mode),
            crate::store::VaultGateMode::ChangePinCurrent
        );
        // Wrong current PIN stays in ChangePinCurrent with error
        store.update(cx, |s, cx| {
            for ch in ['9', '9', '9', '9'] {
                s.vault_push_digit(ch, cx);
            }
            s.vault_submit_pin(cx);
        });
        assert_eq!(
            store.read_with(cx, |s, _| s.vault_gate_mode),
            crate::store::VaultGateMode::ChangePinCurrent
        );
        assert!(store.read_with(cx, |s, _| s.vault_error.is_some()));

        // Correct current PIN ("1234") advances to ChangePinNew
        store.update(cx, |s, cx| {
            for ch in ['1', '2', '3', '4'] {
                s.vault_push_digit(ch, cx);
            }
            s.vault_submit_pin(cx);
        });
        assert_eq!(
            store.read_with(cx, |s, _| s.vault_gate_mode),
            crate::store::VaultGateMode::ChangePinNew
        );

        // New PIN ("5678") advances to ChangePinConfirm, mismatched confirm ("5679") resets to ChangePinNew
        store.update(cx, |s, cx| {
            for ch in ['5', '6', '7', '8'] {
                s.vault_push_digit(ch, cx);
            }
            s.vault_submit_pin(cx);
            for ch in ['5', '6', '7', '9'] {
                s.vault_push_digit(ch, cx);
            }
            s.vault_submit_pin(cx);
        });
        assert_eq!(
            store.read_with(cx, |s, _| s.vault_gate_mode),
            crate::store::VaultGateMode::ChangePinNew
        );

        // Matching new PIN ("5678" -> "5678") completes rotation and closes modal
        store.update(cx, |s, cx| {
            for ch in ['5', '6', '7', '8'] {
                s.vault_push_digit(ch, cx);
            }
            s.vault_submit_pin(cx);
            for ch in ['5', '6', '7', '8'] {
                s.vault_push_digit(ch, cx);
            }
            s.vault_submit_pin(cx);
        });
        assert!(store.read_with(cx, |s, _| s.dialog.is_none()));
        assert!(engine.verify_vault_pin("5678").expect("verify new pin"));

        // Private note copy_active_note MUST NEVER write plaintext files into .aeronote/exports/
        store.update(cx, |s, cx| s.create_note(true, cx));
        store.update(cx, |s, cx| {
            s.save_active_edits(
                Some("Secret".to_owned()),
                Some("top secret body".to_owned()),
                cx,
            );
        });
        store.update(cx, AppStore::copy_active_note);
        assert!(
            !dir.path().join(".aeronote/exports").exists(),
            "copying a private note must never dump plaintext to disk"
        );

        assert!(store.read_with(cx, |s, _| s.in_vault
            && s.notes.len() == 1
            && s.notes[0].kind.is_private()));
        store.update(cx, |s, cx| s.set_search_query("Secret".into(), cx));

        // Locking vault hides private notes immediately while keeping regular notes visible.
        store.update(cx, AppStore::toggle_vault_lock);
        assert!(!store.read_with(cx, |s, _| s.vault_unlocked));
        assert_eq!(store.read_with(cx, |s, _| s.nav), NavDestination::Notes);
        assert!(!store.read_with(cx, |s, _| s.document_open()));
        assert_eq!(store.read_with(cx, |s, _| s.notes.len()), 1);
        assert!(
            store.read_with(cx, |s, _| s.notes.iter().all(|n| !n.kind.is_private())),
            "locked private notes must disappear from the Notes list"
        );
        assert!(store.read_with(cx, |s, _| !s.has_filter() && !s.in_vault));
        store.update(cx, |s, cx| {
            s.set_tab(crate::store::NoteTab::Archive, cx);
            s.toggle_vault_lock(cx);
            for ch in "5678".chars() {
                s.vault_push_digit(ch, cx);
            }
            s.vault_submit_pin(cx);
            assert!(s.in_vault);
            assert_eq!(s.notes.len(), 1);
            let note = s.active_note.as_ref().expect("private selection");
            assert_eq!(note.frontmatter.title, "Secret");
            s.toggle_done(note.id(), cx);
            assert!(s.empty_collection());
            s.set_tab(crate::store::NoteTab::Archive, cx);
            assert_eq!(s.notes.len(), 1);
            s.create_note(s.in_vault, cx);
            assert!(
                s.active_note
                    .as_ref()
                    .is_some_and(aeronote_domain::Note::is_private)
            );
            assert!(engine.lock_vault());
            s.reload_all_sync();
            assert!(!s.in_vault && !s.active_is_draft);
            assert_eq!(s.notes.len(), 1);
            assert!(!s.notes[0].kind.is_private());
        });

        engine.shutdown();
    }

    #[gpui::test]
    fn single_and_bulk_export_use_native_file_dialogs_and_skip_private_notes(
        cx: &mut TestAppContext,
    ) {
        use crate::store::ToastAction;

        let dir = tempfile::tempdir().expect("tempdir");
        let export_out = tempfile::tempdir().expect("export out dir");
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("rt");
        let engine = test_engine(dir.path());
        engine.setup_vault("1234").expect("setup vault");
        engine.unlock_vault("1234").expect("unlock vault");

        let n1 = engine
            .create_note(aeronote_app::CreateNoteRequest {
                title: "Trip Plan".to_owned(),
                content: "Pack charger".to_owned(),
                tags: vec![],
                pinned: false,
                done: false,
                private: false,
            })
            .expect("create n1");
        let n2 = engine
            .create_note(aeronote_app::CreateNoteRequest {
                title: "Recipes".to_owned(),
                content: "Pasta carbonara".to_owned(),
                tags: vec![],
                pinned: false,
                done: false,
                private: false,
            })
            .expect("create n2");
        let priv_note = engine
            .create_note(aeronote_app::CreateNoteRequest {
                title: "Secret Diary".to_owned(),
                content: "Never write to disk".to_owned(),
                tags: vec![],
                pinned: false,
                done: false,
                private: true,
            })
            .expect("create private");

        let (async_tx, _async_rx) = tokio::sync::mpsc::unbounded_channel::<AsyncUiEvent>();
        let store = cx.new(|_| AppStore::new(engine.clone(), rt.handle().clone(), async_tx));

        // 1. Single-note export opens native Save dialog and writes to chosen path.
        let single_dest = export_out.path().join("custom-trip.md");
        store.update(cx, |s, cx| s.export_note_by_id(n1.id(), cx));
        assert!(store.read_with(cx, |s, _| s.file_dialog_open));
        let dest_clone = single_dest.clone();
        cx.simulate_new_path_selection(move |_| Some(dest_clone));
        cx.run_until_parked();

        assert!(!store.read_with(cx, |s, _| s.file_dialog_open));
        let written = std::fs::read_to_string(&single_dest).expect("single exported file");
        assert!(written.contains("Pack charger"));
        let toast_ok = store.read_with(cx, |s, _| {
            matches!(
                s.toast.as_ref().and_then(|t| t.action.as_ref()),
                Some(ToastAction::OpenFolder { path, .. }) if path == export_out.path()
            )
        });
        assert!(
            toast_ok,
            "single export toast must expose Open folder action"
        );

        // 2. Multi-select bulk export opens native Choose Folder dialog, writes public notes,
        //    skips private note, and clears multi-select on success.
        let bulk_dir = export_out.path().join("batch");
        store.update(cx, |s, cx| {
            s.toggle_bulk_select(n1.id(), cx);
            s.toggle_bulk_select(n2.id(), cx);
            s.toggle_bulk_select(priv_note.id(), cx);
            s.bulk_export(cx);
        });
        assert!(cx.did_prompt_for_paths());
        let bulk_clone = bulk_dir.clone();
        cx.simulate_path_prompt_response(move |opts| {
            assert!(opts.directories && !opts.files);
            Some(vec![bulk_clone])
        });
        cx.run_until_parked();

        assert!(!store.read_with(cx, |s, _| s.multi_mode()));
        assert!(store.read_with(cx, |s, _| s.bulk_selected.is_empty()));
        assert!(bulk_dir.join(&n1.filename).exists());
        assert!(bulk_dir.join(&n2.filename).exists());
        assert!(
            !bulk_dir.join(&priv_note.filename).exists(),
            "bulk export must never write private note plaintext"
        );
        let msg = store
            .read_with(cx, |s, _| s.toast.as_ref().map(|t| t.message.clone()))
            .unwrap_or_default();
        assert_eq!(msg, "Exported 2 notes (1 locked skipped)");

        // 3. MCP agent setup prompt wraps the exact JSON config with safe merge instructions,
        //    and includes HTTP URL + Bearer token only when HTTP is enabled.
        let prompt_stdio = store.read_with(cx, |s, _| s.mcp_agent_setup_prompt());
        assert!(prompt_stdio.contains("merge into your MCP config"));
        assert!(prompt_stdio.contains("\"mcpServers\""));
        assert!(prompt_stdio.contains("\"aeronote\""));
        assert!(!prompt_stdio.contains("Authorization: Bearer"));

        store.update(cx, |s, _| {
            s.settings.mcp_http_enabled = true;
            s.mcp_http_endpoint = Some("http://127.0.0.1:41937/mcp".to_owned());
        });
        let prompt_http = store.read_with(cx, |s, _| s.mcp_agent_setup_prompt());
        assert!(prompt_http.contains("http://127.0.0.1:41937/mcp"));
        assert!(prompt_http.contains("Authorization: Bearer"));

        engine.shutdown();
    }

    #[gpui::test]
    fn empty_notes_are_pruned_when_leaving_and_editor_enter_continues_numbered_lists(
        cx: &mut TestAppContext,
    ) {
        let dir = tempfile::tempdir().expect("tempdir");
        let engine = test_engine(dir.path());
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("rt");
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel::<AsyncUiEvent>();

        cx.update(|cx| {
            gpui_component::init(cx);
            sync_gpui_component_theme(false, cx);
        });

        let store = cx.new(|_| AppStore::new(engine.clone(), rt.handle().clone(), tx));

        // 1. Opening a blank new note stays an in-memory draft (never shown in the notes list!)
        //    and leaving without typing discards it cleanly with zero disk writes.
        store.update(cx, |s, cx| s.create_note(false, cx));
        assert!(store.read_with(cx, |s, _| s.active_is_draft));
        assert_eq!(
            store.read_with(cx, |s, _| s.notes.len()),
            0,
            "blank new-note draft must never appear in the note list before typing"
        );
        store.update(cx, AppStore::leave_compact_editor);
        assert!(!store.read_with(cx, |s, _| s.active_is_draft));
        assert_eq!(
            store.read_with(cx, |s, _| s.notes.len()),
            0,
            "completely empty note must remain absent upon leaving"
        );

        // 2. First non-empty keystroke materializes the draft in place without bumping note_revision.
        store.update(cx, |s, cx| s.create_note(false, cx));
        let draft_rev = store.read_with(cx, |s, _| s.note_revision);
        store.update(cx, |s, cx| {
            s.save_active_edits(Some("Groceries".to_owned()), Some("1. Milk".to_owned()), cx);
        });
        assert!(!store.read_with(cx, |s, _| s.active_is_draft));
        assert_eq!(
            store.read_with(cx, |s, _| s.note_revision),
            draft_rev,
            "materializing a draft on first edit must not bump note_revision or reset cursor"
        );
        store.update(cx, AppStore::leave_compact_editor);
        assert_eq!(store.read_with(cx, |s, _| s.notes.len()), 1);

        // 3. Live Editor + intercept_keystrokes: Enter continues numbered lists BEFORE gpui-component's Enter binding!
        store.update(cx, |s, cx| {
            s.create_note(false, cx);
            s.save_active_edits(Some("Steps".to_owned()), Some("1. First".to_owned()), cx);
        });

        let expanded = cx.add_window(|window, cx| ExpandedView::new(store.clone(), window, cx));
        expanded
            .update(cx, |view, window, cx| {
                view.focus_body_for_test("1. First".len(), window, cx);
            })
            .expect("focus body");
        cx.run_until_parked();

        cx.dispatch_keystroke(
            expanded.into(),
            gpui::Keystroke::parse("enter").expect("enter"),
        );
        cx.run_until_parked();
        let after_first_enter = store
            .read_with(cx, |s, _| s.active_note.as_ref().map(|n| n.body.clone()))
            .unwrap_or_default();
        assert_eq!(
            after_first_enter, "1. First\n2. ",
            "Enter inside numbered list must auto-continue to 2. instead of plain newline"
        );

        // Pressing Enter again on empty "2. " exits the list cleanly!
        cx.dispatch_keystroke(
            expanded.into(),
            gpui::Keystroke::parse("enter").expect("enter"),
        );
        cx.run_until_parked();
        let after_exit = store
            .read_with(cx, |s, _| s.active_note.as_ref().map(|n| n.body.clone()))
            .unwrap_or_default();
        assert_eq!(
            after_exit, "1. First\n",
            "Enter on empty numbered item must strip marker and exit list"
        );

        // Clearing title + body to empty and switching nav removes that note cleanly (leaving only "Groceries").
        store.update(cx, |s, cx| {
            s.save_active_edits(Some(String::new()), Some(String::new()), cx);
            s.set_nav(NavDestination::Settings, cx);
        });
        assert_eq!(
            store.read_with(cx, |s, _| s.notes.len()),
            1,
            "note emptied by user must be removed upon leaving while non-empty notes stay"
        );

        engine.shutdown();
    }

    #[gpui::test]
    fn sync_visual_hold_survives_peer_updated_and_early_completed_events(cx: &mut TestAppContext) {
        use aeronote_domain::{DeviceKind, EngineEvent, PeerId, PeerInfo, SyncState};
        use chrono::Utc;

        let dir = tempfile::tempdir().expect("tempdir");
        let engine = test_engine(dir.path());
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("rt");
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel::<AsyncUiEvent>();
        let store = cx.new(|_| AppStore::new(engine.clone(), rt.handle().clone(), tx));

        let peer_id = PeerId::new("test-peer-id-0001".to_owned()).expect("peer id");
        store.update(cx, |s, cx| {
            s.sync_running = true;
            s.peers.push(PeerInfo {
                id: peer_id.clone(),
                name: "Redmi Note 11S".to_owned(),
                device_kind: DeviceKind::Mobile,
                paired: true,
                online: true,
                local_ip: Some("192.168.1.50".to_owned()),
                paired_at: Some(Utc::now()),
                last_synced_at: None,
            });
            s.sync_with_peer(peer_id.clone(), cx);
        });

        assert!(matches!(
            store.read_with(cx, |s, _| s.sync_state.clone()),
            SyncState::Syncing { .. }
        ));

        // Simulate engine finishing in 1ms: emits Completed + PeerUpdated + reload_all_sync.
        engine.set_sync_state(SyncState::Completed {
            synced_at: Utc::now(),
        });
        store.update(cx, |s, cx| {
            s.handle_async_event(
                AsyncUiEvent::EngineEventReceived(EngineEvent::SyncStatusChanged {
                    status: SyncState::Completed {
                        synced_at: Utc::now(),
                    },
                }),
                cx,
            );
            s.handle_async_event(
                AsyncUiEvent::EngineEventReceived(EngineEvent::PeerUpdated {
                    peer: s.peers[0].clone(),
                }),
                cx,
            );
            s.reload_all_sync();
        });
        assert!(
            matches!(
                store.read_with(cx, |s, _| s.sync_state.clone()),
                SyncState::Syncing { .. }
            ),
            "early Completed / PeerUpdated / reload_all_sync must not clear Syncing during visual hold"
        );

        // Quiet background SyncStateUpdated { force: false } must also respect the active hold.
        store.update(cx, |s, cx| {
            s.handle_async_event(AsyncUiEvent::SyncStateUpdated { force: false }, cx);
        });
        assert!(matches!(
            store.read_with(cx, |s, _| s.sync_state.clone()),
            SyncState::Syncing { .. }
        ));

        // Explicit completion SyncStateUpdated { force: true } releases hold and adopts Completed.
        store.update(cx, |s, cx| {
            s.handle_async_event(AsyncUiEvent::SyncStateUpdated { force: true }, cx);
        });
        assert!(matches!(
            store.read_with(cx, |s, _| s.sync_state.clone()),
            SyncState::Completed { .. }
        ));

        engine.shutdown();
    }

    #[test]
    fn preview_checklist_indices_match_domain_parser_exactly() {
        let md = "# Tasks\n\n- [ ] first\n  - [x] indented\n* [ ] star task\n- [ ]\n```\n- [ ] ignored in code\n```\n- [X] final\n";
        let domain_items = aeronote_domain::parse_checklist_items(md);
        let preview_indices: Vec<(usize, bool)> = crate::markdown::parse_markdown_blocks(md)
            .into_iter()
            .filter_map(|b| match b {
                crate::markdown::MdBlock::Checklist { index, checked, .. } => {
                    Some((index, checked))
                }
                _ => None,
            })
            .collect();
        let expected: Vec<(usize, bool)> = domain_items
            .iter()
            .enumerate()
            .map(|(idx, item)| (idx, item.checked))
            .collect();
        assert_eq!(preview_indices, expected);
        assert_eq!(preview_indices.len(), 5);
    }

    #[cfg(debug_assertions)]
    #[gpui::test]
    #[allow(clippy::too_many_lines)]
    fn compact_scrollbar_and_middle_scroll_work_and_consume_stop_click(cx: &mut TestAppContext) {
        use gpui::{Modifiers, MouseButton, VisualTestContext, point, px, size};
        use gpui_component::Root;

        let dir = tempfile::tempdir().expect("tempdir");
        let engine = test_engine(dir.path());
        for i in 0..18 {
            engine
                .create_note(CreateNoteRequest {
                    title: format!("Scroll Note {i}"),
                    content: format!("Line one for note {i}\nLine two for note {i}"),
                    tags: vec![],
                    pinned: false,
                    done: false,
                    private: false,
                })
                .expect("create note");
        }
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("rt");
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel::<AsyncUiEvent>();
        cx.update(|cx| {
            gpui_component::init(cx);
            cx.set_reduce_motion(true);
        });
        let store = cx.new(|_| AppStore::new(engine.clone(), rt.handle().clone(), tx));
        let handle = cx.open_window(size(px(396.), px(550.)), |window, cx| {
            let v = cx.new(|cx| CompactView::new(store.clone(), window, cx));
            Root::new(v, window, cx)
        });
        let mut view = VisualTestContext::from_window(handle.into(), cx);
        view.run_until_parked();

        let scroll = store.read_with(&view, |s, _| s.collection_scroll().list.clone());
        assert!(scroll.max_offset().y > px(0.), "list should overflow");

        // 1. Custom scrollbar track click and drag back to top.
        let bounds = scroll.bounds();
        let bar_x = bounds.right() - px(7.);
        let bar_bottom = point(bar_x, bounds.bottom() - px(12.));
        let bar_top = point(bar_x, bounds.top() + px(4.));
        let mods = Modifiers::default();
        view.simulate_click(bar_bottom, mods);
        view.run_until_parked();
        assert!(
            (scroll.offset().y + scroll.max_offset().y).abs() < px(1.0),
            "clicking bottom of scrollbar track should jump to end: offset={:?} max={:?}",
            scroll.offset().y,
            scroll.max_offset().y
        );
        view.simulate_mouse_down(bar_bottom, MouseButton::Left, mods);
        view.simulate_mouse_move(bar_top, Some(MouseButton::Left), mods);
        view.simulate_mouse_up(bar_top, MouseButton::Left, mods);
        view.run_until_parked();
        assert_eq!(
            scroll.offset().y,
            px(0.),
            "dragging thumb to top restores offset 0"
        );

        // 2. Middle-click auto-scroll: top indicator, downward glide, neutral pause, upward glide, stop click consumed.
        let tick = |view: &mut VisualTestContext| {
            view.run_until_parked();
            view.background_executor
                .advance_clock(std::time::Duration::from_millis(32));
            view.run_until_parked();
        };
        let middle = MouseButton::Middle;
        let anchor = bounds.center();
        let down = anchor + point(px(0.), px(95.));
        let up = anchor - point(px(0.), px(95.));
        view.simulate_mouse_down(anchor, middle, mods);
        view.simulate_mouse_up(anchor, middle, mods);
        tick(&mut view);
        assert!(view.debug_bounds("middle-scroll-anchor").is_some());
        assert!(view.debug_bounds("middle-scroll-top").is_some());
        assert!(view.debug_bounds("middle-scroll-bottom").is_none());

        view.simulate_mouse_move(down, None, mods);
        tick(&mut view);
        let moved = scroll.offset().y;
        assert!(moved < px(0.), "moving below anchor should scroll down");
        assert!(view.debug_bounds("middle-scroll-top").is_none());

        view.simulate_mouse_move(anchor, None, mods);
        let paused = scroll.offset().y;
        tick(&mut view);
        assert_eq!(
            scroll.offset().y,
            paused,
            "neutral zone should pause scrolling"
        );

        view.simulate_mouse_move(up, None, mods);
        tick(&mut view);
        assert!(
            scroll.offset().y > paused,
            "moving above anchor should scroll up"
        );

        // Left-clicking over a note card stops middle-scroll without opening the note.
        view.simulate_click(anchor, mods);
        tick(&mut view);
        assert!(view.debug_bounds("middle-scroll-anchor").is_none());
        assert!(
            !store.read_with(&view, |s, _| s.document_open()),
            "stop click must not activate underlying note card"
        );

        // Hold-drag-release stops when middle button is released outside the window.
        let outside = point(px(420.), down.y);
        view.simulate_mouse_down(anchor, middle, mods);
        view.run_until_parked();
        view.simulate_mouse_move(down, Some(middle), mods);
        tick(&mut view);
        let held = scroll.offset().y;
        view.simulate_mouse_move(outside, Some(middle), mods);
        view.simulate_mouse_up(outside, middle, mods);
        tick(&mut view);
        assert!(view.debug_bounds("middle-scroll-anchor").is_none());
        assert!(scroll.offset().y <= held);

        // Bottom indicator appears at end of list and Escape cancels cleanly.
        view.simulate_mouse_down(anchor, middle, mods);
        view.simulate_mouse_up(anchor, middle, mods);
        view.run_until_parked();
        scroll.set_offset(point(px(0.), -scroll.max_offset().y + px(1.)));
        view.simulate_mouse_move(down, None, mods);
        tick(&mut view);
        assert!(view.debug_bounds("middle-scroll-bottom").is_some());
        view.simulate_keystrokes("escape");
        tick(&mut view);
        assert!(view.debug_bounds("middle-scroll-anchor").is_none());

        engine.shutdown();
    }

    #[cfg(debug_assertions)]
    #[gpui::test]
    fn expanded_editor_supports_middle_click_autoscroll(cx: &mut TestAppContext) {
        use gpui::{Modifiers, MouseButton, VisualTestContext, point, px, size};
        use gpui_component::Root;

        let dir = tempfile::tempdir().expect("tempdir");
        let engine = test_engine(dir.path());
        let long_body = (1..=120)
            .map(|n| format!("Line {n}: middle-click auto-scroll check in Expanded editor"))
            .collect::<Vec<_>>()
            .join("\n");
        let note = engine
            .create_note(CreateNoteRequest {
                title: "Long Editor Note".to_owned(),
                content: long_body,
                tags: vec![],
                pinned: false,
                done: false,
                private: false,
            })
            .expect("create long note");
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("rt");
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel::<AsyncUiEvent>();
        cx.update(|cx| {
            gpui_component::init(cx);
            cx.set_reduce_motion(true);
        });
        let store = cx.new(|_| AppStore::new(engine.clone(), rt.handle().clone(), tx));
        store.update(cx, |s, cx| s.select_note(note.id(), false, cx));
        let mut expanded_view = None;
        let handle = cx.open_window(size(px(1080.), px(700.)), |window, cx| {
            let v = cx.new(|cx| ExpandedView::new(store.clone(), window, cx));
            expanded_view = Some(v.clone());
            Root::new(v, window, cx)
        });
        let expanded = expanded_view.expect("expanded view");
        let mut view = VisualTestContext::from_window(handle.into(), cx);
        view.run_until_parked();

        let editor = expanded.read_with(&view, |v, _| v.editor_for_test());
        let bounds = view
            .debug_bounds("expanded-body-scroll")
            .expect("expanded body bounds");
        let anchor = bounds.center();
        let down = anchor + point(px(0.), px(90.));
        let mods = Modifiers::default();
        let middle = MouseButton::Middle;
        let tick = |view: &mut VisualTestContext| {
            view.run_until_parked();
            view.background_executor
                .advance_clock(std::time::Duration::from_millis(32));
            view.run_until_parked();
        };

        assert_eq!(editor.read_with(&view, |e, _| e.scroll_offset().y), px(0.));
        view.simulate_mouse_down(anchor, middle, mods);
        view.simulate_mouse_up(anchor, middle, mods);
        tick(&mut view);
        assert!(view.debug_bounds("middle-scroll-anchor").is_some());
        assert!(view.debug_bounds("middle-scroll-top").is_some());

        view.simulate_mouse_move(down, None, mods);
        tick(&mut view);
        assert!(
            editor.read_with(&view, |e, _| e.scroll_offset().y) < px(0.),
            "middle-click auto-scroll should scroll the Expanded editor body"
        );
        view.simulate_keystrokes("escape");
        tick(&mut view);
        assert!(view.debug_bounds("middle-scroll-anchor").is_none());

        engine.shutdown();
    }

    #[cfg(debug_assertions)]
    #[gpui::test]
    fn ctrl_s_shows_autosave_toast_and_preview_supports_text_selection(cx: &mut TestAppContext) {
        use gpui::{Modifiers, MouseButton, VisualTestContext, point, px, size};
        use gpui_component::Root;

        let dir = tempfile::tempdir().expect("tempdir");
        let engine = test_engine(dir.path());
        let note = engine
            .create_note(CreateNoteRequest {
                title: "Selectable Preview Note".to_owned(),
                content: "Alpha preview paragraph for selection.\n\n- [ ] Checklist task item\n"
                    .to_owned(),
                tags: vec![],
                pinned: false,
                done: false,
                private: false,
            })
            .expect("create note");
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("rt");
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel::<AsyncUiEvent>();
        cx.update(|cx| {
            gpui_component::init(cx);
            cx.set_reduce_motion(true);
        });
        let store = cx.new(|_| AppStore::new(engine.clone(), rt.handle().clone(), tx));
        store.update(cx, |s, cx| {
            s.select_note(note.id(), false, cx);
            s.set_editor_mode(EditorViewMode::Preview, cx);
        });
        let handle = cx.open_window(size(px(1080.), px(700.)), |window, cx| {
            let v = cx.new(|cx| ExpandedView::new(store.clone(), window, cx));
            Root::new(v, window, cx)
        });
        let mut view = VisualTestContext::from_window(handle.into(), cx);
        view.run_until_parked();

        // 1. Ctrl+S triggers the exact autosave reassurance toast.
        view.simulate_keystrokes("ctrl-s");
        view.run_until_parked();
        let toast = store.read_with(&view, |s, _| s.toast.as_ref().map(|t| t.message.clone()));
        assert_eq!(
            toast.as_deref(),
            Some("AeroNote autosaves - no need to save manually")
        );

        // 2. Dragging across the preview title & body selects text cleanly via TextSelection.
        let title_bounds = view
            .debug_bounds("expanded-title-header")
            .expect("preview title bounds");
        let start = point(title_bounds.left() + px(4.0), title_bounds.top() + px(18.0));
        let end = point(
            title_bounds.left() + px(260.0),
            title_bounds.bottom() + px(45.0),
        );
        let mods = Modifiers::default();
        view.simulate_mouse_down(start, MouseButton::Left, mods);
        view.simulate_mouse_move(end, Some(MouseButton::Left), mods);
        view.simulate_mouse_up(end, MouseButton::Left, mods);
        view.run_until_parked();

        let selected = view.update(gpui_base::TextSelection::selected_text);
        assert!(
            selected.contains("Selectable") || selected.contains("Alpha"),
            "expected preview drag to select rendered text, got: {selected:?}"
        );

        // 3. Right-clicking in Preview mode opens our Expressive PreviewContextMenu with selection.
        view.simulate_mouse_down(start, MouseButton::Left, mods);
        view.simulate_mouse_move(end, Some(MouseButton::Left), mods);
        view.simulate_mouse_up(end, MouseButton::Left, mods);
        view.run_until_parked();
        view.simulate_mouse_down(end, MouseButton::Right, mods);
        view.simulate_mouse_up(end, MouseButton::Right, mods);
        view.run_until_parked();
        let preview_menu_open = store.read_with(&view, |s, _| {
            matches!(
                &s.dialog,
                Some(crate::store::ActiveDialog::PreviewContextMenu { selected_text, .. })
                    if !selected_text.is_empty()
            )
        });
        assert!(
            preview_menu_open,
            "right-clicking preview should open Expressive PreviewContextMenu with selection"
        );
        store.update(&mut view, AppStore::close_dialog);
        view.run_until_parked();

        // 4. Escape clears active text selection without leaving preview mode.
        view.simulate_keystrokes("escape");
        view.run_until_parked();
        let after_esc = view.update(gpui_base::TextSelection::has_selection);
        assert!(!after_esc, "Escape should clear preview text selection");
        assert_eq!(
            store.read_with(&view, |s, _| s.editor_mode),
            EditorViewMode::Preview
        );

        engine.shutdown();
    }

    #[gpui::test]
    fn ctrl_and_shift_click_select_notes_like_a_file_manager(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().expect("tempdir");
        let engine = test_engine(dir.path());
        for title in ["First", "Second", "Third", "Fourth"] {
            engine
                .create_note(CreateNoteRequest {
                    title: title.to_owned(),
                    content: "body".to_owned(),
                    tags: vec![],
                    pinned: false,
                    done: false,
                    private: false,
                })
                .expect("create note");
        }

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("rt");
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel::<AsyncUiEvent>();
        let store = cx.new(|_| AppStore::new(engine.clone(), rt.handle().clone(), tx));
        let ordered: Vec<_> = store.read_with(cx, |s, _| s.notes.iter().map(|n| n.id).collect());
        assert_eq!(ordered.len(), 4);

        // Ctrl+Click selects a single note into multi-select mode.
        store.update(cx, |s, cx| {
            s.handle_note_card_click(ordered[0], true, false, false, cx);
        });
        store.read_with(cx, |s, _| {
            assert!(s.multi_mode());
            assert_eq!(s.bulk_selected.len(), 1);
            assert!(s.bulk_selected.contains(&ordered[0]));
        });

        // Shift+Click selects the contiguous visual range [0..=2].
        store.update(cx, |s, cx| {
            s.handle_note_card_click(ordered[2], false, true, false, cx);
        });
        store.read_with(cx, |s, _| {
            assert_eq!(s.bulk_selected.len(), 3);
            assert!(s.bulk_selected.contains(&ordered[0]));
            assert!(s.bulk_selected.contains(&ordered[1]));
            assert!(s.bulk_selected.contains(&ordered[2]));
            assert!(!s.bulk_selected.contains(&ordered[3]));
        });

        // Ctrl+Click toggles individual items; unchecking all exits multi_mode cleanly.
        store.update(cx, |s, cx| {
            s.handle_note_card_click(ordered[0], true, false, false, cx);
            s.handle_note_card_click(ordered[1], true, false, false, cx);
            s.handle_note_card_click(ordered[2], true, false, false, cx);
        });
        store.read_with(cx, |s, _| {
            assert!(!s.multi_mode());
            assert!(s.bulk_selected.is_empty());
        });

        engine.shutdown();
    }

    #[gpui::test]
    fn private_image_attachments_never_open_externally_and_clear_menu_on_lock(
        cx: &mut TestAppContext,
    ) {
        let dir = tempfile::tempdir().expect("tempdir");
        let engine = test_engine(dir.path());
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("rt");
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel::<AsyncUiEvent>();
        let store = cx.new(|_| AppStore::new(engine.clone(), rt.handle().clone(), tx));
        let priv_path = "private/attachments/00000000-0000-0000-0000-000000000001.enc";

        store.update(cx, |s, cx| {
            // Private images must never open via external temp-file viewers.
            s.open_image_externally(priv_path, cx);
            assert_eq!(
                s.toast.as_ref().map(|t| t.message.as_str()),
                Some("Use Save as to export private images")
            );
            // Opening a private image context menu clears immediately when locking the vault.
            s.open_image_context_menu((120, 120), priv_path.to_owned(), "secret".to_owned(), cx);
            assert!(matches!(
                s.dialog,
                Some(crate::store::ActiveDialog::ImageContextMenu { .. })
            ));
            s.lock_vault(cx);
            assert!(s.dialog.is_none());
        });

        engine.shutdown();
    }

    #[gpui::test]
    fn remote_archive_and_delete_reconcile_open_note_on_desktop(cx: &mut TestAppContext) {
        use aeronote_domain::EngineEvent;

        let dir = tempfile::tempdir().expect("tempdir");
        let engine = test_engine(dir.path());
        let first = engine
            .create_note(CreateNoteRequest {
                title: "First Note".to_owned(),
                content: "alpha".to_owned(),
                tags: vec![],
                pinned: false,
                done: false,
                private: false,
            })
            .expect("create first");
        let second = engine
            .create_note(CreateNoteRequest {
                title: "Second Note".to_owned(),
                content: "beta".to_owned(),
                tags: vec![],
                pinned: false,
                done: false,
                private: false,
            })
            .expect("create second");

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("rt");
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel::<AsyncUiEvent>();
        let store = cx.new(|_| AppStore::new(engine.clone(), rt.handle().clone(), tx));

        // 1. Expanded Active tab viewing `first` with an open AddTag dialog:
        //    phone sync archives `first` -> switches cleanly to top remaining note (`second`),
        //    closes the stale dialog, and shows an explanatory toast.
        store.update(cx, |s, cx| {
            s.set_window_is_compact(false);
            s.select_note(first.id(), false, cx);
            s.open_dialog(crate::store::ActiveDialog::AddTag, cx);
        });
        engine.toggle_done(first.id()).expect("remote archive");
        store.update(cx, |s, cx| {
            s.handle_async_event(
                AsyncUiEvent::EngineEventReceived(EngineEvent::NoteUpdated { id: first.id() }),
                cx,
            );
        });
        store.read_with(cx, |s, _| {
            assert_eq!(s.tab, crate::store::NoteTab::Active);
            assert_eq!(s.selected_note_id, Some(second.id()));
            assert_eq!(
                s.active_note.as_ref().map(aeronote_domain::Note::id),
                Some(second.id())
            );
            assert!(s.dialog.is_none());
            assert_eq!(
                s.toast.as_ref().map(|t| t.message.as_str()),
                Some("\"First Note\" moved to Archive")
            );
        });

        // 2. Compact editor viewing `second`: remote delete exits compact editor, clears active
        //    note cleanly since Active is now empty, and shows a toast.
        store.update(cx, |s, cx| {
            s.set_window_is_compact(true);
            s.select_note(second.id(), true, cx);
            s.toast = None;
        });
        engine.delete_note(second.id()).expect("remote delete");
        store.update(cx, |s, cx| {
            s.handle_async_event(
                AsyncUiEvent::EngineEventReceived(EngineEvent::NoteDeleted { id: second.id() }),
                cx,
            );
        });
        store.read_with(cx, |s, _| {
            assert!(!s.document_open());
            assert!(s.selected_note_id.is_none());
            assert!(s.active_note.is_none());
            assert_eq!(s.notes.len(), 0);
            assert_eq!(
                s.toast.as_ref().map(|t| t.message.as_str()),
                Some("\"Second Note\" was deleted")
            );
        });

        // 3. Expanded Archive tab viewing `first`: remote unarchive moves it back to Active,
        //    clears Archive's active pane (no archived notes left), and shows a toast.
        store.update(cx, |s, cx| {
            s.set_window_is_compact(false);
            s.set_tab(crate::store::NoteTab::Archive, cx);
            s.toast = None;
            assert_eq!(s.selected_note_id, Some(first.id()));
        });
        engine.toggle_done(first.id()).expect("remote unarchive");
        store.update(cx, |s, cx| {
            s.handle_async_event(
                AsyncUiEvent::EngineEventReceived(EngineEvent::NoteUpdated { id: first.id() }),
                cx,
            );
        });
        store.read_with(cx, |s, _| {
            assert_eq!(s.tab, crate::store::NoteTab::Archive);
            assert!(s.selected_note_id.is_none());
            assert!(s.active_note.is_none());
            assert_eq!(
                s.toast.as_ref().map(|t| t.message.as_str()),
                Some("\"First Note\" moved to Active")
            );
        });

        engine.shutdown();
    }

    #[test]
    fn format_note_toast_truncates_and_falls_back() {
        assert_eq!(
            crate::store::format_note_toast("   ", "was deleted", 30),
            "Note was deleted"
        );
        assert_eq!(
            crate::store::format_note_toast("hadal 0.6.0", "archived", 30),
            "\"hadal 0.6.0\" archived"
        );
        assert_eq!(
            crate::store::format_note_toast(
                "Quarterly infrastructure roadmap & architecture notes",
                "moved to Archive",
                20
            ),
            "\"Quarterly infrastru…\" moved to Archive"
        );
    }

    fn conflicting_notes(
        engine: &AeroNoteEngine,
    ) -> (aeronote_domain::Note, aeronote_domain::Note) {
        use aeronote_domain::{Frontmatter, NoteKind, NoteRepository};
        let orig = engine
            .create_note(CreateNoteRequest {
                title: "Roadmap".into(),
                content: "Thursday".into(),
                tags: vec![],
                private: false,
                done: false,
                pinned: false,
            })
            .expect("test fixture");
        let mut fm = Frontmatter::new("Roadmap", vec![], chrono::Utc::now());
        fm.conflict_of = Some(orig.id());
        let mut sibling = aeronote_domain::Note {
            frontmatter: fm,
            body: "Friday".into(),
            filename: "roadmap (conflict Orion-2026-12-13).md".into(),
            kind: NoteKind::PublicMd,
            content_hash: [0; 32],
        };
        engine
            .storage()
            .save_public(&mut sibling, engine.next_hlc())
            .expect("test fixture");
        (orig, sibling)
    }

    #[cfg(debug_assertions)]
    #[gpui::test]
    fn closing_resolver_never_replays_the_note_menu(cx: &mut TestAppContext) {
        use crate::store::ActiveDialog;
        let dir = tempfile::tempdir().expect("vault");
        let engine = test_engine(dir.path());
        let (orig, _) = conflicting_notes(&engine);
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        cx.update(|cx| {
            gpui_component::init(cx);
            sync_gpui_component_theme(true, cx);
        });
        let store = cx.new(|_| AppStore::new(engine.clone(), rt.handle().clone(), tx));
        for compact in [false, true] {
            store.update(cx, |s, cx| {
                s.set_window_is_compact(compact);
                s.select_note(orig.id(), compact, cx);
                s.set_editor_mode(EditorViewMode::Preview, cx);
            });
            let window = if compact {
                cx.open_window(size(px(COMPACT_WIDTH), px(COMPACT_HEIGHT)), |w, cx| {
                    let view = cx.new(|cx| CompactView::new(store.clone(), w, cx));
                    Root::new(view, w, cx)
                })
            } else {
                cx.open_window(size(px(EXPANDED_WIDTH), px(EXPANDED_HEIGHT)), |w, cx| {
                    let view = cx.new(|cx| ExpandedView::new(store.clone(), w, cx));
                    Root::new(view, w, cx)
                })
            };
            let mut view = VisualTestContext::from_window(window.into(), cx);
            view.run_until_parked();
            // Start fully open, then allow the close animation. A hidden menu
            // must not survive the resolver even on the first frame back.
            cx.update(|cx| cx.set_reduce_motion(true));
            store.update(cx, |s, cx| {
                s.open_dialog(ActiveDialog::NoteMoreMenu(orig.id()), cx);
            });
            view.run_until_parked();
            assert!(view.debug_bounds("dropdown-backdrop").is_some());
            cx.update(|cx| cx.set_reduce_motion(false));
            store.update(cx, |s, cx| s.enter_resolve_conflict(orig.id(), cx));
            view.run_until_parked();
            assert!(store.read_with(cx, |s, _| s.inline_conflict.is_some()));
            assert!(view.debug_bounds("dropdown-backdrop").is_none());
            store.update(cx, AppStore::cancel_resolve_conflict);
            view.run_until_parked();
            assert!(view.debug_bounds("dropdown-backdrop").is_none());
            assert_eq!(
                store.read_with(cx, |s, _| s.editor_mode),
                EditorViewMode::Preview
            );
            let _ = window.update(cx, |_, w, _| w.remove_window());
        }
        engine.shutdown();
    }

    #[gpui::test]
    fn escape_from_resolver_restores_focused_edit_and_caret(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().expect("vault");
        let engine = test_engine(dir.path());
        let (orig, _) = conflicting_notes(&engine);
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        cx.update(|cx| {
            gpui_component::init(cx);
            sync_gpui_component_theme(false, cx);
        });
        let store = cx.new(|_| AppStore::new(engine.clone(), rt.handle().clone(), tx));
        store.update(cx, |s, cx| {
            s.select_note(orig.id(), false, cx);
            s.set_editor_mode(EditorViewMode::Edit, cx);
        });
        let expanded = cx.add_window(|w, cx| ExpandedView::new(store.clone(), w, cx));
        let editor = expanded
            .update(cx, |view, w, cx| {
                view.focus_body_for_test(3, w, cx);
                view.editor_for_test()
            })
            .expect("editor");
        cx.run_until_parked();
        store.update(cx, |s, cx| s.enter_resolve_conflict(orig.id(), cx));
        cx.run_until_parked();
        cx.simulate_keystrokes(expanded.into(), "escape");
        cx.run_until_parked();
        store.read_with(cx, |s, _| {
            assert_eq!(s.editor_mode, EditorViewMode::Edit);
            assert!(s.document_open() && s.inline_conflict.is_none());
            assert!(s.note_has_conflict(orig.id()));
        });
        assert_eq!(editor.read_with(cx, |ed, _| ed.selected_range()), 3..3);
        engine.shutdown();
    }

    #[gpui::test]
    fn public_resolver_survives_layout_and_peer_refresh(cx: &mut TestAppContext) {
        use aeronote_domain::EngineEvent;
        let dir = tempfile::tempdir().expect("vault");
        let engine = test_engine(dir.path());
        let (orig, sibling) = conflicting_notes(&engine);
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test fixture");
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel::<AsyncUiEvent>();
        cx.update(|cx| {
            gpui_component::init(cx);
            sync_gpui_component_theme(false, cx);
        });
        let store = cx.new(|_| AppStore::new(engine.clone(), rt.handle().clone(), tx));
        store.update(cx, |s, cx| {
            s.set_window_is_compact(false);
            s.select_note(orig.id(), false, cx);
            s.enter_resolve_conflict(orig.id(), cx);
            assert_eq!(s.editor_mode, EditorViewMode::ResolveConflict);
            assert_eq!(
                s.inline_conflict
                    .as_ref()
                    .expect("test fixture")
                    .selections
                    .len(),
                1
            );
            s.set_window_is_compact(true);
        });
        let handle = cx.open_window(size(px(COMPACT_WIDTH), px(COMPACT_HEIGHT)), |w, cx| {
            let view = cx.new(|cx| CompactView::new(store.clone(), w, cx));
            Root::new(view, w, cx)
        });
        let mut ctx = VisualTestContext::from_window(handle.into(), cx);
        ctx.run_until_parked();
        assert!(ctx.debug_bounds("compact-feed").is_none());
        store.update(&mut ctx, |s, cx| {
            assert!(s.document_open());
            s.toggle_inline_conflict_variant(0, 0, cx);
            let choices = s
                .inline_conflict
                .as_ref()
                .expect("review")
                .selections
                .clone();
            s.handle_async_event(
                AsyncUiEvent::EngineEventReceived(EngineEvent::PeerUpdated {
                    peer: aeronote_domain::PeerInfo {
                        id: aeronote_domain::PeerId::new("other").expect("test fixture"),
                        name: "Other".into(),
                        device_kind: DeviceKind::Mobile,
                        paired: true,
                        online: true,
                        local_ip: None,
                        paired_at: None,
                        last_synced_at: Some(chrono::Utc::now()),
                    },
                }),
                cx,
            );
            assert_eq!(s.editor_mode, EditorViewMode::ResolveConflict);
            assert_eq!(
                s.inline_conflict.as_ref().expect("review").selections,
                choices
            );
            let revision = s
                .inline_conflict
                .as_ref()
                .expect("review")
                .view
                .revision
                .clone();
            engine
                .resolve_note_conflicts(orig.id(), &revision, "Resolved".to_owned())
                .expect("remote save");
            s.handle_async_event(
                AsyncUiEvent::EngineEventReceived(EngineEvent::ConflictResolved {
                    conflict_note_id: sibling.id(),
                }),
                cx,
            );
            assert!(s.inline_conflict.is_none() && s.document_open());
            assert!(!s.note_has_conflict(orig.id()));
        });
        engine.shutdown();
    }

    #[gpui::test]
    fn multi_selection_and_scroll_follow_the_current_collection(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().expect("vault");
        let engine = test_engine(dir.path());
        for i in 0..24 {
            engine
                .create_note(CreateNoteRequest {
                    title: format!("Item {i}"),
                    content: "Body".into(),
                    tags: vec!["tag".into()],
                    private: false,
                    done: i >= 12,
                    pinned: false,
                })
                .expect("note");
        }
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        cx.update(|cx| {
            gpui_component::init(cx);
            cx.set_reduce_motion(true);
        });
        let store = cx.new(|_| AppStore::new(engine.clone(), rt.handle().clone(), tx));
        let id = store.update(cx, |s, cx| {
            s.set_window_is_compact(false);
            s.select_note(s.notes[0].id, false, cx);
            let id = s.notes[1].id;
            s.toggle_multi_mode(cx);
            s.handle_note_card_click(id, false, false, false, cx);
            s.set_window_is_compact(true);
            id
        });
        let handle = cx.open_window(size(px(COMPACT_WIDTH), px(COMPACT_HEIGHT)), |w, cx| {
            let view = cx.new(|cx| CompactView::new(store.clone(), w, cx));
            Root::new(view, w, cx)
        });
        let mut view = VisualTestContext::from_window(handle.into(), cx);
        view.run_until_parked();
        assert!(view.debug_bounds("compact-feed").is_some());
        store.update(&mut view, |s, cx| {
            assert!(s.multi_mode() && s.bulk_selected.contains(&id));
            assert!(!s.document_open());
            s.clear_bulk_selection(cx);
        });
        view.run_until_parked();
        let scroll = |view: &mut VisualTestContext, amount: f32| {
            let bounds = view.debug_bounds("compact-list-scroll").expect("list");
            view.simulate_event(gpui::ScrollEvent {
                position: bounds.center(),
                delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-amount))),
                ..Default::default()
            });
            view.run_until_parked();
        };
        let offset = |view: &VisualTestContext| {
            store.read_with(view, |s, _| s.collection_scroll().list.offset().y)
        };
        scroll(&mut view, 320.);
        let active = offset(&view);
        assert!(active < px(-200.));
        store.update(&mut view, |s, cx| s.set_tab(NoteTab::Archive, cx));
        view.run_until_parked();
        assert_eq!(offset(&view), px(0.));
        scroll(&mut view, 480.);
        let archive = offset(&view);
        assert!(archive < active);
        store.update(&mut view, |s, cx| s.set_tag_filter(Some("tag".into()), cx));
        view.run_until_parked();
        assert_eq!(offset(&view), px(0.));
        store.update(&mut view, AppStore::clear_filters);
        view.run_until_parked();
        assert_eq!(offset(&view), archive);
        for (tab, expected) in [(NoteTab::Active, active), (NoteTab::Archive, archive)] {
            store.update(&mut view, |s, cx| s.set_tab(tab, cx));
            view.run_until_parked();
            assert_eq!(offset(&view), expected);
        }
        engine.shutdown();
    }

    #[gpui::test]
    fn empty_archive_keeps_new_arrivals_and_undo_survives_sync(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().expect("vault");
        let engine = test_engine(dir.path());
        let archive = |title: &str| {
            engine
                .create_note(CreateNoteRequest {
                    title: title.into(),
                    content: "Text".into(),
                    tags: vec![],
                    private: false,
                    done: true,
                    pinned: false,
                })
                .expect("archived note")
                .id()
        };
        let first = archive("First");
        let moved = archive("Unarchived on phone");
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let store = cx.new(|_| AppStore::new(engine.clone(), rt.handle().clone(), tx));
        store.update(cx, |s, cx| {
            s.set_tab(NoteTab::Archive, cx);
            s.set_search_query("First".into(), cx);
            s.confirm_empty_archive(cx);
            assert!(s.dialog.is_none());
            s.clear_filters(cx);
            s.confirm_empty_archive(cx);
            let new = archive("New arrival");
            engine.toggle_done(moved).expect("remote change");
            s.empty_archive(cx);
            assert!(engine.get_note(first).is_err());
            assert!(engine.get_note(new).expect("new").frontmatter.done);
            assert!(!engine.get_note(moved).expect("moved").frontmatter.done);
            s.handle_async_event(AsyncUiEvent::Toast("Synced".into()), cx);
            s.undo_last_action(cx);
            assert_eq!(s.notes.len(), 2);
            assert!(s.notes.iter().any(|n| n.title == "First" && n.id == first));
            assert!(s.notes.iter().any(|n| n.id == new));
        });
        engine.shutdown();
    }

    #[cfg(debug_assertions)]
    #[gpui::test]
    fn expanded_assistant_fits_until_activity_is_opened(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().expect("test fixture");
        let engine = test_engine(dir.path());
        engine.record_mcp_audit(aeronote_app::McpAuditEntry {
            client: "stdio".into(),
            tool: "list_notes".into(),
            outcome: "ok".into(),
            target: None,
            timestamp: chrono::Utc::now(),
            success: true,
        });
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        cx.update(|cx| {
            gpui_component::init(cx);
            sync_gpui_component_theme(true, cx);
        });
        let store = cx.new(|_| AppStore::new(engine.clone(), rt.handle().clone(), tx));
        let scroll = store.update(cx, |s, cx| {
            s.set_window_is_compact(false);
            s.set_nav(NavDestination::Mcp, cx);
            s.settings.mcp_enabled = true;
            s.mcp_scroll.clone()
        });
        let handle = cx.open_window(size(px(EXPANDED_WIDTH), px(EXPANDED_HEIGHT)), |w, cx| {
            let view = cx.new(|cx| ExpandedView::new(store.clone(), w, cx));
            Root::new(view, w, cx)
        });
        let mut view = VisualTestContext::from_window(handle.into(), cx);
        view.run_until_parked();
        let toggle = |view: &mut VisualTestContext| {
            view.debug_bounds("activity-toggle")
                .expect("activity header")
        };
        assert_eq!(
            scroll.max_offset().y,
            px(0.),
            "idle page must fit with recent activity"
        );
        let header = toggle(&mut view);
        assert!(header.bottom() < scroll.bounds().bottom());
        view.simulate_click(header.center(), gpui::Modifiers::default());
        view.run_until_parked();
        assert!(view.debug_bounds("activity-body").is_some());
        assert!(scroll.max_offset().y > px(0.));
        let header = toggle(&mut view);
        view.simulate_click(header.center(), gpui::Modifiers::default());
        view.run_until_parked();
        assert_eq!(
            scroll.max_offset().y,
            px(0.),
            "collapsing should remove the scrollbar"
        );
        engine.shutdown();
    }

    #[cfg(debug_assertions)]
    #[gpui::test]
    fn compact_activity_reveals_grouped_requests_after_scrolling(cx: &mut TestAppContext) {
        use gpui::{ScrollDelta, ScrollEvent, ScrollSource, TouchPhase, point};
        let dir = tempfile::tempdir().expect("test fixture");
        let engine = test_engine(dir.path());
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        cx.update(|cx| {
            gpui_component::init(cx);
            sync_gpui_component_theme(true, cx);
        });
        let store = cx.new(|_| AppStore::new(engine.clone(), rt.handle().clone(), tx));
        store.update(cx, |s, cx| {
            s.set_window_is_compact(true);
            s.set_nav(NavDestination::Mcp, cx);
        });
        let handle = cx.open_window(size(px(COMPACT_WIDTH), px(COMPACT_HEIGHT)), |w, cx| {
            let view = cx.new(|cx| CompactView::new(store.clone(), w, cx));
            Root::new(view, w, cx)
        });
        let mut view = VisualTestContext::from_window(handle.into(), cx);
        view.run_until_parked();
        assert!(view.debug_bounds("activity-toggle").is_none());
        for tool in [
            "list_notes",
            "list_notes",
            "list_conflicts",
            "search_notes",
            "search_notes",
            "search_notes",
            "search_notes",
            "read_note",
            "list_notes",
        ] {
            engine.record_mcp_audit(aeronote_app::McpAuditEntry {
                client: "stdio".into(),
                tool: tool.into(),
                outcome: "ok".into(),
                target: None,
                timestamp: chrono::Utc::now(),
                success: true,
            });
        }
        let scroll = store.update(&mut view, |s, cx| {
            s.reload_all_sync();
            cx.notify();
            s.mcp_scroll.clone()
        });
        let settle = |view: &mut VisualTestContext| {
            for _ in 0..40 {
                view.background_executor
                    .advance_clock(std::time::Duration::from_millis(16));
                view.update(gpui::Window::simulate_next_frame);
                view.run_until_parked();
            }
        };
        settle(&mut view);
        assert!(view.debug_bounds("activity-body").is_none());
        view.simulate_mouse_move(scroll.bounds().center(), None, gpui::Modifiers::default());
        view.simulate_event(ScrollEvent {
            position: scroll.bounds().center(),
            delta: ScrollDelta::Lines(point(0., -30.)),
            modifiers: gpui::Modifiers::default(),
            source: ScrollSource::Pointer,
            touch_phase: TouchPhase::Moved,
        });
        settle(&mut view);
        let header = view
            .debug_bounds("activity-toggle")
            .expect("collapsed history");
        assert!(
            header.bottom() <= scroll.bounds().bottom(),
            "header={header:?} viewport={:?} offset={:?} max={:?}",
            scroll.bounds(),
            scroll.offset(),
            scroll.max_offset()
        );
        view.simulate_click(header.center(), gpui::Modifiers::default());
        settle(&mut view);
        let body = view
            .debug_bounds("activity-body")
            .expect("expanded history");
        assert!(body.top() >= scroll.bounds().top() && body.bottom() <= scroll.bounds().bottom());
        let header = view
            .debug_bounds("activity-toggle")
            .expect("expanded header");
        view.simulate_click(header.center(), gpui::Modifiers::default());
        settle(&mut view);
        assert!(view.debug_bounds("activity-body").is_none());
        engine.shutdown();
    }

    #[gpui::test]
    fn compact_tabs_fit_with_long_tag(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().expect("test fixture");
        let engine = test_engine(dir.path());
        let long = "averylongtagthatdoesnotfitwithouttruncation";
        for done in [true, false] {
            engine
                .create_note(CreateNoteRequest {
                    title: format!("Plan {done}"),
                    content: "notes".into(),
                    tags: vec![long.to_string()],
                    private: false,
                    done,
                    pinned: false,
                })
                .expect("test fixture");
        }
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test fixture");
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel::<AsyncUiEvent>();
        cx.update(|cx| {
            gpui_component::init(cx);
            sync_gpui_component_theme(false, cx);
        });
        let store = cx.new(|_| AppStore::new(engine.clone(), rt.handle().clone(), tx));
        store.update(cx, |s, _| s.set_window_is_compact(true));
        let handle = cx.open_window(size(px(COMPACT_WIDTH), px(COMPACT_HEIGHT)), |w, cx| {
            let view = cx.new(|cx| CompactView::new(store.clone(), w, cx));
            Root::new(view, w, cx)
        });
        let mut ctx = VisualTestContext::from_window(handle.into(), cx);
        ctx.run_until_parked();
        for tab in [NoteTab::Active, NoteTab::Archive] {
            store.update(&mut ctx, |s, cx| s.set_tab(tab, cx));
            for tag in [None, Some(long.into())] {
                store.update(&mut ctx, |s, cx| s.set_tag_filter(tag.clone(), cx));
                ctx.run_until_parked();
                let active_tab = ctx
                    .debug_bounds("expanded-tab-active")
                    .expect("active tab bounds");
                let archived_tab = ctx
                    .debug_bounds("expanded-tab-archived")
                    .expect("archived tab bounds");
                let tag_button = ctx
                    .debug_bounds("compact-tag-button")
                    .expect("tag button bounds");
                let multi_toggle = ctx
                    .debug_bounds("compact-multi-toggle")
                    .expect("multi-select button bounds");
                assert!(
                    active_tab.right() <= archived_tab.left()
                        && archived_tab.right() <= tag_button.left()
                        && tag_button.right() <= multi_toggle.left()
                        && multi_toggle.right() <= px(COMPACT_WIDTH)
                );
            }
        }
        engine.shutdown();
    }

    #[cfg(debug_assertions)]
    #[gpui::test]
    fn expanded_edit_toast_clears_formatting_toolbar_and_pin_setting_persists(
        cx: &mut TestAppContext,
    ) {
        let dir = tempfile::tempdir().expect("test fixture");
        let engine = test_engine(dir.path());
        engine
            .create_note(CreateNoteRequest {
                title: "Draft".into(),
                content: "Body text".into(),
                tags: vec![],
                private: false,
                done: false,
                pinned: false,
            })
            .expect("seed note");
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        cx.update(|cx| {
            gpui_component::init(cx);
            sync_gpui_component_theme(true, cx);
        });
        let store = cx.new(|_| AppStore::new(engine.clone(), rt.handle().clone(), tx));
        store.update(cx, |s, cx| {
            s.set_window_is_compact(false);
            s.set_editor_mode(EditorViewMode::Edit, cx);
            s.show_toast("Saved", cx);
            assert!(!s.settings.pin_expanded_window);
            s.toggle_pin_expanded_window(cx);
            assert!(s.settings.pin_expanded_window);
        });
        assert!(engine.settings().expect("settings").pin_expanded_window);

        let handle = cx.open_window(size(px(EXPANDED_WIDTH), px(EXPANDED_HEIGHT)), |w, cx| {
            let view = cx.new(|cx| ExpandedView::new(store.clone(), w, cx));
            Root::new(view, w, cx)
        });
        let mut view = VisualTestContext::from_window(handle.into(), cx);
        for _ in 0..20 {
            view.background_executor
                .advance_clock(std::time::Duration::from_millis(16));
            view.update(gpui::Window::simulate_next_frame);
            view.run_until_parked();
        }
        let toast_edit = view
            .debug_bounds("orbit-toast-pill")
            .expect("toast bounds in edit mode");
        let toolbar = view
            .debug_bounds("expanded-format-strip")
            .expect("formatting toolbar bounds");
        assert!(
            toast_edit.bottom() <= toolbar.top(),
            "toast {toast_edit:?} should sit above toolbar {toolbar:?}"
        );

        store.update(&mut view, |s, cx| {
            s.set_editor_mode(EditorViewMode::Preview, cx);
            s.show_toast("Preview toast", cx);
        });
        for _ in 0..20 {
            view.background_executor
                .advance_clock(std::time::Duration::from_millis(16));
            view.update(gpui::Window::simulate_next_frame);
            view.run_until_parked();
        }
        let toast_preview = view
            .debug_bounds("orbit-toast-pill")
            .expect("toast bounds in preview mode");
        assert!(
            toast_preview.bottom() > toast_edit.bottom(),
            "preview toast {toast_preview:?} should return near bottom edge below edit toast {toast_edit:?}"
        );
        engine.shutdown();
    }

    #[gpui::test]
    fn hide_to_tray_tooltip_aligns_flush_and_reopen_blocks_phantom_hover(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().expect("tempdir");
        let engine = test_engine(dir.path());
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("rt");
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();

        cx.update(|cx| {
            gpui_component::init(cx);
            sync_gpui_component_theme(true, cx);
        });
        let store = cx.new(|_| AppStore::new(engine.clone(), rt.handle().clone(), tx));
        store.update(cx, |s, cx| {
            s.set_window_is_compact(false);
            s.set_nav(NavDestination::Settings, cx);
        });

        let handle = cx.open_window(size(px(EXPANDED_WIDTH), px(EXPANDED_HEIGHT)), |w, cx| {
            let view = cx.new(|cx| ExpandedView::new(store.clone(), w, cx));
            Root::new(view, w, cx)
        });
        let mut view = VisualTestContext::from_window(handle.into(), cx);
        view.run_until_parked();

        // Simulate Linux Wayland CSD client_inset (20px) + compositor configure (`bounds_changed`).
        view.update(|window, cx| {
            window.set_client_inset(px(20.0));
            window.bounds_changed(cx);
        });
        view.background_executor
            .advance_clock(std::time::Duration::from_millis(400));
        view.run_until_parked();

        // Before any real pointer event, PointerEntranceGuard must keep mouse offscreen even
        // after `bounds_changed()` reloads `platform_window.mouse_position()`.
        let mouse_before = view.update(|window, _| window.mouse_position());
        assert!(
            mouse_before.x < px(-5_000.0),
            "fresh window must keep pointer offscreen after bounds_changed: {mouse_before:?}"
        );
        assert!(
            view.debug_bounds("orbit-tooltip-pill").is_none(),
            "no phantom tooltip should show before real pointer entry"
        );

        // Let the initial page-reveal entrance settle before querying button bounds.
        for _ in 0..20 {
            view.background_executor
                .advance_clock(std::time::Duration::from_millis(16));
            view.update(gpui::Window::simulate_next_frame);
            view.run_until_parked();
        }

        // Now deliver a real pointer move over the top-right Hide to tray button.
        let btn_bounds = view
            .debug_bounds("expanded-panel-close-btn")
            .expect("expanded panel hide button bounds");
        view.simulate_mouse_move(btn_bounds.center(), None, gpui::Modifiers::default());
        view.background_executor
            .advance_clock(std::time::Duration::from_millis(400));
        view.run_until_parked();

        let btn_bounds = view
            .debug_bounds("expanded-panel-close-btn")
            .expect("expanded panel hide button bounds after settle");
        let tip_bounds = view
            .debug_bounds("orbit-tooltip-pill")
            .expect("Hide to tray tooltip must render on real hover");
        let right_delta = (f32::from(tip_bounds.right()) - f32::from(btn_bounds.right())).abs();
        assert!(
            right_delta <= 2.0,
            "Hide to tray tooltip right edge must align flush with button (btn={btn_bounds:?}, tip={tip_bounds:?})"
        );
        assert!(
            tip_bounds.top() >= btn_bounds.bottom(),
            "Hide to tray tooltip must sit below button (btn={btn_bounds:?}, tip={tip_bounds:?})"
        );

        engine.shutdown();
    }
}
