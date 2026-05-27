//! 文档转换模块：薄路由层 + 共享格式常量。
//!
//! 三个后端各自实现 `Converter` trait，由 `DocumentConverter` 根据输入/输出
//! 扩展名选择后端并委托执行。

pub mod calibre;
pub mod libreoffice;
pub mod pandoc;

use std::ffi::OsStr;

use super::{
    normalize_extension, ConversionCategory, ConversionError, ConversionOutput,
    ConversionRequest, ConversionResult, Converter, ConverterContext, ProgressReporter,
};

// ── 共享格式常量 ──

pub const PANDOC_INPUT_FORMATS: &[&str] = &[
    "md", "markdown", "html", "htm", "docx", "odt", "rtf", "epub", "tex", "latex", "ipynb",
    "rst", "org", "txt",
];

pub const PANDOC_OUTPUT_FORMATS: &[&str] = &[
    "md", "markdown", "html", "htm", "docx", "odt", "rtf", "epub", "tex", "latex", "ipynb",
    "rst", "org", "txt", "pdf", "pptx",
];

pub const CALIBRE_INPUT_FORMATS: &[&str] =
    &["pdf", "epub", "mobi", "azw3", "azw", "fb2", "lit", "lrf", "pdb"];

pub const CALIBRE_OUTPUT_FORMATS: &[&str] = &[
    "docx", "epub", "mobi", "azw3", "fb2", "htmlz", "rtf", "txt", "pdf", "lrf", "pdb",
];

pub const LIBREOFFICE_INPUT_FORMATS: &[&str] = &[
    "pdf", "doc", "docx", "odt", "rtf", "html", "htm", "txt", "xls", "xlsx", "ods", "csv", "ppt",
    "pptx", "odp",
];

const LIBREOFFICE_OUTPUT_FORMATS: &[&str] = &[
    "pdf", "doc", "docx", "odt", "rtf", "html", "htm", "txt", "xlsx", "ods", "csv", "pptx", "odp",
];

/// PDF 输入时 LibreOffice 仅允许 Writer 系列输出。
const PDF_TO_LIBREOFFICE_OUTPUTS: &[&str] =
    &["pdf", "docx", "doc", "odt", "rtf", "txt", "html", "htm"];

/// LibreOffice 优先接管的输出格式（Pandoc 写不了或质量很差）。
const LIBREOFFICE_PREFERRED_OUTPUTS: &[&str] =
    &["pdf", "xlsx", "xls", "ods", "csv", "pptx", "ppt", "odp", "doc"];

// ── 后端选择 ──

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Backend {
    Pandoc,
    Calibre,
    LibreOffice,
}

/// 选择后端。按优先级排序：
///
/// 1. **Pandoc**：纯文本/标记族双向 → 最快、文本忠实度最高。
///    例外：输出是 LibreOffice 必须接管的格式时让出。
/// 2. **Calibre**：电子书族对子（含 PDF→DOCX/EPUB/MOBI 等）。
/// 3. **LibreOffice** 兜底：Office 二进制 + PDF→PDF 同格式直传。
/// 4. **Pandoc** 最终兜底：被 LIBREOFFICE_PREFERRED_OUTPUTS 挡掉但 LO 不支持的对子。
fn pick_backend(input_ext: &str, output_ext: &str) -> Option<Backend> {
    // 1) Pandoc 优先
    if input_ext != "pdf"
        && PANDOC_INPUT_FORMATS.contains(&input_ext)
        && PANDOC_OUTPUT_FORMATS.contains(&output_ext)
        && !LIBREOFFICE_PREFERRED_OUTPUTS.contains(&output_ext)
    {
        return Some(Backend::Pandoc);
    }

    // 2) Calibre 次优
    if calibre::CalibreBackend.supports(input_ext, output_ext) {
        return Some(Backend::Calibre);
    }

    // 3) LibreOffice 兜底
    if LIBREOFFICE_INPUT_FORMATS.contains(&input_ext)
        && LIBREOFFICE_OUTPUT_FORMATS.contains(&output_ext)
    {
        if input_ext == "pdf" && !PDF_TO_LIBREOFFICE_OUTPUTS.contains(&output_ext) {
            return None;
        }
        return Some(Backend::LibreOffice);
    }

    // 4) Pandoc 最终兜底
    if PANDOC_INPUT_FORMATS.contains(&input_ext) && PANDOC_OUTPUT_FORMATS.contains(&output_ext) {
        return Some(Backend::Pandoc);
    }

    None
}

// ── 薄路由 Converter ──

pub struct DocumentConverter;

