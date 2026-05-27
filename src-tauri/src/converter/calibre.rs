//! Calibre 后端：`ebook-convert.exe` 处理电子书风格的文档转换。
//!
//! 与 LibreOffice 后端的关系（document.rs::pick_backend）：
//! - **PDF→DOCX / EPUB / MOBI / AZW3 / FB2 / TXT / RTF / HTML 等**：归 Calibre。
//!   LibreOffice 把 .pdf 默认关联到 Draw，Draw 又没 Writer 系列的导出器；
//!   就算注入 `--infilter=writer_pdf_import`，对真实世界里有图层/字体回退/
//!   表格结构的 PDF 仍然容易触发崩溃。Calibre 自带专门的 PDF 解析器和
//!   电子书重排逻辑，比 LibreOffice 稳得多。
//! - **PDF→PDF**（同格式直传）和 Office 二进制对子（doc/xls/ppt 等）继续走
//!   LibreOffice —— 那是 LO 的强项，且 Calibre 对 Office 二进制支持有限。
//! - **md/html/rst/tex/ipynb 等纯文本/标记族双向**继续走 Pandoc —— 比 Calibre
//!   快、文本忠实度更高。
//!
//! Calibre Portable 的目录结构有一层"自重复"：
//! `Calibre/Calibre/ebook-convert.exe` —— 第一层是 Portable 容器，第二层
//! 是 Calibre 安装目录本身。`tool_path` 用相对路径会原样校验，不要去掉。

use std::ffi::OsStr;
use std::sync::{Arc, Mutex};

use super::{
    normalize_extension, run_tool_with_progress, ConversionError, ConversionOutput,
    ConversionRequest, ConversionResult, ConverterContext, ProgressReporter, ProgressUpdate,
};

const CALIBRE_TOOL_RELATIVE_PATH: &str = "Calibre/Calibre/ebook-convert.exe";

/// Calibre 接受的输入扩展名 —— **只列「电子书风格」的**，刻意排除
/// docx/rtf/txt/html 这类"普通文档"输入，避免抢走 Pandoc/LibreOffice
/// 的强项（比如 docx→pdf 必须走 LibreOffice，否则 PDF 排版变样）。
///
/// 简化口诀：**Calibre 只在输入是 PDF 或真正的电子书时介入。**
pub const CALIBRE_INPUT_FORMATS: &[&str] =
    &["pdf", "epub", "mobi", "azw3", "azw", "fb2", "lit", "lrf", "pdb"];

/// Calibre 接受的输出扩展名 —— 电子书目标 + 能从 PDF/电子书里抽出来的"普通文档"。
///
/// 注意：Calibre 9.x 已经 **移除了单文件 HTML 输出**（`.html` / `.htm` 都会
/// 报 `ValueError: No plugin to handle output format: html`），只保留打包后的
/// `.htmlz`（zip 包含 html + 资源）。如需单文件 HTML，要走 LibreOffice。
pub const CALIBRE_OUTPUT_FORMATS: &[&str] = &[
    "docx", "epub", "mobi", "azw3", "fb2", "htmlz", "rtf", "txt", "pdf", "lrf", "pdb",
];

/// 路由判断：当前 (input,output) 是不是 Calibre 应该接管的对子。
///
/// 规则：Calibre 必须同时认识 input 和 output。但 **PDF→PDF**（同格式直传）
/// 让出去 —— Calibre 走电子书重排会改变页面布局，用户大概率只是想要
/// 「不变格式优化/重压一遍 PDF」，那个属于 LibreOffice 或纯文件复制的活儿。
pub fn supports(input_ext: &str, output_ext: &str) -> bool {
    if input_ext == "pdf" && output_ext == "pdf" {
        return false;
    }
    CALIBRE_INPUT_FORMATS.contains(&input_ext) && CALIBRE_OUTPUT_FORMATS.contains(&output_ext)
}

