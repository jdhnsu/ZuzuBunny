use std::time::Instant;

use std::path::PathBuf;

use crate::converter::{
    run_tool_with_progress, ConversionOutput, ConverterContext, ProgressReporter, ProgressUpdate,
};

use super::{validate_args, AgentError, AgentPlan, ToolRunner};

#[derive(Default)]
pub struct ExeRunner;

impl ToolRunner for ExeRunner {
    fn supports(&self, tool: &str) -> bool {
        tool_relative_path(tool).is_some()
    }

    fn run(
        &self,
        ctx: &ConverterContext,
        plan: &AgentPlan,
        progress: &dyn ProgressReporter,
    ) -> Result<ConversionOutput, AgentError> {
        validate_args(&plan.executable_args)?;
        let tool_rel = tool_relative_path(&plan.selected_tool).ok_or_else(|| AgentError::UnsupportedTool {
            tool: plan.selected_tool.clone(),
        })?;
        let executable = ctx.tool_path_or_plugin(tool_rel)?;

        progress.report(ProgressUpdate::starting(format!(
            "{}: 执行 Agent 生成的命令",
            plan.selected_tool
        )));

        let started = Instant::now();
        let mut output = run_tool_with_progress(
            &executable,
            &plan.executable_args,
            None,
            |_| {},
            |line| {
                progress.report(ProgressUpdate::running(None, Some(line.to_string())));
            },
        )?;
        output.duration_ms = started.elapsed().as_millis();
        output.output_path = resolve_exe_output(plan);
        progress.report(ProgressUpdate::finishing("完成"));
        Ok(output)
    }
}

/// 解析 exe 工具的输出路径。
fn resolve_exe_output(plan: &AgentPlan) -> PathBuf {
    let trimmed = plan.output_path.trim();
    if !trimmed.is_empty() {
        return PathBuf::from(trimmed);
    }
    plan.executable_args
        .iter()
        .rev()
        .find(|arg| !arg.starts_with('-') && arg.contains('.'))
        .map(PathBuf::from)
        .unwrap_or_default()
}

/// 把工具名映射到 `resources/` 下的相对路径。
/// 插件工具的路径需要由 `ConverterContext::tool_path_or_plugin()` 解析。
pub fn tool_relative_path(tool: &str) -> Option<&'static str> {
    match tool {
        "ffmpeg" => Some("ffmpeg/bin/ffmpeg.exe"),
        "magick" => Some("ImageMagick/magick.exe"),
        "pandoc" => Some("pandoc/pandoc.exe"),
        "ebook-convert" | "calibre" => Some("Calibre/Calibre/ebook-convert.exe"),
        "soffice" | "libreoffice" => Some("LibreOfficePortable/App/libreoffice/program/soffice.com"),
        _ => None,
    }
}
