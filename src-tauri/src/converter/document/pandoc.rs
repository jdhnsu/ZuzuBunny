//! Pandoc 后端：纯文本/标记族文档转换。
//!
//! Pandoc 是最快、文本忠实度最高的后端，处理 md/html/rst/tex/ipynb/epub
//! 等格式的双向转换。当输出是 LibreOffice 必须接管的格式（pdf/xlsx 等）
//! 时由路由层让出。

use std::ffi::OsStr;

use super::{
    super::{
        normalize_extension, run_tool_with_progress, ConversionCategory,
        ConversionOutput, ConversionRequest, ConversionResult, Converter, ConverterContext,
        ProgressReporter, ProgressUpdate,
    },
    PANDOC_INPUT_FORMATS, PANDOC_OUTPUT_FORMATS,
};

pub struct PandocBackend;

impl Converter for PandocBackend {
    fn id(&self) -> &'static str {
        "pandoc"
    }

    fn category(&self) -> ConversionCategory {
        ConversionCategory::Document
    }

    fn supports(&self, input_ext: &str, output_ext: &str) -> bool {
        PANDOC_INPUT_FORMATS.contains(&input_ext) && PANDOC_OUTPUT_FORMATS.contains(&output_ext)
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
            .map(normalize_extension)
            .unwrap_or_default();
        let output_ext = normalize_extension(&request.target_format);

        let pandoc = ctx.tool_path_or_plugin("pandoc/pandoc.exe")?;

        let mut args: Vec<String> = Vec::new();
        if let Some(from) = pandoc_input_format(&input_ext) {
            args.push("-f".to_string());
            args.push(from.to_string());
        }
        if let Some(to) = pandoc_output_format(&output_ext) {
            args.push("-t".to_string());
            args.push(to.to_string());
        }
        if matches!(output_ext.as_str(), "pdf" | "tex" | "latex") {
            args.push("--pdf-engine=xelatex".to_string());
        }
        if let Some(standalone) = request.options.get("standalone") {
            if standalone == "true" {
                args.push("--standalone".to_string());
            }
        }
        args.push(request.input_path.to_string_lossy().into_owned());
        args.push("-o".to_string());
        args.push(request.output_path.to_string_lossy().into_owned());

        progress.report(ProgressUpdate::running(None, Some("Pandoc 转换中".into())));

        let mut output = run_tool_with_progress(
            pandoc,
            &args,
            request.output_path.parent(),
            |_| {},
            |_| {},
        )?;
        output.output_path = request.output_path.clone();
        Ok(output)
    }
}

fn pandoc_input_format(ext: &str) -> Option<&'static str> {
    match ext {
        "md" | "markdown" | "txt" => Some("markdown"),
        "html" | "htm" => Some("html"),
        "docx" => Some("docx"),
        "odt" => Some("odt"),
        "rtf" => Some("rtf"),
        "epub" => Some("epub"),
        "tex" | "latex" => Some("latex"),
        "ipynb" => Some("ipynb"),
        "rst" => Some("rst"),
        "org" => Some("org"),
        _ => None,
    }
}

fn pandoc_output_format(ext: &str) -> Option<&'static str> {
    match ext {
        "md" | "markdown" => Some("markdown"),
        "html" | "htm" => Some("html"),
        "docx" => Some("docx"),
        "odt" => Some("odt"),
        "rtf" => Some("rtf"),
        "epub" => Some("epub"),
        "tex" | "latex" => Some("latex"),
        "ipynb" => Some("ipynb"),
        "rst" => Some("rst"),
        "org" => Some("org"),
        "txt" => Some("plain"),
        "pdf" => Some("pdf"),
        "pptx" => Some("pptx"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pandoc_supports_md_to_docx() {
        assert!(PandocBackend.supports("md", "docx"));
        assert!(PandocBackend.supports("html", "md"));
        assert!(PandocBackend.supports("ipynb", "rst"));
    }

    #[test]
    fn pandoc_input_format_normalizes_md() {
        assert_eq!(pandoc_input_format("md"), Some("markdown"));
        assert_eq!(pandoc_input_format("txt"), Some("markdown"));
        assert_eq!(pandoc_input_format("htm"), Some("html"));
    }

    #[test]
    fn pandoc_output_format_normalizes_txt() {
        assert_eq!(pandoc_output_format("txt"), Some("plain"));
        assert_eq!(pandoc_output_format("htm"), Some("html"));
    }
}
