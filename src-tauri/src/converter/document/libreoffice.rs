//! LibreOffice 后端：Office 二进制文档转换（doc/xls/ppt/pdf 等）。
//!
//! LibreOffice 完全静默运行，stderr/stdout 几乎没有进度信号。
//! UI 层面应该按用户体验直接显示「无限走马灯」直到 Rust 返回。

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use super::super::{
    ConversionCategory, ConversionError, ConversionOutput, ConversionRequest, ConversionResult,
    Converter, ConverterContext, ProgressReporter, ProgressUpdate,
};
use super::LIBREOFFICE_INPUT_FORMATS;

pub struct LibreOfficeBackend;

impl Converter for LibreOfficeBackend {
    fn id(&self) -> &'static str {
        "libreoffice"
    }

    fn category(&self) -> ConversionCategory {
        ConversionCategory::Document
    }

    fn supports(&self, input_ext: &str, output_ext: &str) -> bool {
        LIBREOFFICE_INPUT_FORMATS.contains(&input_ext)
            && libreoffice_filter(output_ext).is_some()
    }

    fn convert(
        &self,
        ctx: &ConverterContext,
        request: &ConversionRequest,
        progress: &dyn ProgressReporter,
    ) -> ConversionResult<ConversionOutput> {
        let input_ext = request
            .input_path
            .extension()
            .and_then(OsStr::to_str)
            .map(super::super::normalize_extension)
            .unwrap_or_default();
        let output_ext = super::super::normalize_extension(&request.target_format);

        let soffice =
            ctx.tool_path_or_plugin("LibreOfficePortable/App/libreoffice/program/soffice.com")?;

        let output_dir = request.output_path.parent().ok_or_else(|| {
            ConversionError::OutputDirectoryUnavailable {
                path: request.output_path.clone(),
            }
        })?;
        fs::create_dir_all(output_dir).map_err(|err| ConversionError::Io {
            message: err.to_string(),
        })?;

        let user_profile = isolated_user_profile_uri();
        let convert_target = libreoffice_filter(&output_ext)
            .ok_or_else(|| ConversionError::UnsupportedFormat {
                input_format: input_ext.clone(),
                output_format: output_ext.clone(),
            })?;

        let mut args: Vec<String> = vec![
            "--headless".to_string(),
            "--norestore".to_string(),
            "--nologo".to_string(),
            "--nofirststartwizard".to_string(),
            format!("-env:UserInstallation={user_profile}"),
        ];

        if let Some(infilter) = libreoffice_infilter(&input_ext, &output_ext) {
            args.push(format!("--infilter={infilter}"));
        }

        args.push("--convert-to".to_string());
        args.push(convert_target.to_string());
        args.push("--outdir".to_string());
        args.push(output_dir.to_string_lossy().into_owned());
        args.push(request.input_path.to_string_lossy().into_owned());

        progress.report(ProgressUpdate::running(
            None,
            Some("LibreOffice 排版转换中…".into()),
        ));

        let mut output = super::super::run_tool_with_progress(
            soffice,
            &args,
            Some(output_dir),
            |_| {},
            |_| {},
        )?;

        let produced = expected_libreoffice_output(&request.input_path, output_dir, &output_ext);
        if !produced.exists() {
            return Err(ConversionError::ProcessFailed {
                executable: PathBuf::from("soffice.com"),
                status_code: Some(output.status_code),
                stdout: output.stdout.clone(),
                stderr: format!(
                    "LibreOffice 未生成预期输出文件: {}\n{}",
                    produced.display(),
                    output.stderr
                ),
            });
        }

        if produced != request.output_path {
            if request.output_path.exists() {
                fs::remove_file(&request.output_path).map_err(|err| ConversionError::Io {
                    message: err.to_string(),
                })?;
            }
            fs::rename(&produced, &request.output_path).map_err(|err| ConversionError::Io {
                message: err.to_string(),
            })?;
        }

        output.output_path = request.output_path.clone();
        Ok(output)
    }
}

