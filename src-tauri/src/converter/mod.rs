pub mod image;
pub mod video;

use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    ffi::OsStr,
    fmt,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};
use tauri::Manager;

const OUTPUT_SUMMARY_LIMIT: usize = 4 * 1024;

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
            } => write!(
                f,
                "unsupported conversion: {input_format} -> {output_format}"
            ),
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
        })
    }

    pub fn from_app<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> ConversionResult<Self> {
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
}

pub trait Converter {
    fn id(&self) -> &'static str;
    fn category(&self) -> ConversionCategory;
    fn supports(&self, input_ext: &str, output_ext: &str) -> bool;
    fn convert(
        &self,
        ctx: &ConverterContext,
        request: &ConversionRequest,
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

        converter.convert(ctx, request)
    }
}

pub fn convert(
    ctx: &ConverterContext,
    request: &ConversionRequest,
) -> ConversionResult<ConversionOutput> {
    ConverterRegistry::default().convert(ctx, request)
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

pub fn normalize_extension(ext: &str) -> String {
    ext.trim().trim_start_matches('.').to_ascii_lowercase()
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
            .convert(&ctx, &request)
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
}
