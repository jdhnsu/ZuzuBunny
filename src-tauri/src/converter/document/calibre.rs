//! Calibre 后端：`ebook-convert.exe` 处理电子书风格的文档转换。
//!
//! Calibre Portable 的目录结构有一层"自重复"：
//! `Calibre/Calibre/ebook-convert.exe` —— 第一层是 Portable 容器，第二层
//! 是 Calibre 安装目录本身。

use std::sync::{Arc, Mutex};

use super::super::{
    run_tool_with_progress, ConversionCategory, ConversionError,
    ConversionOutput, ConversionRequest, ConversionResult, Converter, ConverterContext,
    ProgressReporter, ProgressUpdate,
};
use super::{CALIBRE_INPUT_FORMATS, CALIBRE_OUTPUT_FORMATS};

const CALIBRE_TOOL_RELATIVE_PATH: &str = "Calibre/Calibre/ebook-convert.exe";

pub struct CalibreBackend;

impl Converter for CalibreBackend {
    fn id(&self) -> &'static str {
        "calibre"
    }

    fn category(&self) -> ConversionCategory {
        ConversionCategory::Document
    }

    fn supports(&self, input_ext: &str, output_ext: &str) -> bool {
        if input_ext == "pdf" && output_ext == "pdf" {
            return false;
        }
        CALIBRE_INPUT_FORMATS.contains(&input_ext) && CALIBRE_OUTPUT_FORMATS.contains(&output_ext)
    }

    fn convert(
        &self,
        ctx: &ConverterContext,
        request: &ConversionRequest,
        progress: &dyn ProgressReporter,
    ) -> ConversionResult<ConversionOutput> {
        let ebook_convert = ctx.tool_path_or_plugin(CALIBRE_TOOL_RELATIVE_PATH)?;

        let output_dir = request.output_path.parent().ok_or_else(|| {
            ConversionError::OutputDirectoryUnavailable {
                path: request.output_path.clone(),
            }
        })?;
        std::fs::create_dir_all(output_dir).map_err(|err| ConversionError::Io {
            message: err.to_string(),
        })?;

        let args = vec![
            request.input_path.to_string_lossy().into_owned(),
            request.output_path.to_string_lossy().into_owned(),
        ];

        progress.report(ProgressUpdate::running(
            Some(0.01),
            Some("Calibre 转换中…".into()),
        ));

        let state = Arc::new(Mutex::new(CalibreProgress::default()));
        let stdout_state = Arc::clone(&state);

        let mut output = run_tool_with_progress(
            ebook_convert,
            &args,
            Some(output_dir),
            move |line| {
                if let Ok(mut guard) = stdout_state.lock() {
                    if let Some(update) = guard.consume_line(line) {
                        progress.report(update);
                    }
                }
            },
            |_| {},
        )?;

        output.output_path = request.output_path.clone();
        Ok(output)
    }
}

#[derive(Default)]
struct CalibreProgress {
    last_reported_percent: Option<u32>,
}

impl CalibreProgress {
    fn consume_line(&mut self, line: &str) -> Option<ProgressUpdate> {
        let percent = parse_percent(line)?;
        if self
            .last_reported_percent
            .map(|prev| prev == percent)
            .unwrap_or(false)
        {
            return None;
        }
        self.last_reported_percent = Some(percent);

        let ratio = (percent as f32 / 100.0).clamp(0.0, 1.0);
        Some(ProgressUpdate::running(
            Some(ratio),
            Some(format!("Calibre {percent}%")),
        ))
    }
}

fn parse_percent(line: &str) -> Option<u32> {
    let trimmed = line.trim_start();
    let bytes = trimmed.as_bytes();
    let mut end = 0;
    while end < bytes.len() && bytes[end].is_ascii_digit() {
        end += 1;
    }
    if end == 0 || end >= bytes.len() || bytes[end] != b'%' {
        return None;
    }
    trimmed[..end].parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_leading_percent_with_chinese_text() {
        assert_eq!(parse_percent("34% 正在对电子书进行转换..."), Some(34));
        assert_eq!(parse_percent("67% 正在运行 DOCX Output 插件"), Some(67));
    }

    #[test]
    fn parses_zero_and_hundred() {
        assert_eq!(parse_percent("0% 启动"), Some(0));
        assert_eq!(parse_percent("100% 完成"), Some(100));
    }

    #[test]
    fn ignores_lines_without_leading_percent() {
        assert!(parse_percent("Detecting structure...").is_none());
        assert!(parse_percent("Source base font size is 12.00000pt").is_none());
        assert!(parse_percent("42 lines processed").is_none());
        assert!(parse_percent("processed 42%").is_none());
    }

    #[test]
    fn progress_state_dedups_by_integer_bucket() {
        let mut state = CalibreProgress::default();
        assert!(state.consume_line("34% foo").is_some());
        assert!(state.consume_line("34% bar").is_none(), "同桶应当 dedup");
        assert!(state.consume_line("35% baz").is_some());
        assert!(state.consume_line("not a percent").is_none());
    }

    #[test]
    fn supports_pdf_to_docx_but_not_pdf_to_pdf() {
        assert!(CalibreBackend.supports("pdf", "docx"));
        assert!(CalibreBackend.supports("pdf", "epub"));
        assert!(CalibreBackend.supports("epub", "mobi"));
        assert!(!CalibreBackend.supports("pdf", "pdf"));
        assert!(!CalibreBackend.supports("xlsx", "docx"));
    }

    #[test]
    fn calibre_rejects_plain_html_but_accepts_htmlz() {
        assert!(!CalibreBackend.supports("pdf", "html"), "Calibre 9.x 不再支持 .html 输出");
        assert!(!CalibreBackend.supports("pdf", "htm"));
        assert!(CalibreBackend.supports("pdf", "htmlz"));
    }

    #[test]
    fn ebook_convert_uses_double_calibre_path() {
        let ctx = super::super::super::ConverterContext::from_dev_resources()
            .expect("dev resources should exist");
        let tool = ctx
            .tool_path(CALIBRE_TOOL_RELATIVE_PATH)
            .expect("ebook-convert.exe must be at Calibre/Calibre/ebook-convert.exe");
        assert!(tool.ends_with("ebook-convert.exe"));
        let parent = tool.parent().expect("ebook-convert.exe should have a parent dir");
        assert!(parent.ends_with("Calibre"));
        let grandparent = parent.parent().expect("expected grandparent dir");
        assert!(grandparent.ends_with("Calibre"));
    }
}