impl Converter for DocumentConverter {
    fn id(&self) -> &'static str {
        "document"
    }

    fn category(&self) -> ConversionCategory {
        ConversionCategory::Document
    }

    fn supports(&self, input_ext: &str, output_ext: &str) -> bool {
        pick_backend(input_ext, output_ext).is_some()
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

        match pick_backend(&input_ext, &output_ext) {
            Some(Backend::Pandoc) => pandoc::PandocBackend.convert(ctx, request, progress),
            Some(Backend::Calibre) => calibre::CalibreBackend.convert(ctx, request, progress),
            Some(Backend::LibreOffice) => libreoffice::LibreOfficeBackend.convert(ctx, request, progress),
            None => Err(ConversionError::UnsupportedFormat {
                input_format: input_ext,
                output_format: output_ext,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pandoc_pairs_route_to_pandoc() {
        assert_eq!(pick_backend("md", "docx"), Some(Backend::Pandoc));
        assert_eq!(pick_backend("md", "html"), Some(Backend::Pandoc));
        assert_eq!(pick_backend("docx", "md"), Some(Backend::Pandoc));
        assert_eq!(pick_backend("rst", "html"), Some(Backend::Pandoc));
        assert_eq!(pick_backend("ipynb", "md"), Some(Backend::Pandoc));
    }

    #[test]
    fn pdf_to_ebook_outputs_route_to_calibre() {
        assert_eq!(pick_backend("pdf", "docx"), Some(Backend::Calibre));
        assert_eq!(pick_backend("pdf", "epub"), Some(Backend::Calibre));
        assert_eq!(pick_backend("pdf", "mobi"), Some(Backend::Calibre));
        assert_eq!(pick_backend("pdf", "azw3"), Some(Backend::Calibre));
        assert_eq!(pick_backend("pdf", "fb2"), Some(Backend::Calibre));
        assert_eq!(pick_backend("pdf", "rtf"), Some(Backend::Calibre));
        assert_eq!(pick_backend("pdf", "txt"), Some(Backend::Calibre));
    }

    #[test]
    fn pdf_to_html_routes_to_libreoffice_not_calibre() {
        assert_eq!(pick_backend("pdf", "html"), Some(Backend::LibreOffice));
        assert_eq!(pick_backend("pdf", "htm"), Some(Backend::LibreOffice));
    }

    #[test]
    fn pdf_to_pdf_routes_to_libreoffice() {
        assert_eq!(pick_backend("pdf", "pdf"), Some(Backend::LibreOffice));
    }

    #[test]
    fn pdf_to_libreoffice_only_outputs_still_route_to_libreoffice() {
        assert_eq!(pick_backend("pdf", "odt"), Some(Backend::LibreOffice));
        assert_eq!(pick_backend("pdf", "doc"), Some(Backend::LibreOffice));
    }

    #[test]
    fn ebook_pairs_route_to_calibre() {
        assert_eq!(pick_backend("epub", "mobi"), Some(Backend::Calibre));
        assert_eq!(pick_backend("mobi", "epub"), Some(Backend::Calibre));
        assert_eq!(pick_backend("azw3", "epub"), Some(Backend::Calibre));
        assert_eq!(pick_backend("fb2", "epub"), Some(Backend::Calibre));
    }

    #[test]
    fn pdf_to_spreadsheet_or_presentation_is_unsupported() {
        assert_eq!(pick_backend("pdf", "xlsx"), None);
        assert_eq!(pick_backend("pdf", "csv"), None);
        assert_eq!(pick_backend("pdf", "ods"), None);
        assert_eq!(pick_backend("pdf", "pptx"), None);
        assert_eq!(pick_backend("pdf", "odp"), None);
    }

    #[test]
    fn pdf_output_routes_to_libreoffice_when_input_supported() {
        assert_eq!(pick_backend("docx", "pdf"), Some(Backend::LibreOffice));
        assert_eq!(pick_backend("html", "pdf"), Some(Backend::LibreOffice));
        assert_eq!(pick_backend("rtf", "pdf"), Some(Backend::LibreOffice));
        assert_eq!(pick_backend("md", "pdf"), Some(Backend::Pandoc));
        assert_eq!(pick_backend("rst", "pdf"), Some(Backend::Pandoc));
    }

    #[test]
    fn spreadsheet_pairs_route_to_libreoffice() {
        assert_eq!(pick_backend("xlsx", "csv"), Some(Backend::LibreOffice));
        assert_eq!(pick_backend("xls", "xlsx"), Some(Backend::LibreOffice));
        assert_eq!(pick_backend("csv", "xlsx"), Some(Backend::LibreOffice));
    }

    #[test]
    fn legacy_office_inputs_route_to_libreoffice() {
        assert_eq!(pick_backend("doc", "docx"), Some(Backend::LibreOffice));
        assert_eq!(pick_backend("ppt", "pdf"), Some(Backend::LibreOffice));
    }

    #[test]
    fn unknown_pairs_are_none() {
        assert!(pick_backend("xyz", "docx").is_none());
        assert!(pick_backend("md", "xyz").is_none());
    }
}
