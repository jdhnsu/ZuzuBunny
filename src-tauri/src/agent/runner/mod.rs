use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use crate::converter::{
    archive::ArchiveConverter, ConversionError, ConversionOutput, ConversionRequest,
    ConversionResult, Converter, ConverterContext, ProgressReporter, ProgressUpdate,
};

use super::{validate_args, AgentError, AgentPlan};

pub mod exe;

pub trait ToolRunner: Send + Sync {
    fn supports(&self, tool: &str) -> bool;

    fn run(
        &self,
        ctx: &ConverterContext,
        plan: &AgentPlan,
        progress: &dyn ProgressReporter,
    ) -> Result<ConversionOutput, AgentError>;
}

pub struct RunnerRegistry {
    runners: Vec<Box<dyn ToolRunner>>,
}

impl Default for RunnerRegistry {
    fn default() -> Self {
        Self {
            runners: vec![Box::new(ArchiveRunner), Box::new(exe::ExeRunner::default())],
        }
    }
}

impl RunnerRegistry {
    pub fn supports_tool(&self, tool: &str) -> bool {
        self.runners.iter().any(|runner| runner.supports(tool))
    }

    pub fn dispatch(
        &self,
        ctx: &ConverterContext,
        plan: &AgentPlan,
        progress: &dyn ProgressReporter,
    ) -> Result<ConversionOutput, AgentError> {
        let runner = self
            .runners
            .iter()
            .find(|runner| runner.supports(&plan.selected_tool))
            .ok_or_else(|| AgentError::UnsupportedTool {
                tool: plan.selected_tool.clone(),
            })?;
        runner.run(ctx, plan, progress)
    }
}

struct ArchiveRunner;

impl ToolRunner for ArchiveRunner {
    fn supports(&self, tool: &str) -> bool {
        tool == "7z"
    }

    fn run(
        &self,
        ctx: &ConverterContext,
        plan: &AgentPlan,
        progress: &dyn ProgressReporter,
    ) -> Result<ConversionOutput, AgentError> {
        validate_args(&plan.executable_args)?;
        let invocation = parse_archive_invocation(&plan.executable_args)?;
        progress.report(ProgressUpdate::starting(format!(
            "{}: 使用内置归档器执行",
            plan.selected_tool
        )));

        let started = Instant::now();
        let (input_path, staging_guard) = materialize_archive_inputs(&invocation.input_paths)?;
        let request = ConversionRequest {
            input_path,
            output_path: invocation.output_path.clone(),
            target_format: invocation.target_format,
            options: HashMap::new(),
        };

        let mut output = ArchiveConverter.convert(ctx, &request, progress)?;
        output.duration_ms = started.elapsed().as_millis();
        output.output_path = resolve_archive_output(plan);
        drop(staging_guard);

        progress.report(ProgressUpdate::finishing("完成"));
        Ok(output)
    }
}

struct ArchiveInvocation {
    input_paths: Vec<PathBuf>,
    output_path: PathBuf,
    target_format: String,
}

fn parse_archive_invocation(args: &[String]) -> ConversionResult<ArchiveInvocation> {
    let mut positionals = Vec::new();
    let mut target_format = None;

    for arg in args {
        if let Some(format) = arg.strip_prefix("-t") {
            if !format.is_empty() {
                target_format = normalize_archive_format(format);
            }
        }
        if arg.starts_with('-') {
            continue;
        }
        positionals.push(arg.clone());
    }

    if positionals.is_empty() {
        return Err(io_error("7z 参数里没有输出归档路径"));
    }

    let mut index = 0;
    if is_archive_command(&positionals[0]) {
        index = 1;
    }

    if positionals.len() <= index {
        return Err(io_error("7z 参数里缺少输出归档路径"));
    }

    let output_path = PathBuf::from(&positionals[index]);
    let input_paths: Vec<PathBuf> = positionals[index + 1..]
        .iter()
        .map(PathBuf::from)
        .collect();

    if input_paths.is_empty() {
        return Err(io_error("7z 参数里缺少输入文件"));
    }

    let inferred_format = target_format
        .or_else(|| {
            output_path
                .extension()
                .and_then(|ext| ext.to_str())
                .and_then(normalize_archive_format)
        })
        .ok_or_else(|| unsupported_archive_format(&output_path))?;

    Ok(ArchiveInvocation {
        input_paths,
        output_path,
        target_format: inferred_format,
    })
}