fn isolated_user_profile_uri() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("zuzu-lo-profile-{}-{}", std::process::id(), nanos));
    let _ = fs::create_dir_all(&dir);
    let mut path = dir.to_string_lossy().replace('\\', "/");
    if !path.starts_with('/') {
        path.insert(0, '/');
    }
    format!("file://{path}")
}

fn libreoffice_infilter(input_ext: &str, output_ext: &str) -> Option<&'static str> {
    const WRITER_OUTPUTS: &[&str] = &["docx", "doc", "odt", "rtf", "txt", "html", "htm"];
    if input_ext == "pdf" && WRITER_OUTPUTS.contains(&output_ext) {
        Some("writer_pdf_import")
    } else {
        None
    }
}

/// 返回 LibreOffice 的 `--convert-to` 参数值；不支持的扩展名返回 None。
fn libreoffice_filter(ext: &str) -> Option<&'static str> {
    match ext {
        "htm" | "html" => Some("html"),
        "txt" => Some("txt:Text (encoded):UTF8"),
        "csv" => Some("csv"),
        "pdf" => Some("pdf"),
        "docx" => Some("docx"),
        "doc" => Some("doc"),
        "odt" => Some("odt"),
        "rtf" => Some("rtf"),
        "xlsx" => Some("xlsx"),
        "ods" => Some("ods"),
        "pptx" => Some("pptx"),
        "odp" => Some("odp"),
        _ => None,
    }
}

fn expected_libreoffice_output(input: &Path, outdir: &Path, output_ext: &str) -> PathBuf {
    let stem = input
        .file_stem()
        .and_then(OsStr::to_str)
        .unwrap_or("output");
    let on_disk_ext = match output_ext {
        "htm" => "html",
        other => other,
    };
    outdir.join(format!("{stem}.{on_disk_ext}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn libreoffice_supports_docx_to_pdf() {
        assert!(LibreOfficeBackend.supports("docx", "pdf"));
        assert!(LibreOfficeBackend.supports("html", "pdf"));
        assert!(LibreOfficeBackend.supports("xlsx", "csv"));
    }

    #[test]
    fn libreoffice_filter_disambiguates_text_export() {
        assert_eq!(libreoffice_filter("txt"), Some("txt:Text (encoded):UTF8"));
        assert_eq!(libreoffice_filter("htm"), Some("html"));
        assert_eq!(libreoffice_filter("pdf"), Some("pdf"));
        assert_eq!(libreoffice_filter("totally-unknown"), None);
    }

    #[test]
    fn expected_output_uses_input_stem() {
        let out = expected_libreoffice_output(
            Path::new("C:/in/report.pdf"),
            Path::new("C:/out"),
            "docx",
        );
        assert_eq!(out, PathBuf::from("C:/out/report.docx"));
    }

    #[test]
    fn expected_output_normalizes_htm_to_html() {
        let out = expected_libreoffice_output(
            Path::new("C:/in/page.docx"),
            Path::new("C:/out"),
            "htm",
        );
        assert_eq!(out, PathBuf::from("C:/out/page.html"));
    }

    #[test]
    fn isolated_user_profile_uri_is_a_file_url_with_three_slashes() {
        let uri = isolated_user_profile_uri();
        assert!(uri.starts_with("file:///"), "URI 必须以 file:/// 开头，实际: {uri}");
        assert!(!uri.contains('\\'), "URI 不应包含反斜杠，实际: {uri}");
    }

    #[test]
    fn libreoffice_uses_console_wrapper_on_disk() {
        let ctx = super::super::super::ConverterContext::from_dev_resources()
            .expect("dev resources should be available");
        let soffice = ctx
            .tool_path("LibreOfficePortable/App/libreoffice/program/soffice.com")
            .expect("soffice.com console wrapper must be present");
        assert!(soffice.ends_with("soffice.com"));
    }

    #[test]
    fn pdf_infilter_only_applied_for_writer_outputs() {
        assert_eq!(libreoffice_infilter("pdf", "docx"), Some("writer_pdf_import"));
        assert_eq!(libreoffice_infilter("pdf", "pdf"), None);
        assert_eq!(libreoffice_infilter("docx", "pdf"), None);
    }
}
