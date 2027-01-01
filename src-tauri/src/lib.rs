pub(crate) mod identity;
pub(crate) mod launch;
pub mod modules;

use modules::{
    agent, agent_feed, agent_history, aliases, api_client, collab, companion, computer_use, control, dap, docker,
    extensions, fs, git, git_review, harness, history, lsp, mcp, net, notch_window, project_memory,
    pty, quick_composer, quota, rdp, remote, secrets, serial, shell, ssh_native, teams, tray,
    tunnel, vibrancy, web_server, workspace,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Instant;
#[cfg(target_os = "macos")]
use tauri::PhysicalPosition;
use tauri::{Emitter, Manager, WindowEvent};
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use tauri::{WebviewUrl, WebviewWindowBuilder};
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use tauri_plugin_window_state::StateFlags;

pub(crate) fn dirs_home() -> Option<String> {
    #[cfg(target_os = "android")]
    {
        Some(
            crate::modules::bootstrap::home_dir()
                .to_string_lossy()
                .into_owned(),
        )
    }
    #[cfg(not(target_os = "android"))]
    {
        if let Some(home) = std::env::var_os("HOME") {
            let home = home.to_string_lossy().into_owned();
            if !home.is_empty() {
                return Some(home);
            }
        }
        if let Some(userprofile) = std::env::var_os("USERPROFILE") {
            let up = userprofile.to_string_lossy().into_owned();
            if !up.is_empty() {
                return Some(up);
            }
        }
        dirs::home_dir().map(|h| h.to_string_lossy().into_owned())
    }
}

pub(crate) struct PasswdIdentity {
    pub home: String,
    pub user: String,
    pub shell: String,
}

pub(crate) fn passwd_identity() -> Option<PasswdIdentity> {
    let user = std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .ok()?;
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .ok()?;
    let shell = std::env::var("SHELL").unwrap_or_else(|_| {
        if cfg!(windows) {
            "cmd.exe".to_string()
        } else {
            "/bin/sh".to_string()
        }
    });
    Some(PasswdIdentity { home, user, shell })
}

#[derive(Default)]
struct ExitCoordinator(AtomicBool);

#[tauri::command]
fn app_exit_after_flush(app: tauri::AppHandle, state: tauri::State<'_, ExitCoordinator>) {
    state.0.store(true, Ordering::Release);
    app.exit(0);
}

#[tauri::command]
#[cfg(target_os = "android")]
fn bootstrap_status() -> bool {
    let marker = modules::bootstrap::rootfs_dir().join(".voktty_bootstrapped");
    marker.exists()
}

#[tauri::command]
#[cfg(not(target_os = "android"))]
fn bootstrap_status() -> bool {
    true
}

#[tauri::command]
#[cfg(not(target_os = "android"))]
async fn open_settings_window(app: tauri::AppHandle, tab: Option<String>) -> Result<(), String> {
    let url_path = match tab.as_deref() {
        Some(t) if !t.is_empty() => format!("settings.html?tab={}", t),
        _ => "settings.html".to_string(),
    };

    if let Some(window) = app.get_webview_window("settings") {
        let _ = window.set_always_on_top(true);
        let _ = window.show();
        let _ = window.set_focus();
        if let Some(t) = tab.as_deref().filter(|s| !s.is_empty()) {
            // emit() serializes via JSON — no string-escape footgun, unlike
            // eval() with format!(). Frontend listens via Tauri event API.
            let _ = window.emit("voktty:settings-tab", t);
        }
        return Ok(());
    }

    let builder = WebviewWindowBuilder::new(&app, "settings", WebviewUrl::App(url_path.into()))
        .title("Settings")
        .inner_size(1020.0, 720.0)
        .min_inner_size(880.0, 600.0)
        .resizable(true)
        .center()
        .visible(false)
        // Keep settings above the main app window so it doesn't get hidden
        // when the user clicks back into the editor or terminal (#33).
        .always_on_top(true);

    #[cfg(target_os = "macos")]
    let builder = builder
        .title_bar_style(tauri::TitleBarStyle::Overlay)
        .hidden_title(true);

    // On Linux/Windows we render our own titlebar, so drop native chrome
    // and make the window transparent.
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    let builder = builder.decorations(false).transparent(true);

    let window = builder.build().map_err(|e| e.to_string())?;

    // Some Linux compositors (GNOME/Mutter with CSD-by-default) ignore the
    // builder-time decorations flag — re-assert it after realize.
    #[cfg(target_os = "linux")]
    {
        let _ = window.set_decorations(false);
    }

    #[cfg(target_os = "windows")]
    {
        let _ = vibrancy::apply_rounded_corners(&window.as_ref().window());
    }

    #[cfg(target_os = "macos")]
    if let Some(main) = app.get_webview_window("main") {
        let main_pos = main.outer_position().unwrap_or_default();
        let main_size = main.outer_size().unwrap_or_default();
        let settings_size = window.outer_size().unwrap_or_default();
        let x = main_pos.x + ((main_size.width as i32 - settings_size.width as i32) / 2);
        let y = main_pos.y + ((main_size.height as i32 - settings_size.height as i32) / 2);
        if x > 0 && y > 0 {
            let _ = window.set_position(PhysicalPosition::new(x, y));
        } else {
            let _ = window.center();
        }
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let _ = window;

    Ok(())
}

#[tauri::command]
#[cfg(target_os = "android")]
async fn open_settings_window(app: tauri::AppHandle, tab: Option<String>) -> Result<(), String> {
    if let Some(t) = tab.as_deref().filter(|s| !s.is_empty()) {
        let _ = app.emit("voktty:settings-tab", t);
    }
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let startup_started = Instant::now();
    #[cfg(windows)]
    {
        let args: Vec<String> = std::env::args().collect();
        if matches!(
            args.get(1).map(String::as_str),
            Some("__voktty_notify" | "__terax_notify")
        ) {
            if let (Some(agent), Some(event)) = (args.get(2), args.get(3)) {
                agent::emit_conout_marker(agent, event);
            }
            use std::io::Write;
            let mut out = std::io::stdout();
            let _ = out.write_all(b"{}");
            let _ = out.flush();
            std::process::exit(0);
        }
    }

    let launch_queue = launch::LaunchQueue::default();
    let initial_request = launch::parse_argv(
        launch::LaunchSource::ColdStart,
        std::env::args(),
        std::env::current_dir()
            .ok()
            .map(|path| path.to_string_lossy().into_owned()),
    );
    let cli_dir = launch::workspace_dir(&initial_request);
    launch_queue.enqueue(initial_request);
    workspace::init_launch_cwd(cli_dir.as_deref());
    let control_state = control::ControlState::default();
    let control_for_setup = control_state.clone();

    let builder = tauri::Builder::default()
        .manage(remote::attachments::Drops::default())
        .on_window_event(|window, event| {
            if let WindowEvent::DragDrop(tauri::DragDropEvent::Drop { paths, .. }) = event {
                window.state::<remote::attachments::Drops>().record(window.label(), paths);
            }
        })
        .on_webview_event(|view, event| {
            if let tauri::WebviewEvent::DragDrop(tauri::DragDropEvent::Drop { paths, .. }) = event {
                view.state::<remote::attachments::Drops>().record(view.window().label(), paths);
            }
        });
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let builder = builder.plugin(tauri_plugin_single_instance::init(|app, args, cwd| {
        launch::focus_main_window(app);
        let request = launch::parse_argv(launch::LaunchSource::SecondInstance, args, Some(cwd));
        launch::enqueue_and_emit(app, request);
    }));
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let builder = builder.plugin(tauri_plugin_clipboard_manager::init());
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let builder = builder
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(
            tauri_plugin_window_state::Builder::new()
                .with_state_flags(StateFlags::all() & !StateFlags::VISIBLE)
                // The notch overlay sizes and places itself on every show; a restored
                // size from an expanded card would leave a transparent window over the desktop.
                .with_denylist(&[notch_window::NOTCH_LABEL])
                .build(),
        )
        .plugin(tauri_plugin_autostart::Builder::new().build());

    builder
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_store::Builder::new().build())
        .plugin(tauri_plugin_os::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(
            tauri_plugin_log::Builder::new()
                .level(tauri_plugin_log::log::LevelFilter::Info)
                .build(),
        )
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .setup(move |_app| {
            _app.manage(project_memory::NativeMemoryApplication::capture(
                _app.handle(),
            ));
            if cfg!(debug_assertions) {
                log::debug!(
                    "startup setup reached in {} ms",
                    startup_started.elapsed().as_millis()
                );
            }
            harness::host::reap_orphaned_harness_processes();
            harness::reminders::init(_app.handle());
            #[cfg(target_os = "macos")]
            harness::notifications::install_delegate(&_app.handle());
            // TCP bind + descriptor-file write + stale-launcher sweep + CLI
            // launcher prep are all blocking I/O; do them off the setup()
            // path so they can't delay the main window's first frame. The
            // control server isn't needed until a terminal actually spawns
            // a shell (ControlState::shell_env degrades to None gracefully
            // until `runtime` is populated), so this is safe to background.
            let control_app = _app.handle().clone();
            let control_state = control_for_setup.clone();
            thread::spawn(move || {
                if let Err(error) = control::start(control_app, control_state) {
                    log::warn!("could not start Voktty control server: {error}");
                }
            });
            if let Err(e) = tray::setup_tray(_app.handle()) {
                log::warn!("could not setup system tray: {e}");
            }
            // Tie settings lifecycle to the main window so settings closes when main closes.
            if let Some(main) = _app.get_webview_window("main") {
                if _app
                    .state::<project_memory::NativeMemoryApplication>()
                    .attach_window(&main)
                    .is_err()
                {
                    log::warn!("could not bind native project memory window ownership");
                }
                #[cfg(target_os = "windows")]
                {
                    let _ = vibrancy::apply_rounded_corners(&main.as_ref().window());
                }
                let handle = _app.handle().clone();
                main.on_window_event(move |event| {
                    if matches!(
                        event,
                        WindowEvent::CloseRequested { .. } | WindowEvent::Destroyed
                    ) {
                        modules::window::forget_quit_window(&handle, "main");
                        if let Some(settings) = handle.get_webview_window("settings") {
                            let _ = settings.close();
                        }
                        if let Some(notch) = handle.get_webview_window(notch_window::NOTCH_LABEL) {
                            let _ = notch.close();
                        }
                    }
                });
            }
            #[cfg(target_os = "android")]
            {
                let app_handle = _app.handle().clone();
                tauri::async_runtime::spawn_blocking(move || {
                    if let Err(e) = modules::bootstrap::ensure_bootstrapped(Some(&app_handle)) {
                        log::error!("bootstrap failed: {e}");
                    }
                });
            }
            Ok(())
        })
        .manage(pty::PtyState::default())
        .manage(serial::SerialState::default())
        .manage(remote::RemoteState::default())
        .manage(tunnel::TunnelState::default())
        .manage(control_state)
        .manage(shell::ShellState::default())
        .manage(dap::DapState::default())
        .manage(secrets::SecretsState::default())
        .manage(fs::watch::FsWatchState::default())
        .manage(history::HistoryState::default())
        .manage(web_server::WebServerState::default())
        .manage(lsp::LspState::default())
        .manage(fs::grep::ContentSearchState::default())
        .manage({
            let registry = workspace::WorkspaceRegistry::default();
            workspace::bootstrap_registry(&registry);
            if let Some(ref launch_dir) = cli_dir {
                let _ = registry.authorize(launch_dir);
            }
            registry
        })
        .manage(launch_queue)
        .manage(ExitCoordinator::default())
        .manage(fs::replace::WorkspaceReplaceState::default())
        .manage(rdp::RdpState::default())
        .manage(ssh_native::state::SshNativeState::new())
        .manage(ssh_native::sftp::commands::new_state())
        .manage(ssh_native::sftp::transfer::jobs::new_state())
        .manage(collab::CollabState::default())
        .manage(collab::CollabGuestState::default())
        .manage(companion::CompanionState::default())
        .manage(mcp::McpManagerState::default())
        .manage(agent_history::AgentHistoryState::new())
        .manage(git_review::GitReviewState::default())
        .manage(harness::host::HarnessHost::new())
        .manage({
            let checkpoints_dir = dirs::data_dir()
                .unwrap_or_else(|| std::path::PathBuf::from("."))
                .join("voktty")
                .join("checkpoints");
            harness::checkpoint::CheckpointStore::new(checkpoints_dir)
        })
        .manage({
            let db_path = dirs::data_dir()
                .unwrap_or_else(|| std::path::PathBuf::from("."))
                .join("voktty")
                .join("harness.db");
            harness::session_store::SessionStoreState::new(db_path)
        })
        .manage(quick_composer::QuickComposerState::default())
        .manage(harness::window_transfer::WindowTransferState::new())
        .manage(harness::remote_connections::RemoteConnections::default())
        .invoke_handler(fs::watch::dispatch::handler(tauri::generate_handler![
            bootstrap_status,
            project_memory::commands::project_memory_open,
            project_memory::commands::project_memory_close,
            project_memory::commands::project_memory_select,
            project_memory::commands::project_memory_discover,
            project_memory::commands::documents::project_memory_documents,
            project_memory::commands::documents::project_memory_history,
            project_memory::commands::handoff::project_memory_handoff,
            project_memory::commands::deployment::project_memory_detect_inputs,
            project_memory::commands::deployment::project_memory_preview,
            project_memory::commands::deployment::project_memory_confirm_preview,
            project_memory::commands::deployment::project_memory_cancel_preview,
            project_memory::commands::deployment::recovery::project_memory_review_recovery,
            project_memory::commands::deployment::recovery::project_memory_confirm_recovery,
            project_memory::commands::deployment::recovery::project_memory_cancel_recovery,
            project_memory::commands::context::project_memory_context_open,
            project_memory::commands::context::project_memory_context_bind,
            project_memory::commands::context::project_memory_context_read,
            project_memory::commands::context::project_memory_context_close,
            launch::launch_bootstrap,
            launch::launch_frontend_ready,
            launch::launch_acknowledge,
            app_exit_after_flush,
            pty::pty_open,
            pty::pty_write,
            pty::pty_resize,
            pty::pty_close,
            pty::pty_close_all,
            pty::pty_has_foreground_process,
            pty::pty_has_foreground_job,
            pty::pty_shell_name,
            pty::pty_list_shells,
            remote::remote_open,
            remote::remote_ssh_prompt_answer,
            remote::remote_request,
            remote::remote_tunnel_open,
            remote::remote_tunnel_close,
            remote::remote_close,
            remote::remote_pty_open,
            remote::remote_pty_write,
            remote::remote_pty_resize,
            remote::remote_pty_close,
            remote::remote_pty_get_cwd,
            remote::remote_watch_add,
            remote::remote_watch_remove,
            remote::remote_watch_add_tree,
            remote::remote_watch_remove_tree,
            remote::ssh_ping,
            remote::ssh_fetch_metrics,
            remote::ssh_upload_files,
            remote::attachments::terminal_upload_attachment,
            remote::attachments::terminal_cancel_attachment,
            remote::attachments::terminal_clipboard_attachment,
            remote::ssh_download_files,
            remote::ssh_list_multiplexer_sessions,
            remote::host_local_metrics,
            fs::tree::list_subdirs,
            fs::tree::fs_read_dir,
            fs::file::fs_pick_file,
            fs::file::fs_pick_folder,
            fs::file::fs_read_file,
            fs::file::fs_is_network_path,
            fs::file::fs_read_binary_file,
            fs::file::fs_write_file,
            fs::file::fs_stat,
            fs::file::fs_canonicalize,
            fs::mutate::fs_create_file,
            fs::mutate::fs_create_dir,
            fs::mutate::fs_rename,
            fs::mutate::fs_delete,
            fs::mutate::fs_inspect_operation_path,
            fs::mutate::fs_write_operation_file,
            fs::mutate::fs_remove_operation_file,
            fs::mutate::fs_remove_empty_operation_directory,
            fs::mutate::fs_copy,
            fs::watch::fs_watch_add,
            fs::watch::fs_watch_remove,
            fs::watch::fs_watch_add_tree,
            fs::watch::fs_watch_remove_tree,
            lsp::lsp_detect,
            lsp::lsp_host_pid,
            lsp::lsp_resolve_root,
            lsp::lsp_spawn,
            lsp::lsp_send,
            lsp::lsp_kill,
            fs::search::fs_search,
            fs::search::fs_list_files,
            fs::grep::fs_grep,
            fs::grep::fs_grep_interactive,
            fs::grep::fs_grep_workspace,
            fs::grep::fs_grep_workspace_cancel,
            fs::replace::fs_replace_preview,
            fs::replace::fs_replace_apply,
            fs::replace::fs_workspace_edit_preview,
            fs::replace::fs_workspace_edit_apply,
            fs::grep::fs_glob,
            git::commands::git_resolve_repo,
            git::commands::git_panel_snapshot,
            git::commands::git_history_metadata,
            git::commands::git_status,
            git::commands::git_diff,
            git::commands::git_diff_content,
            git::commands::git_stage,
            git::commands::git_unstage,
            git::commands::git_stage_hunk,
            git::commands::git_discard,
            git::commands::git_commit,
            git::commands::git_fetch,
            git::commands::git_pull_ff_only,
            git::commands::git_push,
            git::commands::git_log,
            git::commands::git_show_commit,
            git::commands::git_commit_files,
            git::commands::git_commit_file_diff,
            git::commands::git_remote_url,
            git::commands::git_list_branches,
            git::commands::git_checkout_branch,
            git::commands::git_worktree_add,
            git::commands::git_worktree_remove,
            git::worktrees::git_worktrees,
            git::worktrees::git_worktree_create,
            git::worktrees::git_worktree_delete,
            git::worktrees::ensure_agent_worktree,
            teams::team_approve_generic_command,
            teams::team_revoke_generic_command,
            teams::team_is_generic_command_approved,
            teams::team_read_generic_approvals,
            teams::team_verify_generic_launch,
            teams::team_save_host_mapping,
            teams::team_remove_host_mapping,
            teams::team_get_host_mapping,
            teams::team_read_host_mappings,
            teams::verdicts::team_record_verdict,
            teams::verdicts::team_read_verdicts,
            git::commands::git_add_safe_directory,
            git::commands::git_init,
            git::commands::git_clone,
            git::commands::git_publish,
            git::commands::git_undo_commit,
            git::commands::git_revert_commit,
            git::commands::git_branch_from_commit,
            git::commands::git_cherry_pick_commit,
            git::commands::git_stash_list,
            git::commands::git_stash_save,
            git::commands::git_stash_apply,
            git::commands::git_stash_pop,
            git::commands::git_stash_drop,
            git::commands::git_tag_list,
            git::commands::git_tag_create,
            git::commands::git_tag_delete,
            git::commands::git_tag_push,
            git::commands::git_operation_status,
            git::commands::git_operation_abort,
            git::commands::git_operation_continue,
            git::commands::git_blame,
            git::commands::git_compare_branches,
            shell::shell_run_command,
            shell::shell_session_open,
            shell::shell_session_run,
            shell::shell_session_close,
            shell::shell_bg_spawn,
            shell::shell_bg_logs,
            shell::shell_bg_kill,
            shell::shell_bg_list,
            dap::dap_start,
            dap::dap_send,
            dap::dap_poll,
            dap::dap_stop,
            workspace::wsl_list_distros,
            workspace::wsl_default_distro,
            workspace::wsl_home,
            workspace::workspace_authorize,
            workspace::workspace_current_dir,
            control::control_frontend_ready,
            control::control_respond,
            control::control_register_agent_token,
            control::handoff::delegation::control_review_split,
            control::control_revoke_agent_token,
            aliases::aliases_get_config_path,
            aliases::aliases_get_state,
            aliases::aliases_save_user,
            aliases::aliases_toggle_alias,
            aliases::aliases_reset_alias,
            open_settings_window,
            notch_window::notch_window_show,
            notch_window::notch_window_fit,
            notch_window::notch_window_hide,
            agent_feed::agent_feed_poll,
            agent::agent_enable_hooks,
            agent::agent_hooks_status,
            secrets::secrets_get,
            secrets::secrets_set,
            secrets::secrets_delete,
            secrets::secrets_get_all,
            computer_use::computer_use_probe,
            mcp::manager::mcp_upsert_server,
            mcp::manager::mcp_list_servers,
            mcp::manager::mcp_connect_server,
            mcp::manager::mcp_disconnect_server,
            mcp::manager::mcp_restart_server,
            mcp::manager::mcp_remove_server,
            mcp::manager::mcp_set_bearer_credential,
            mcp::manager::mcp_credential_status,
            mcp::manager::mcp_revoke_credentials,
            mcp::manager::mcp_begin_oauth,
            mcp::manager::mcp_oauth_flow_status,
            mcp::runtime::mcp_create_tool_snapshot,
            mcp::runtime::mcp_get_tool_snapshot,
            mcp::runtime::mcp_decide_tool_call,
            mcp::runtime::mcp_resolve_tool_approval,
            mcp::runtime::mcp_call_snapshot_tool,
            mcp::runtime::mcp_cancel_tool_call,
            mcp::runtime::mcp_recent_tool_audit,
            net::lm_ping,
            net::ai_http_request,
            net::ai_http_stream,
            api_client::api_client_send_request,
            api_client::api_client_stream_request,
            api_client::api_client_cancel_request,
            api_client::api_client_run_scenario,
            api_client::api_client_dispatch_webhook,
            history::history_suggest,
            history::history_commands,
            history::history_record,
            history::history_list,
            history::history_export,
            history::history_import,
            history::history_delete_entry,
            history::history_clear,
            vibrancy::window_backdrop_kind,
            vibrancy::window_set_backdrop,
            vibrancy::window_materials,
            vibrancy::window_set_corner_preference,
            web_server::web_server_start,
            web_server::web_server_stop,
            web_server::web_server_get_for_path,
            web_server::web_server_list,
            web_server::web_server_proxy_url,
            web_server::web_server_resolve_element_source,
            tray::tray_toggle_window,
            tray::tray_hide_window,
            tray::tray_show_window,
            tray::tray_set_language,
            extensions::extensions_get_dir,
            extensions::extensions_list,
            extensions::extensions_read_code,
            extensions::extensions_open_dir,
            extensions::extensions_delete,
            serial::serial_list_ports,
            serial::serial_open,
            serial::serial_write,
            serial::serial_close,
            serial::serial_set_signals,
            docker::docker_ping,
            docker::docker_list_containers,
            docker::docker_container_action,
            docker::docker_get_stats,
            docker::docker_get_logs,
            tunnel::ssh_tunnel_start,
            tunnel::ssh_tunnel_stop,
            tunnel::ssh_tunnel_list,
            tunnel::ssh_tunnel_stop_all,
            rdp::rdp_connect,
            rdp::rdp_send_input,
            rdp::rdp_disconnect,
            rdp::rdp_launch_native,
            rdp::rdp_probe_host,
            ssh_native::ssh_native_connect,
            ssh_native::ssh_native_disconnect,
            ssh_native::ssh_native_sessions,
            ssh_native::sftp::commands::ssh_native_sftp_open,
            ssh_native::sftp::commands::ssh_native_sftp_close,
            ssh_native::sftp::commands::ssh_native_sftp_read_dir,
            ssh_native::sftp::commands::ssh_native_sftp_stat,
            ssh_native::sftp::commands::ssh_native_sftp_canonicalize,
            ssh_native::sftp::commands::ssh_native_sftp_read_text,
            ssh_native::sftp::commands::ssh_native_sftp_read_binary,
            ssh_native::sftp::commands::ssh_native_sftp_write_text,
            ssh_native::sftp::commands::ssh_native_sftp_create_dir,
            ssh_native::sftp::commands::ssh_native_sftp_create_file,
            ssh_native::sftp::commands::ssh_native_sftp_rename,
            ssh_native::sftp::commands::ssh_native_sftp_delete,
            ssh_native::sftp::transfer::jobs::ssh_native_transfer_start,
            ssh_native::sftp::transfer::jobs::ssh_native_transfer_decide,
            ssh_native::sftp::transfer::jobs::ssh_native_transfer_cancel,
            ssh_native::sftp::transfer::jobs::ssh_native_transfer_list,
            ssh_native::sftp::transfer::jobs::ssh_native_transfer_progress,
            collab::requirements::collab_cloudflared_status,
            companion::companion_start,
            companion::companion_stop,
            companion::companion_status,
            companion::companion_pending_pairings,
            companion::companion_decide_pairing,
            companion::companion_set_session_state,
            collab::collab_host_start,
            collab::collab_host_stop,
            collab::collab_host_snapshot_barrier,
            collab::collab_host_set_snapshot,
            collab::collab_host_snapshot_required,
            collab::collab_host_publish,
            collab::collab_host_unpublish,
            collab::collab_host_participants,
            collab::collab_host_grant_control,
            collab::collab_host_revoke_control,
            collab::collab_host_remove_participant,
            collab::collab_host_ban_participant,
            collab::collab_guest_connect,
            collab::collab_guest_write,
            collab::collab_guest_request_control,
            collab::collab_guest_release_control,
            collab::collab_guest_file_search,
            collab::collab_guest_file_read,
            collab::collab_guest_close,
            agent_history::agent_history_get_sessions,
            agent_history::agent_history_get_session_page,
            agent_history::agent_history_get_messages,
            agent_history::agent_history_rescan,
            agent_history::agent_history_delete_session,
            agent_history::agent_history_clear_all,
            agent_history::agent_history_get_resume_command,
            agent_history::agent_history_export_markdown,
            agent_history::agent_history_get_stats,
            git_review::git_review_open_session,
            git_review::git_review_mark_file,
            git_review::git_review_mark_range,
            git_review::git_review_unmark_range,
            git_review::git_review_reconcile_file,
            git_review::git_review_get_session_overview,
            git_review::git_review_prune_sessions,
            git_review::git_review_add_comment,
            git_review::git_review_get_comments,
            git_review::git_review_delete_comment,
            git_review::git_review_update_comment,
            git_review::github::git_review_github_is_connected,
            git_review::github::git_review_github_detect_repo,
            git_review::github::git_review_github_list_prs,
            git_review::github::git_review_github_branch_status,
            git_review::github::git_review_github_create_pr,
            git_review::github::git_review_github_pr_diff,
            git_review::github::git_review_github_post_comment,
            git_review::github::git_review_github_submit_review,
            harness::host::harness_resolve_cursor,
            harness::host::harness_resolve_codex,
            harness::host::harness_resolve_opencode,
            harness::host::harness_resolve_claude,
            harness::host::harness_resolve_omp,
            harness::host::harness_resolve_pi,
            harness::host::harness_resolve_fx,
            harness::host::harness_resolve_grok,
            harness::host::harness_resolve_gemini,
            harness::host::harness_resolve_hermes,
            harness::host::harness_free_port,
            harness::host::harness_spawn,
            harness::host::provider_account_remove,
            harness::account_identity::provider_account_identity,
            harness::host::harness_write,
            harness::host::harness_kill,
            harness::host::harness_kill_all,
            harness::host::harness_http,
            harness::host::harness_sse_open,
            harness::host::harness_sse_close,
            harness::host::harness_exec,
            harness::host::harness_runtime_binary_paths,
            harness::mcp::mcp_discover,
            harness::mcp::mcp_add,
            harness::mcp::claude_mcp_list,
            harness::mcp::claude_mcp_add,
            harness::mcp::claude_mcp_remove,
            harness::mcp::mcp_provider_login,
            harness::updates::harness_update_check_claim,
            harness::updates::harness_latest_version,
            harness::updates::harness_update,
            harness::checkpoint::session_checkpoint_ensure,
            harness::checkpoint::session_checkpoint_prepare,
            harness::checkpoint::session_checkpoint_capture,
            harness::checkpoint::session_checkpoint_sync,
            harness::checkpoint::session_checkpoint_status,
            harness::checkpoint::session_checkpoint_file_diff,
            harness::checkpoint::session_checkpoint_stats,
            harness::checkpoint::session_checkpoint_undo,
            harness::checkpoint::session_checkpoint_keep,
            harness::session_store::session_upsert,
            harness::session_store::session_upsert_batch,
            harness::session_store::session_list_by_project,
            harness::session_store::session_list_linked,
            harness::session_store::session_search,
            harness::session_store::session_get,
            harness::session_store::external_history_list_projects,
            harness::session_store::session_delete,
            harness::session_store::session_set_archived,
            harness::session_store::session_set_pinned,
            harness::session_store::session_set_in_flight,
            harness::session_store::session_list_in_flight,
            harness::session_store::session_take_in_flight,
            harness::session_store::workspace_set_snapshot,
            harness::session_store::workspace_get_snapshot,
            harness::notes::notes_list,
            harness::notes::notes_get,
            harness::notes::notes_upsert,
            harness::notes::notes_delete,
            harness::reminders::reminder_list,
            harness::reminders::reminder_set,
            harness::reminders::reminder_clear,
            harness::reminders::reminder_configure,
            harness::reminders::reminder_register_window,
            harness::reminders::reminder_take_pending_open,
            harness::reminders::reminder_open,
            harness::automations::automations_list,
            harness::automations::automations_upsert,
            harness::automations::automations_delete,
            harness::automations::automation_runs_list,
            harness::automations::automation_runs_pending,
            harness::automations::automation_run_start,
            harness::automations::automation_runs_recover,
            harness::automations::automation_run_now,
            harness::automations::automations_claim_due,
            harness::automations::automations_claim_event,
            harness::automations::automation_run_update,
            harness::skills::list_skills,
            harness::orchestration::control_save,
            harness::orchestration::control_load,
            harness::orchestration::control_attach_worker,
            harness::orchestration::control_scopes,
            harness::orchestration::control_write_path,
            harness::orchestration::app_cli_path,
            harness::orchestration::control_enable,
            harness::orchestration::control_disable,
            harness::rate_limits::fetch_claude_usage,
            harness::rate_limits::fetch_opencode_go_usage,
            harness::link_preview::fetch_link_preview,
            harness::inbox_media::fetch_inbox_media,
            harness::notifications::notification_permission,
            harness::notifications::request_notification_permission,
            harness::notifications::show_notification,
            harness::notifications::open_notification_settings,
            quota::get_quota_overview,
            quota::refresh_quota_provider,
            harness::fs::git_branches,
            harness::fs::git_checkout,
            harness::fs::git_create_branch,
            harness::fs::git_stash,
            harness::fs::create_path,
            harness::fs::rename_path,
            harness::fs::delete_path,
            harness::fs::copy_path,
            harness::fs::move_path,
            harness::fs::reveal_path,
            harness::fs::home_dir,
            harness::pasteboard::clipboard_file_paths,
            harness::pasteboard::copy_file_to_clipboard,
            harness::external_editor::list_external_editors,
            harness::external_editor::open_in_external_editor,
            harness::fs::clone_repo,
            harness::fs::read_file_preview,
            harness::fs::stat_files,
            harness::fs::inspect_paths,
            harness::fs::read_file_base64,
            harness::fs::read_binary_file,
            harness::fs::save_generated_image,
            harness::fs::delete_generated_images,
            quick_composer::quick_composer_set_enabled,
            quick_composer::quick_composer_prepare,
            quick_composer::quick_composer_fit,
            quick_composer::quick_composer_submit,
            quick_composer::quick_composer_take,
            quick_composer::quick_composer_ack,
            quick_composer::quick_composer_release_capture,
            quick_composer::quick_composer_capture,
            quick_composer::quick_git_open,
            quick_composer::quick_git_state,
            quick_composer::quick_git_fit,
            quick_composer::quick_git_complete,
            quick_composer::quick_composer_dismiss,
            harness::fs::write_attachment,
            harness::fs::read_text_file,
            harness::fs::write_text_file,
            harness::fs::list_dir,
            harness::fs::list_project_files,
            harness::fs::git_diff_stats,
            harness::fs::git_diff_index,
            harness::fs::git_file_diff,
            harness::fs::git_stage_file,
            harness::fs::git_stage_contents,
            harness::fs::git_unstage_file,
            harness::fs::git_discard_file,
            harness::fs::git_stage_all,
            harness::fs::git_unstage_all,
            harness::fs::harness_git_commit,
            harness::fs::git_staged_context,
            harness::fs::harness_git_push,
            harness::fs::git_pull,
            harness::fs::git_sync,
            harness::fs::git_range_context,
            harness::fs::git_pr_status,
            harness::fs::git_pr_create,
            harness::fs::git_github_status,
            harness::fs::git_github_repo,
            harness::fs::git_github_work_items,
            harness::fs::git_github_work_item,
            harness::fs::git_github_work_item_details,
            harness::fs::git_github_work_item_thread,
            harness::fs::git_github_work_item_comment,
            harness::fs::git_github_pr_diff,
            harness::linear::linear_status,
            harness::linear::linear_set_token,
            harness::linear::linear_list_teams,
            harness::linear::linear_list_issues,
            harness::linear::linear_issue_details,
            harness::linear::linear_issue_thread,
            harness::linear::linear_issue_comment,
            harness::gitlab::gitlab_status,
            harness::gitlab::gitlab_set_config,
            harness::gitlab::gitlab_repo,
            harness::gitlab::gitlab_list_work_items,
            harness::gitlab::gitlab_work_item_details,
            harness::gitlab::gitlab_work_item_thread,
            harness::gitlab::gitlab_work_item_comment,
            harness::gitlab::gitlab_mr_diff,
            harness::search::search_project,
            harness::cursor_store::cursor_tool_calls,
            harness::cursor_store::cursor_subagent_runs,
            harness::project_logo::save_project_logo,
            harness::project_logo::remove_project_logo,
            harness::project_logo::forget_logo_file,
            harness::chat_background::save_chat_background,
            harness::chat_background::remove_chat_background,
            harness::chat_background::save_project_chat_background,
            harness::chat_background::remove_project_chat_background,
            harness::window_transfer::stage_window_transfer,
            harness::window_transfer::take_window_transfer,
            harness::remote_connections::remote_machines,
            harness::remote_connections::remote_connect,
            harness::remote_connections::remote_disconnect,
            harness::remote_connections::remote_machine_request,
            harness::remote_connections::remote_ssh_begin,
            harness::remote_connections::remote_ssh_reconnect,
            harness::remote_connections::remote_ssh_poll,
            harness::remote_connections::remote_ssh_answer,
            harness::remote_connections::remote_ssh_cancel,
            modules::window::hide_window,
            modules::window::destroy_window,
            modules::window::quit_poll_reply,
            modules::window::quit_decision,
            modules::window::quit_ready,
        ]))
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app, event| {
            match event {
                // Servers exit on stdin EOF, but destructors are not guaranteed
                // on process exit; kill explicitly.
                tauri::RunEvent::Exit => {
                    if let Some(state) = app.try_state::<project_memory::NativeMemoryApplication>()
                    {
                        state.shutdown();
                    }
                    if let Some(state) = app.try_state::<harness::host::HarnessHost>() {
                        state.kill_all();
                    }
                    if let Some(state) =
                        app.try_state::<harness::remote_connections::RemoteConnections>()
                    {
                        state.shutdown();
                    }
                    if let Some(state) = app.try_state::<tunnel::TunnelState>() {
                        let _ = state.0.stop_all_tunnels();
                    }
                    if let Some(state) = app.try_state::<web_server::WebServerState>() {
                        state.stop_all();
                    }
                    if let Some(state) = app.try_state::<lsp::LspState>() {
                        state.kill_all();
                    }
                    if let Some(state) = app.try_state::<dap::DapState>() {
                        state.kill_all();
                    }
                    if let Some(state) = app.try_state::<control::ControlState>() {
                        state.shutdown();
                    }
                    if let Some(state) = app.try_state::<companion::CompanionState>() {
                        state.stop();
                    }
                }
                tauri::RunEvent::ExitRequested { api, .. } => {
                    let allowed = app
                        .try_state::<ExitCoordinator>()
                        .is_some_and(|state| state.0.load(Ordering::Acquire));
                    if !allowed {
                        api.prevent_exit();
                        let _ = app.emit("voktty:request-app-close", ());
                    }
                }
                #[cfg(target_os = "macos")]
                tauri::RunEvent::Opened { urls } => {
                    let paths = urls
                        .iter()
                        .filter_map(|u| u.to_file_path().ok())
                        .collect::<Vec<_>>();
                    if paths.is_empty() {
                        return;
                    }
                    let cold = app
                        .try_state::<launch::LaunchQueue>()
                        .is_some_and(|queue| queue.has_pending_restore());
                    let request = launch::parse_opened_paths(paths, None, cold);
                    if request.paths.is_empty() {
                        return;
                    }
                    if let Some(registry) = app.try_state::<workspace::WorkspaceRegistry>() {
                        for path in &request.paths {
                            if let Some(parent) = std::path::Path::new(path).parent() {
                                let _ = registry.authorize(parent);
                            }
                        }
                    }
                    launch::focus_main_window(app);
                    launch::enqueue_and_emit(app, request);
                }
                _ => {}
            }
        });
}
