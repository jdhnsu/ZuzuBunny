// Learn more about Tauri commands at https://tauri.app/develop/calling-rust/
pub mod agent;
pub mod converter;
pub mod system;

use std::{collections::HashMap, path::PathBuf};

use agent::{
    client::ChatMessage, AgentError, AgentPlan, AgentRequest, AgentSettings, ExecutionFailure,
    RepairResponse,
};
use converter::{
    ConversionError, ConversionOutput, ConversionRequest, ConverterContext, FnReporter,
    ProgressUpdate,
};
use serde::Deserialize;
use tauri::ipc::Channel;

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
) -> Result<ConversionOutput, ConversionError> {
    let ctx = ConverterContext::from_app(&app)?;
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
) -> Result<AgentPlan, AgentError> {
    let ctx = ConverterContext::from_app(&app).map_err(AgentError::from)?;
    agent::plan_with_history(&ctx, &args.request, &args.settings, &args.history).await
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
) -> Result<ConversionOutput, AgentError> {
    let ctx = ConverterContext::from_app(&app).map_err(AgentError::from)?;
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
) -> Result<RepairResponse, AgentError> {
    let ctx = ConverterContext::from_app(&app).map_err(AgentError::from)?;
    agent::repair(
        &ctx,
        &args.request,
        &args.failure,
        &args.settings,
        &args.history,
    )
    .await
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![
            greet,
            convert_file,
            agent_plan,
            agent_execute,
            agent_repair,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
