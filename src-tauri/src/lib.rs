// Learn more about Tauri commands at https://tauri.app/develop/calling-rust/
pub mod agent;
pub mod converter;
pub mod manager;
pub mod system;
pub mod mcp;

use std::{collections::HashMap, path::PathBuf, sync::Arc};

use agent::{
    client::ChatMessage, AgentError, AgentPlan, AgentRequest, AgentSettings, ExecutionFailure,
    RepairResponse,
};
use converter::{
    batch::{self, BatchConvertArgs, BatchItemResult, BatchProgress, PreviewBatchArgs, PreviewBatchResult},
    ConversionError, ConversionOutput, ConversionRequest, ConverterContext, FnReporter,
    ProgressUpdate,
};
use manager::{InstallError, PluginInfo, PluginManager};
use serde::Deserialize;
use tauri::{ipc::Channel, Emitter, Manager, State};

#[tauri::command]
fn get_initial_theme(window: tauri::Window) -> String {
    match window.theme().unwrap_or(tauri::Theme::Light) {
        tauri::Theme::Dark => "dark".into(),
        _ => "light".into(),
    }
}

#[tauri::command]
fn set_theme(window: tauri::Window, theme: &str) {
    let t = match theme {
        "dark" => tauri::Theme::Dark,
        "light" => tauri::Theme::Light,
        _ => return,
    };
    let _ = window.set_theme(Some(t));
}