/// 调用 `ebook-convert.exe "<input>" "<output>"` 完成转换。
///
/// Calibre 接受输出文件名（不像 soffice 强制按 input_stem 命名），所以
/// 不需要事后重命名兜底；指定的 `request.output_path` 就是最终落盘路径。
///
/// 进度：Calibre 在 stdout 输出形如 `34% 正在对电子书进行转换...` 的行，
/// 解析前导整数百分比，按桶 dedup 后转 `ProgressUpdate`。
pub fn convert_with_calibre(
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

/// 用于文档分类下识别 input/output 扩展名的工具函数 —— document.rs 直接读两个
/// FORMATS 常量也行，这里只是提供一个 `normalize_extension` 后的便捷查询。
pub fn matches_extension(ext: &OsStr, table: &[&str]) -> bool {
    ext.to_str()
        .map(|s| {
            let norm = normalize_extension(s);
            table.contains(&norm.as_str())
        })
        .unwrap_or(false)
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

/// 提取行首形如 `34%` 的整数百分比。Calibre 的进度行典型样本：
/// - `34% 正在对电子书进行转换...`
/// - `67% 正在运行 DOCX Output 插件`
/// - `Detecting structure...`（不带百分比，返回 None）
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
        // 没有 % 符号，不应被识别。
        assert!(parse_percent("42 lines processed").is_none());
        // 数字不在行首，不能算 —— Calibre 的进度行总是 `NN% ...`。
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
    fn ebook_convert_uses_double_calibre_path() {
        // 路径自重复（Calibre/Calibre/...）是 Calibre Portable 的固定布局，
        // 误写成单层 Calibre/ebook-convert.exe 会触发 ToolMissing。
        let ctx = ConverterContext::from_dev_resources()
            .expect("dev resources should exist");
        let tool = ctx
            .tool_path(CALIBRE_TOOL_RELATIVE_PATH)
            .expect("ebook-convert.exe must be at Calibre/Calibre/ebook-convert.exe");
        assert!(tool.ends_with("ebook-convert.exe"));
        // 双层 Calibre：父路径应当是 .../Calibre/Calibre。
        let parent = tool.parent().expect("ebook-convert.exe should have a parent dir");
        assert!(
            parent.ends_with("Calibre"),
            "ebook-convert.exe 的父目录应为 Calibre，实际: {}",
            parent.display()
        );
        let grandparent = parent.parent().expect("expected grandparent dir");
        assert!(
            grandparent.ends_with("Calibre"),
            "expected grandparent dir to also be named Calibre, got: {}",
            grandparent.display()
        );
    }

    #[test]
    fn supports_pdf_to_docx_but_not_pdf_to_pdf() {
        assert!(supports("pdf", "docx"));
        assert!(supports("pdf", "epub"));
        assert!(supports("pdf", "mobi"));
        assert!(supports("epub", "mobi"));
        assert!(supports("mobi", "docx"));
        // PDF→PDF：Calibre 会做电子书重排，破坏原页面布局，让出去。
        assert!(!supports("pdf", "pdf"));
        // 完全不在白名单里的对子。
        assert!(!supports("xlsx", "docx"));
        assert!(!supports("odt", "docx"));
    }

    /// Calibre 9.x 已移除单文件 HTML 导出器，路由层必须把 PDF→HTML/HTM 让给
    /// LibreOffice（Writer 的 HTML 导出仍然工作）。否则用户会得到
    /// `ValueError: No plugin to handle output format: html`。
    /// HTMLZ（打包 HTML）依然可用 —— 它走的是 HTMLZ Output 插件。
    #[test]
    fn calibre_rejects_plain_html_but_accepts_htmlz() {
        assert!(!supports("pdf", "html"), "Calibre 9.x 不再支持 .html 输出");
        assert!(!supports("pdf", "htm"), "同上，.htm 也不支持");
        assert!(supports("pdf", "htmlz"), "HTMLZ 仍由 HTMLZ Output 插件处理");
    }
}