fn is_archive_command(token: &str) -> bool {
    matches!(token, "a" | "u" | "x" | "l" | "t" | "rn" | "d" | "e")
}

fn normalize_archive_format(raw: &str) -> Option<String> {
    let cleaned = raw.trim().trim_start_matches('=').trim_start_matches(':');
    match cleaned.to_ascii_lowercase().as_str() {
        "zip" => Some("zip".to_string()),
        "7z" => Some("7z".to_string()),
        "tar" => Some("tar".to_string()),
        _ => None,
    }
}

fn unsupported_archive_format(output_path: &Path) -> ConversionError {
    let output_format = output_path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("unknown")
        .to_string();
    ConversionError::UnsupportedFormat {
        input_format: String::new(),
        output_format,
    }
}

fn materialize_archive_inputs(inputs: &[PathBuf]) -> ConversionResult<(PathBuf, Option<TempRoot>)> {
    if inputs.len() == 1 {
        return Ok((inputs[0].clone(), None));
    }

    let root = create_temp_root()?;
    for source in inputs {
        let file_name = source.file_name().and_then(|name| name.to_str()).unwrap_or("input");
        let destination = root.path.join(file_name);
        if destination.exists() {
            return Err(io_error(format!(
                "归档输入重名，无法安全合并：{}",
                destination.display()
            )));
        }
        copy_path(source, &destination)?;
    }

    Ok((root.path.clone(), Some(root)))
}

fn create_temp_root() -> ConversionResult<TempRoot> {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|err| io_error(err.to_string()))?
        .as_millis();
    let root = std::env::temp_dir().join(format!(
        "zuzubunny-agent-archive-{}-{timestamp}",
        std::process::id()
    ));
    fs::create_dir_all(&root).map_err(|err| io_error(err.to_string()))?;
    Ok(TempRoot { path: root })
}

fn copy_path(source: &Path, destination: &Path) -> ConversionResult<()> {
    if source.is_dir() {
        fs::create_dir_all(destination).map_err(|err| io_error(err.to_string()))?;
        for entry in fs::read_dir(source).map_err(|err| io_error(err.to_string()))? {
            let entry = entry.map_err(|err| io_error(err.to_string()))?;
            let child_destination = destination.join(entry.file_name());
            copy_path(&entry.path(), &child_destination)?;
        }
    } else {
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent).map_err(|err| io_error(err.to_string()))?;
        }
        fs::copy(source, destination).map_err(|err| io_error(err.to_string()))?;
    }
    Ok(())
}

struct TempRoot {
    path: PathBuf,
}

impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// 解析归档输出路径（从 AgentPlan 中提取）。
fn resolve_archive_output(plan: &AgentPlan) -> PathBuf {
    let trimmed = plan.output_path.trim();
    if !trimmed.is_empty() {
        return PathBuf::from(trimmed);
    }
    // 退化为 executable_args 的最后一个位置参数
    plan.executable_args
        .iter()
        .rev()
        .find(|arg| !arg.starts_with('-'))
        .map(PathBuf::from)
        .unwrap_or_default()
}

fn io_error(message: impl Into<String>) -> ConversionError {
    ConversionError::Io {
        message: message.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_routes_7z_to_builtin_runner() {
        let registry = RunnerRegistry::default();
        assert!(registry.supports_tool("7z"));
        assert!(registry.supports_tool("ffmpeg"));
        assert!(!registry.supports_tool("rm"));
    }

    #[test]
    fn archive_invocation_accepts_command_form() {
        let args = vec!["a".to_string(), "out.7z".to_string(), "input.txt".to_string()];
        let parsed = parse_archive_invocation(&args).expect("should parse 7z pack command");
        assert_eq!(parsed.output_path, PathBuf::from("out.7z"));
        assert_eq!(parsed.target_format, "7z");
        assert_eq!(parsed.input_paths, vec![PathBuf::from("input.txt")]);
    }
}