#[tauri::command]
fn greet(name: &str) -> String {
    format!("Hello, {}! You've been greeted from Rust!", name)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConvertFileArgs {
    input_path: PathBuf,
    output_path: PathBuf,
    target_format: String,
    #[serde(default)]
    options: HashMap<String, String>,
}

#[tauri::command]
fn convert_file(
    app: tauri::AppHandle,
    args: ConvertFileArgs,
    on_progress: Channel<ProgressUpdate>,
    plugin_manager: State<'_, Arc<PluginManager>>,
) -> Result<ConversionOutput, ConversionError> {
    let ctx = ConverterContext::from_app(&app)?
        .with_plugins(plugin_manager.plugins_root().to_path_buf());
    let reporter = FnReporter(move |update: ProgressUpdate| {
        let _ = on_progress.send(update);
    });
    converter::convert(
        &ctx,
        &ConversionRequest {
            input_path: args.input_path,
            output_path: args.output_path,
            target_format: args.target_format,
            options: args.options,
        },
        &reporter,
    )
}

#[tauri::command]
fn preview_batch(
    app: tauri::AppHandle,
    args: PreviewBatchArgs,
    plugin_manager: State<'_, Arc<PluginManager>>,
) -> Result<PreviewBatchResult, ConversionError> {
    let ctx = ConverterContext::from_app(&app)?
        .with_plugins(plugin_manager.plugins_root().to_path_buf());
    batch::preview_batch(&ctx, &args)
}

#[tauri::command]
async fn convert_batch(
    app: tauri::AppHandle,
    args: BatchConvertArgs,
    on_progress: Channel<BatchProgress>,
    plugin_manager: State<'_, Arc<PluginManager>>,
) -> Result<Vec<BatchItemResult>, ConversionError> {
    let ctx = ConverterContext::from_app(&app)?
        .with_plugins(plugin_manager.plugins_root().to_path_buf());

    tokio::task::spawn_blocking(move || batch::run_batch(&ctx, &args, on_progress))
        .await
        .map_err(|e| ConversionError::Io {
            message: e.to_string(),
        })
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentPlanArgs {
    request: AgentRequest,
    settings: AgentSettings,
    /// 同一会话的历史轮次（system 之外的 user/assistant 对）。可选。
    #[serde(default)]
    history: Vec<ChatMessage>,
}

#[tauri::command]
async fn agent_plan(
    app: tauri::AppHandle,
    args: AgentPlanArgs,
    plugin_manager: State<'_, Arc<PluginManager>>,
) -> Result<AgentPlan, AgentError> {
    let ctx = ConverterContext::from_app(&app).map_err(AgentError::from)?
        .with_plugins(plugin_manager.plugins_root().to_path_buf());
    let available_plugins: Vec<String> = plugin_manager
        .all_statuses()
        .into_iter()
        .filter(|p| p.is_installed())
        .map(|p| p.tool)
        .collect();
    let plugin_refs: Vec<&str> = available_plugins.iter().map(String::as_str).collect();
    let allowed_tools = agent::build_allowed_tools(&plugin_refs);
    agent::plan_with_history(&ctx, &args.request, &args.settings, &args.history, &allowed_tools).await
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentExecuteArgs {
    plan: AgentPlan,
}

#[tauri::command]
fn agent_execute(
    app: tauri::AppHandle,
    args: AgentExecuteArgs,
    on_progress: Channel<ProgressUpdate>,
    plugin_manager: State<'_, Arc<PluginManager>>,
) -> Result<ConversionOutput, AgentError> {
    let ctx = ConverterContext::from_app(&app).map_err(AgentError::from)?
        .with_plugins(plugin_manager.plugins_root().to_path_buf());
    let reporter = FnReporter(move |update: ProgressUpdate| {
        let _ = on_progress.send(update);
    });
    agent::execute_plan(&ctx, &args.plan, &reporter)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentRepairArgs {
    request: AgentRequest,
    failure: ExecutionFailure,
    settings: AgentSettings,
    #[serde(default)]
    history: Vec<ChatMessage>,
}

#[tauri::command]
async fn agent_repair(
    app: tauri::AppHandle,
    args: AgentRepairArgs,
    plugin_manager: State<'_, Arc<PluginManager>>,
) -> Result<RepairResponse, AgentError> {
    let ctx = ConverterContext::from_app(&app).map_err(AgentError::from)?
        .with_plugins(plugin_manager.plugins_root().to_path_buf());
    let available_plugins: Vec<String> = plugin_manager
        .all_statuses()
        .into_iter()
        .filter(|p| p.is_installed())
        .map(|p| p.tool)
        .collect();
    let plugin_refs: Vec<&str> = available_plugins.iter().map(String::as_str).collect();
    let allowed_tools = agent::build_allowed_tools(&plugin_refs);
    agent::repair(
        &ctx,
        &args.request,
        &args.failure,
        &args.settings,
        &args.history,
        &allowed_tools,
    )
    .await
}

// ── 插件管理命令 ──

/// 获取所有插件及其状态。
#[tauri::command]
fn get_plugins(plugin_manager: State<'_, Arc<PluginManager>>) -> Vec<PluginInfo> {
    plugin_manager.all_statuses()
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct InstallPluginArgs {
    zip_path: String,
}

/// 通过 ZIP 文件安装一个插件。
#[tauri::command]
fn install_plugin(
    app: tauri::AppHandle,
    args: InstallPluginArgs,
    plugin_manager: State<'_, Arc<PluginManager>>,
) -> Result<String, InstallError> {
    let zip_path = PathBuf::from(&args.zip_path);
    plugin_manager.install_zip(&zip_path, &app)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UninstallPluginArgs {
    tool: String,
}

/// 卸载一个插件。
#[tauri::command]
fn uninstall_plugin(
    args: UninstallPluginArgs,
    plugin_manager: State<'_, Arc<PluginManager>>,
) -> Result<(), InstallError> {
    plugin_manager.uninstall(&args.tool)
}

#[tauri::command]
fn get_mcp_config(plugin_manager: State<'_, Arc<PluginManager>>) -> Result<mcp::McpConfig, String> {
    Ok(mcp::load_config(plugin_manager.plugins_root()))
}

#[tauri::command]
async fn save_mcp_config(
    app: tauri::AppHandle,
    config: mcp::McpConfig,
    plugin_manager: State<'_, Arc<PluginManager>>,
    mcp_manager: State<'_, Arc<mcp::McpManager>>,
) -> Result<(), String> {
    mcp::save_config(plugin_manager.plugins_root(), &config)
        .map_err(|e| format!("Failed to save config: {}", e))?;

    if config.enabled {
        mcp_manager.start(app, config.port).await?;
    } else {
        mcp_manager.stop().await?;
    }

    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let plugins_root = if cfg!(debug_assertions) {
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("plugins")
            } else {
                dirs::data_dir()
                    .unwrap_or_else(|| PathBuf::from("."))
                    .join("zuzubunny")
                    .join("plugins")
            };
            let plugin_manager = Arc::new(PluginManager::init(plugins_root.clone()));
            app.manage(plugin_manager.clone());

            let mcp_manager = Arc::new(mcp::McpManager::new(plugins_root.clone(), plugin_manager.clone()));
            let mcp_config = mcp::load_config(&plugins_root);
            if mcp_config.enabled {
                let mcp_manager_clone = mcp_manager.clone();
                let app_handle = app.handle().clone();
                let port = mcp_config.port;
                tauri::async_runtime::spawn(async move {
                    if let Err(e) = mcp_manager_clone.start(app_handle, port).await {
                        eprintln!("Failed to auto-start MCP server: {}", e);
                    }
                });
            }
            app.manage(mcp_manager);

            let handle = app.handle().clone();
            if let Some(window) = app.get_webview_window("main") {
                window.on_window_event(move |event| {
                    if let tauri::WindowEvent::ThemeChanged(theme) = event {
                        let theme_str = match theme {
                            tauri::Theme::Dark => "dark",
                            tauri::Theme::Light => "light",
                            _ => "light",
                        };
                        let _ = handle.emit("theme-changed", theme_str);
                    }
                });
            }

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_initial_theme,
            set_theme,
            greet,
            convert_file,
            preview_batch,
            convert_batch,
            agent_plan,
            agent_execute,
            agent_repair,
            get_plugins,
            install_plugin,
            uninstall_plugin,
            get_mcp_config,
            save_mcp_config,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
