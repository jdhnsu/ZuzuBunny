pub mod archive;
pub mod calibre;
pub mod document;
pub mod image;
pub mod video;

use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    ffi::OsStr,
    fmt,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tauri::Manager;

const OUTPUT_SUMMARY_LIMIT: usize = 4 * 1024;
const STREAM_READ_LIMIT: usize = 1024 * 1024;

pub type ConversionResult<T> = Result<T, ConversionError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ConversionCategory {
    Image,
    Video,
    Document,
    Archive,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversionRequest {
    pub input_path: PathBuf,
    pub output_path: PathBuf,
    pub target_format: String,
    #[serde(default)]
    pub options: HashMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversionOutput {
    pub output_path: PathBuf,
    pub duration_ms: u128,
    pub status_code: i32,
    pub stdout: String,
    pub stderr: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressUpdate {
    pub stage: ProgressStage,
    pub progress: Option<f32>,
    pub message: Option<String>,
}

impl ProgressUpdate {
    pub fn starting(message: impl Into<String>) -> Self {
        Self {
            stage: ProgressStage::Starting,
            progress: Some(0.0),
            message: Some(message.into()),
        }
    }

    pub fn running(progress: Option<f32>, message: Option<String>) -> Self {
        Self {
            stage: ProgressStage::Running,
            progress: progress.map(clamp_progress),
            message,
        }
    }

    pub fn finishing(message: impl Into<String>) -> Self {
        Self {
            stage: ProgressStage::Finishing,
            progress: Some(1.0),
            message: Some(message.into()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProgressStage {
    Starting,
    Running,
    Finishing,
}

pub trait ProgressReporter: Send + Sync {
    fn report(&self, update: ProgressUpdate);
}

pub struct NoopReporter;

impl ProgressReporter for NoopReporter {
    fn report(&self, _: ProgressUpdate) {}
}

pub struct FnReporter<F>(pub F)
where
    F: Fn(ProgressUpdate) + Send + Sync;

impl<F> ProgressReporter for FnReporter<F>
where
    F: Fn(ProgressUpdate) + Send + Sync,
{
    fn report(&self, update: ProgressUpdate) {
        (self.0)(update)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "detail", rename_all = "camelCase")]
pub enum ConversionError {
    UnsupportedFormat {
        input_format: String,
        output_format: String,
    },
    InputMissing {
        path: PathBuf,
    },
    OutputDirectoryUnavailable {
        path: PathBuf,
    },
    ToolMissing {
        path: PathBuf,
    },
    ProcessFailed {
        executable: PathBuf,
        status_code: Option<i32>,
        stdout: String,
        stderr: String,
    },
    PathEscape {
        root: PathBuf,
        attempted: PathBuf,
    },
    Io {
        message: String,
    },
}

impl fmt::Display for ConversionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedFormat {
                input_format,
                output_format,
            } => {
                let hint = unsupported_format_hint(input_format, output_format);
                if hint.is_empty() {
                    write!(
                        f,
                        "unsupported conversion: {input_format} -> {output_format}"
                    )
                } else {
                    write!(
                        f,
                        "unsupported conversion: {input_format} -> {output_format} ({hint})"
                    )
                }
            }
            Self::InputMissing { path } => {
                write!(f, "input file does not exist: {}", path.display())
            }
            Self::OutputDirectoryUnavailable { path } => {
                write!(f, "output directory is unavailable: {}", path.display())
            }
            Self::ToolMissing { path } => write!(f, "tool does not exist: {}", path.display()),
            Self::ProcessFailed {
                executable,
                status_code,
                ..
            } => write!(
                f,
                "tool failed: {} exited with {:?}",
                executable.display(),
                status_code
            ),
            Self::PathEscape { root, attempted } => write!(
                f,
                "tool path escapes resources root: {} is outside {}",
                attempted.display(),
                root.display()
            ),
            Self::Io { message } => write!(f, "{message}"),
        }
    }
}

impl std::error::Error for ConversionError {}

impl From<std::io::Error> for ConversionError {
    fn from(error: std::io::Error) -> Self {
        Self::Io {
            message: error.to_string(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ConverterContext {
    resources_root: PathBuf,
    plugins_root: Option<PathBuf>,
}

impl ConverterContext {
    pub fn new(resources_root: impl AsRef<Path>) -> ConversionResult<Self> {
        let root = resources_root.as_ref();
        if !root.exists() {
            return Err(ConversionError::ToolMissing {
                path: root.to_path_buf(),
            });
        }

        Ok(Self {
            resources_root: root.canonicalize()?,
            plugins_root: None,
        })
    }

    pub fn from_app<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> ConversionResult<Self> {
        // Debug 构建（`tauri dev` / `cargo run`）下，优先用源目录 `src-tauri/resources/`。
        // 否则 Tauri 在 `target/debug/resources/` 留下的旧快照会盖住后加的新工具目录
        // （cargo 增量编译不会感知新增的子目录），导致 ToolMissing。
        if cfg!(debug_assertions) {
            if let Ok(ctx) = Self::from_dev_resources() {
                return Ok(ctx);
            }
        }

        if let Ok(resource_dir) = app.path().resource_dir() {
            let packaged_resources = resource_dir.join("resources");
            if packaged_resources.exists() {
                return Self::new(packaged_resources);
            }

            if resource_dir.file_name() == Some(OsStr::new("resources")) && resource_dir.exists() {
                return Self::new(resource_dir);
            }
        }

        Self::from_dev_resources()
    }

    pub fn from_dev_resources() -> ConversionResult<Self> {
        Self::new(Path::new(env!("CARGO_MANIFEST_DIR")).join("resources"))
    }

    pub fn resources_root(&self) -> &Path {
        &self.resources_root
    }

    pub fn tool_path(&self, relative_path: impl AsRef<Path>) -> ConversionResult<PathBuf> {
        let relative_path = relative_path.as_ref();
        if relative_path.is_absolute() {
            return Err(ConversionError::PathEscape {
                root: self.resources_root.clone(),
                attempted: relative_path.to_path_buf(),
            });
        }

        let candidate = self.resources_root.join(relative_path);
        if !candidate.exists() {
            return Err(ConversionError::ToolMissing { path: candidate });
        }

        let canonical = candidate.canonicalize()?;
        if !canonical.starts_with(&self.resources_root) {
            return Err(ConversionError::PathEscape {
                root: self.resources_root.clone(),
                attempted: canonical,
            });
        }

        Ok(canonical)
    }

    /// 为此上下文注入插件根路径。之后 [`tool_path_or_plugin`] 会先查核心资源，
    /// 再查插件目录。
    pub fn with_plugins(mut self, plugins_root: PathBuf) -> Self {
        self.plugins_root = Some(plugins_root);
        self
    }

    /// 先尝试在核心资源里找，然后尝试在插件目录里找。
    ///
    /// 两份来源都需要通过路径逃逸检查（不能跳到对应根目录外面）。
    pub fn tool_path_or_plugin(
        &self,
        relative_path: impl AsRef<Path>,
    ) -> ConversionResult<PathBuf> {
        let relative_path = relative_path.as_ref();

        // 1) 先查核心资源
        match self.tool_path(relative_path) {
            Ok(path) => return Ok(path),
            Err(ConversionError::ToolMissing { .. }) => { /* 继续查插件 */ }
            Err(other) => return Err(other),
        }

        // 2) 查插件目录
        let plugins_root = self.plugins_root.as_ref().ok_or_else(|| {
            ConversionError::ToolMissing {
                path: relative_path.to_path_buf(),
            }
        })?;

        if relative_path.is_absolute() {
            return Err(ConversionError::PathEscape {
                root: plugins_root.clone(),
                attempted: relative_path.to_path_buf(),
            });
        }

        let candidate = plugins_root.join(relative_path);
        if !candidate.exists() {
            return Err(ConversionError::ToolMissing { path: candidate });
        }

        let canonical = candidate.canonicalize()?;
        if !canonical.starts_with(plugins_root) {
            return Err(ConversionError::PathEscape {
                root: plugins_root.clone(),
                attempted: canonical,
            });
        }

        Ok(canonical)
    }
}

pub trait Converter {
    fn id(&self) -> &'static str;
    fn category(&self) -> ConversionCategory;
    fn supports(&self, input_ext: &str, output_ext: &str) -> bool;
    fn convert(
        &self,
        ctx: &ConverterContext,
        request: &ConversionRequest,
        progress: &dyn ProgressReporter,
    ) -> ConversionResult<ConversionOutput>;
}

pub struct ConverterRegistry {
    converters: Vec<Box<dyn Converter + Send + Sync>>,
}

impl Default for ConverterRegistry {
    fn default() -> Self {
        Self::with_builtin_converters()
    }
}

impl ConverterRegistry {
    pub fn new(converters: Vec<Box<dyn Converter + Send + Sync>>) -> Self {
        Self { converters }
    }

    pub fn with_builtin_converters() -> Self {
        Self::new(vec![
            Box::new(video::VideoConverter),
            Box::new(image::ImageConverter),
            Box::new(document::DocumentConverter),
            Box::new(archive::ArchiveConverter),
        ])
    }

    pub fn converters(&self) -> &[Box<dyn Converter + Send + Sync>] {
        &self.converters
    }

    pub fn find(
        &self,
        input_ext: &str,
        output_ext: &str,
    ) -> Option<&(dyn Converter + Send + Sync)> {
        let input_ext = normalize_extension(input_ext);
        let output_ext = normalize_extension(output_ext);

        self.converters
            .iter()
            .map(Box::as_ref)
            .find(|converter| converter.supports(&input_ext, &output_ext))
    }

    pub fn convert(
        &self,
        ctx: &ConverterContext,
        request: &ConversionRequest,
        progress: &dyn ProgressReporter,
    ) -> ConversionResult<ConversionOutput> {
        validate_request(request)?;

        let input_ext = request
            .input_path
            .extension()
            .and_then(OsStr::to_str)
            .map(normalize_extension)
            .unwrap_or_default();
        let output_ext = normalize_extension(&request.target_format);

        let converter = self.find(&input_ext, &output_ext).ok_or_else(|| {
            ConversionError::UnsupportedFormat {
                input_format: input_ext.clone(),
                output_format: output_ext.clone(),
            }
        })?;

        progress.report(ProgressUpdate::starting(format!(
            "{}: {input_ext} → {output_ext}",
            converter.id()
        )));
        let result = converter.convert(ctx, request, progress);
        if result.is_ok() {
            progress.report(ProgressUpdate::finishing("完成"));
        }
        result
    }
}

pub fn convert(
    ctx: &ConverterContext,
    request: &ConversionRequest,
    progress: &dyn ProgressReporter,
) -> ConversionResult<ConversionOutput> {
    ConverterRegistry::default().convert(ctx, request, progress)
}

pub fn run_tool(
    executable: impl AsRef<Path>,
    args: &[String],
    working_dir: Option<&Path>,
) -> ConversionResult<ConversionOutput> {
    let executable = executable.as_ref();
    let started_at = Instant::now();

    let mut command = Command::new(executable);
    command.args(args);

    if let Some(working_dir) = working_dir {
        command.current_dir(working_dir);
    }

    let output = command.output()?;
    output_to_conversion_output(executable, output, started_at.elapsed())
}

/// Spawn a tool and stream its stdout/stderr line-by-line through the provided callbacks.
/// Lines are split on either `\n` or `\r` so carriage-return progress updates from tools
/// like ffmpeg and 7-Zip surface as discrete events.
pub fn run_tool_with_progress<O, E>(
    executable: impl AsRef<Path>,
    args: &[String],
    working_dir: Option<&Path>,
    on_stdout: O,
    on_stderr: E,
) -> ConversionResult<ConversionOutput>
where
    O: FnMut(&str) + Send,
    E: FnMut(&str) + Send,
{
    let executable = executable.as_ref();
    let started_at = Instant::now();

    let mut command = Command::new(executable);
    command.args(args);
    command.stdout(Stdio::piped());
    command.stderr(Stdio::piped());
    if let Some(working_dir) = working_dir {
        command.current_dir(working_dir);
    }

    let mut child = command.spawn()?;
    let stdout = child.stdout.take().ok_or_else(|| ConversionError::Io {
        message: "failed to capture child stdout pipe".to_string(),
    })?;
    let stderr = child.stderr.take().ok_or_else(|| ConversionError::Io {
        message: "failed to capture child stderr pipe".to_string(),
    })?;

    let stdout_buf = Arc::new(Mutex::new(Vec::<u8>::new()));
    let stderr_buf = Arc::new(Mutex::new(Vec::<u8>::new()));

    std::thread::scope(|s| {
        let so_buf = Arc::clone(&stdout_buf);
        let so_handle = s.spawn(move || stream_lines(stdout, so_buf, on_stdout));

        let se_buf = Arc::clone(&stderr_buf);
        let se_handle = s.spawn(move || stream_lines(stderr, se_buf, on_stderr));

        // join().is_err() ⇒ the streaming thread panicked. We swallow it on
        // purpose: a panicking on_line callback (frontend channel dropped,
        // bad bytes…) must NOT take down the parent Tauri process. The buffer
        // may have ended up poisoned; we recover it via into_inner() below.
        let _ = so_handle.join();
        let _ = se_handle.join();
    });

    let status = child.wait()?;
    let duration = started_at.elapsed();
    // Mutex 中毒不该 panic：拿到底下的 Vec 用就行 —— 已经写进去的部分仍然完整。
    let stdout_bytes = take_buffer(&stdout_buf);
    let stderr_bytes = take_buffer(&stderr_buf);

    let stdout = summarize_output(&stdout_bytes);
    let stderr = summarize_output(&stderr_bytes);
    let status_code = status.code();

    if !status.success() {
        return Err(ConversionError::ProcessFailed {
            executable: executable.to_path_buf(),
            status_code,
            stdout,
            stderr,
        });
    }

    Ok(ConversionOutput {
        output_path: PathBuf::new(),
        duration_ms: duration.as_millis(),
        status_code: status_code.unwrap_or_default(),
        stdout,
        stderr,
    })
}

fn stream_lines<R, F>(reader: R, buffer: Arc<Mutex<Vec<u8>>>, mut on_line: F)
where
    R: Read,
    F: FnMut(&str),
{
    let mut reader = std::io::BufReader::new(reader);
    let mut chunk = [0u8; 256];
    let mut pending: Vec<u8> = Vec::new();
    let mut total_collected: usize = 0;

    loop {
        match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => {
                let segment = &chunk[..read];
                if let Ok(mut guard) = buffer.lock() {
                    let remaining = STREAM_READ_LIMIT.saturating_sub(total_collected);
                    if remaining > 0 {
                        let copy = remaining.min(segment.len());
                        guard.extend_from_slice(&segment[..copy]);
                        total_collected += copy;
                    }
                }

                for &byte in segment {
                    if byte == b'\n' || byte == b'\r' {
                        if !pending.is_empty() {
                            emit_line(&pending, &mut on_line);
                            pending.clear();
                        }
                    } else {
                        pending.push(byte);
                    }
                }
            }
            Err(_) => break,
        }
    }

    if !pending.is_empty() {
        emit_line(&pending, &mut on_line);
    }
}

fn emit_line<F: FnMut(&str)>(bytes: &[u8], on_line: &mut F) {
    let text = String::from_utf8_lossy(bytes);
    let trimmed = text.trim();
    if !trimmed.is_empty() {
        // 回调可能来自前端进度通道；如果它 panic（比如 Channel 已被 drop），
        // 不能让 panic 顺着 stream 线程上升导致 Mutex 中毒、再让父 Tauri 进程
        // 挂掉。每次调用单独裹一层 catch_unwind；AssertUnwindSafe 是必需的，
        // 因为 `&mut F` 没有自动实现 UnwindSafe，但 emit_line 之间无共享可变
        // 状态，捕获后继续下一行是安全的。
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            on_line(trimmed);
        }));
    }
}

/// 从 buffer Arc 里取出已写入的 bytes。Mutex 中毒（streaming 线程 panic 过）
/// 时不 panic，转而走 `into_inner()` 拿到底下的 Vec —— 已落盘的部分仍可信，
/// 只是某次写入可能被打断。
fn take_buffer(buf: &Arc<Mutex<Vec<u8>>>) -> Vec<u8> {
    match buf.lock() {
        Ok(guard) => guard.clone(),
        Err(poisoned) => poisoned.into_inner().clone(),
    }
}

pub fn normalize_extension(ext: &str) -> String {
    ext.trim().trim_start_matches('.').to_ascii_lowercase()
}

fn unsupported_format_hint(input_format: &str, output_format: &str) -> &'static str {
    const DOCUMENT_OUTS: &[&str] = &[
        "docx", "md", "markdown", "html", "htm", "odt", "rtf", "epub", "tex", "latex", "rst",
        "ipynb", "org", "txt", "pptx",
    ];
    if input_format == "pdf" && DOCUMENT_OUTS.contains(&output_format) {
        "Pandoc 无法读取 PDF；如需提取文字请先用外部工具(pdftotext)，或先转为图片(PDF→PNG)"
    } else {
        ""
    }
}

pub fn output_format(request: &ConversionRequest) -> String {
    normalize_extension(&request.target_format)
}

pub fn validate_request(request: &ConversionRequest) -> ConversionResult<()> {
    if !request.input_path.is_file() {
        return Err(ConversionError::InputMissing {
            path: request.input_path.clone(),
        });
    }

    let parent = request
        .output_path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));

    if !parent.is_dir() {
        return Err(ConversionError::OutputDirectoryUnavailable {
            path: parent.to_path_buf(),
        });
    }

    Ok(())
}

fn output_to_conversion_output(
    executable: &Path,
    output: std::process::Output,
    duration: Duration,
) -> ConversionResult<ConversionOutput> {
    let stdout = summarize_output(&output.stdout);
    let stderr = summarize_output(&output.stderr);
    let status_code = output.status.code();

    if !output.status.success() {
        return Err(ConversionError::ProcessFailed {
            executable: executable.to_path_buf(),
            status_code,
            stdout,
            stderr,
        });
    }

    Ok(ConversionOutput {
        output_path: PathBuf::new(),
        duration_ms: duration.as_millis(),
        status_code: status_code.unwrap_or_default(),
        stdout,
        stderr,
    })
}

fn summarize_output(bytes: &[u8]) -> String {
    let summary = if bytes.len() > OUTPUT_SUMMARY_LIMIT {
        &bytes[..OUTPUT_SUMMARY_LIMIT]
    } else {
        bytes
    };

    String::from_utf8_lossy(summary).trim().to_string()
}

fn clamp_progress(value: f32) -> f32 {
    if value.is_nan() {
        0.0
    } else if value < 0.0 {
        0.0
    } else if value > 1.0 {
        1.0
    } else {
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct NeverConverter;

    impl Converter for NeverConverter {
        fn id(&self) -> &'static str {
            "never"
        }

        fn category(&self) -> ConversionCategory {
            ConversionCategory::Other
        }

        fn supports(&self, _input_ext: &str, _output_ext: &str) -> bool {
            false
        }

        fn convert(
            &self,
            _ctx: &ConverterContext,
            _request: &ConversionRequest,
            _progress: &dyn ProgressReporter,
        ) -> ConversionResult<ConversionOutput> {
            unreachable!("never converter should not be selected")
        }
    }

    #[test]
    fn dev_resources_root_exists() {
        let ctx = ConverterContext::from_dev_resources().expect("dev resources should exist");

        assert!(ctx.resources_root().ends_with("resources"));
        assert!(ctx.resources_root().is_absolute());
    }

    #[test]
    fn resolves_tool_inside_resources_root() {
        let ctx = ConverterContext::from_dev_resources().expect("dev resources should exist");
        let tool = ctx
            .tool_path("ffmpeg/bin/ffmpeg.exe")
            .expect("ffmpeg should be present in resources");

        assert!(tool.starts_with(ctx.resources_root()));
        assert!(tool.ends_with("ffmpeg.exe"));
    }

    #[test]
    fn rejects_absolute_tool_path() {
        let ctx = ConverterContext::from_dev_resources().expect("dev resources should exist");
        let err = ctx
            .tool_path(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"))
            .expect_err("absolute paths must be rejected");

        assert!(matches!(err, ConversionError::PathEscape { .. }));
    }

    #[test]
    fn rejects_missing_tool_path() {
        let ctx = ConverterContext::from_dev_resources().expect("dev resources should exist");
        let err = ctx
            .tool_path("missing/tool.exe")
            .expect_err("missing tools must be reported");

        assert!(matches!(err, ConversionError::ToolMissing { .. }));
    }

    #[test]
    fn builtins_route_video_and_image_formats() {
        let registry = ConverterRegistry::default();

        assert_eq!(
            registry.find("mp4", "webm").map(Converter::id),
            Some("video")
        );
        assert_eq!(
            registry.find("png", "jpg").map(Converter::id),
            Some("image")
        );
    }

    #[test]
    fn unsupported_format_returns_clear_error() {
        let registry = ConverterRegistry::new(vec![Box::new(NeverConverter)]);
        let input_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        let output_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/out.unknown");
        let request = ConversionRequest {
            input_path,
            output_path,
            target_format: "unknown".to_string(),
            options: HashMap::new(),
        };
        let ctx = ConverterContext::from_dev_resources().expect("dev resources should exist");
        let err = registry
            .convert(&ctx, &request, &NoopReporter)
            .expect_err("unknown conversion should fail");

        assert!(matches!(err, ConversionError::UnsupportedFormat { .. }));
    }

    #[test]
    fn ffmpeg_version_smoke_test() {
        let ctx = ConverterContext::from_dev_resources().expect("dev resources should exist");
        let ffmpeg = ctx
            .tool_path("ffmpeg/bin/ffmpeg.exe")
            .expect("ffmpeg should be present in resources");
        let output =
            run_tool(ffmpeg, &["-version".to_string()], None).expect("ffmpeg -version should run");

        assert!(output.stdout.to_ascii_lowercase().contains("ffmpeg"));
    }

    #[test]
    fn streaming_helper_splits_on_carriage_return_and_newline() {
        let ctx = ConverterContext::from_dev_resources().expect("dev resources should exist");
        let ffmpeg = ctx
            .tool_path("ffmpeg/bin/ffmpeg.exe")
            .expect("ffmpeg should be present in resources");

        let collected = std::sync::Mutex::new(Vec::<String>::new());
        let output = run_tool_with_progress(
            ffmpeg,
            &["-version".to_string()],
            None,
            |line| {
                collected.lock().unwrap().push(line.to_string());
            },
            |_| {},
        )
        .expect("ffmpeg -version should stream");

        assert!(output.status_code == 0);
        let lines = collected.lock().unwrap();
        assert!(lines.iter().any(|l| l.to_ascii_lowercase().contains("ffmpeg")));
    }

    #[test]
    fn clamp_progress_bounds() {
        assert_eq!(clamp_progress(-1.0), 0.0);
        assert_eq!(clamp_progress(0.5), 0.5);
        assert_eq!(clamp_progress(2.0), 1.0);
        assert_eq!(clamp_progress(f32::NAN), 0.0);
    }

    /// 关键回归测试：streaming 回调内 panic（前端 Channel 被 drop、
    /// 用户取消…）必须不能让父进程（Tauri runtime）跟着 abort。
    /// 之前 mod.rs 里有 4 处 `expect(...)`，回调线程一 panic 就会
    /// 让 Mutex 中毒 + 进程 abort —— 这是 PDF→DOCX 闪退的直接元凶。
    #[test]
    fn run_tool_with_progress_swallows_callback_panics() {
        let ctx = ConverterContext::from_dev_resources().expect("dev resources should exist");
        let ffmpeg = ctx
            .tool_path("ffmpeg/bin/ffmpeg.exe")
            .expect("ffmpeg should be present in resources");

        // 一个故意 panic 的回调；如果 panic 没被 catch，整条测试进程会 abort，
        // 测试输出就会变成 "test process abort" 而不是 "passed"。
        let output = run_tool_with_progress(
            ffmpeg,
            &["-version".to_string()],
            None,
            |_| panic!("intentional stdout callback panic"),
            |_| panic!("intentional stderr callback panic"),
        )
        .expect("即使回调 panic，命令本体仍应成功返回");

        assert_eq!(output.status_code, 0);
        // stdout/stderr 缓冲区不依赖回调，所以即便回调爆掉，原始输出仍在。
        assert!(output.stdout.to_ascii_lowercase().contains("ffmpeg"));
    }

    /// 即便其中一个 stream 线程 panic 让 Mutex 中毒，`take_buffer` 也要拿回
    /// 已经写入的字节，不能 panic。
    #[test]
    fn take_buffer_recovers_from_poisoned_mutex() {
        let buf: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(b"hello".to_vec()));

        // 在另一线程里 panic，毒化 mutex。
        let buf_clone = Arc::clone(&buf);
        let _ = std::thread::spawn(move || {
            let _guard = buf_clone.lock().unwrap();
            panic!("毒化 mutex");
        })
        .join();

        assert!(buf.is_poisoned(), "测试前置：mutex 应已被毒化");
        let bytes = take_buffer(&buf);
        assert_eq!(bytes, b"hello", "poisoned 状态下也要拿回已写入数据");
    }
}
