use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use super::calibre;
use super::{
    normalize_extension, run_tool_with_progress, ConversionCategory, ConversionError,
    ConversionOutput, ConversionRequest, ConversionResult, Converter, ConverterContext,
    ProgressReporter, ProgressUpdate,
};

const PANDOC_INPUT_FORMATS: &[&str] = &[
    "md", "markdown", "html", "htm", "docx", "odt", "rtf", "epub", "tex", "latex", "ipynb",
    "rst", "org", "txt",
];

const PANDOC_OUTPUT_FORMATS: &[&str] = &[
    "md", "markdown", "html", "htm", "docx", "odt", "rtf", "epub", "tex", "latex", "ipynb",
    "rst", "org", "txt", "pdf", "pptx",
];

const LIBREOFFICE_INPUT_FORMATS: &[&str] = &[
    "pdf", "doc", "docx", "odt", "rtf", "html", "htm", "txt", "xls", "xlsx", "ods", "csv", "ppt",
    "pptx", "odp",
];

const LIBREOFFICE_OUTPUT_FORMATS: &[&str] = &[
    "pdf", "doc", "docx", "odt", "rtf", "html", "htm", "txt", "xlsx", "ods", "csv", "pptx", "odp",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Backend {
    Pandoc,
    Calibre,
    LibreOffice,
}

/// 选择后端。按"低优先级先选"的思路（参考 jdhnsu/Portable-ConvertX 的
/// conversions.json priority 排序）：
///
/// 1. **Pandoc**：纯文本/标记族双向都识别 → Pandoc。最快、文本忠实度最高，
///    且不会用 xelatex 失败的对子（如 md→docx、html→md）都跑这里。
///    例外：当输出是 LibreOffice 必须接管的格式（pdf、xlsx 等）时让出去。
/// 2. **Calibre**：电子书族对子（含 **PDF→DOCX/EPUB/MOBI/AZW3/FB2/HTML/RTF/TXT**）
///    → Calibre。LibreOffice 把 .pdf 默认关联到 Draw 后再转 Writer 系列，
///    在真实 PDF 上容易崩 —— Calibre 自带 PDF 解析器，稳定得多。
/// 3. **LibreOffice** 兜底：Office 二进制（doc/docx/odt/xls/xlsx/csv/ppt/pptx/odp）、
///    PDF→PDF 同格式直传、以及"前两者都不会但 LO 会"的对子。
fn pick_backend(input_ext: &str, output_ext: &str) -> Option<Backend> {
    // ---- LibreOffice 必须接管的输出（Pandoc 写不了或质量很差）----
    const LIBREOFFICE_PREFERRED_OUTPUTS: &[&str] =
        &["pdf", "xlsx", "xls", "ods", "csv", "pptx", "ppt", "odp", "doc"];

    // ---- 1) Pandoc 优先 ----
    // 纯文本/标记族双向都识别，且输出不是 LibreOffice 必须接管的 →  Pandoc。
    // 例外：PDF 输入 Pandoc 完全读不了，让 Calibre 接。
    if input_ext != "pdf"
        && PANDOC_INPUT_FORMATS.contains(&input_ext)
        && PANDOC_OUTPUT_FORMATS.contains(&output_ext)
        && !LIBREOFFICE_PREFERRED_OUTPUTS.contains(&output_ext)
    {
        return Some(Backend::Pandoc);
    }

    // ---- 2) Calibre 次优（电子书族）----
    // 包含 PDF→DOCX/EPUB/MOBI 等关键对子。这是修 PDF→DOCX 闪退的核心路径。
    if calibre::supports(input_ext, output_ext) {
        return Some(Backend::Calibre);
    }

    // ---- 3) LibreOffice 兜底 ----
    if LIBREOFFICE_INPUT_FORMATS.contains(&input_ext)
        && LIBREOFFICE_OUTPUT_FORMATS.contains(&output_ext)
    {
        // 历史保留：PDF 输入只允许 Writer 系列输出（Calc/Impress 没 PDF
        // 导入器）。pdf→xlsx/csv/ods/pptx/odp 在 Calibre 也不支持，结果是
        // 没有任何后端接 → 返回 None → UI 拿到 UnsupportedFormat。
        if input_ext == "pdf"
            && !PDF_TO_LIBREOFFICE_OUTPUTS.contains(&output_ext)
        {
            return None;
        }
        return Some(Backend::LibreOffice);
    }

    // ---- 4) 最后的 Pandoc 兜底：上面被 LIBREOFFICE_PREFERRED_OUTPUTS 挡掉的
    // 但 LibreOffice 也不支持的，比如 md→pdf —— Pandoc 用 xelatex 试一下，
    // 装了的话就能成。
    if PANDOC_INPUT_FORMATS.contains(&input_ext) && PANDOC_OUTPUT_FORMATS.contains(&output_ext) {
        return Some(Backend::Pandoc);
    }

    None
}

/// PDF 输入历史白名单：LibreOffice 路径上 PDF 仅能转这些（Writer 系列 + PDF 本身）。
/// 现在大部分对子（pdf→docx/rtf/txt/html/htm）改由 Calibre 处理；这个常量留下
/// 是给 PDF→PDF / PDF→ODT / PDF→DOC 这类仍由 LibreOffice 接管的 fallback 用。
const PDF_TO_LIBREOFFICE_OUTPUTS: &[&str] =
    &["pdf", "docx", "doc", "odt", "rtf", "txt", "html", "htm"];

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
            Some(Backend::Pandoc) => convert_with_pandoc(ctx, request, progress, &input_ext, &output_ext),
            Some(Backend::Calibre) => calibre::convert_with_calibre(ctx, request, progress),
            Some(Backend::LibreOffice) => {
                convert_with_libreoffice(ctx, request, progress, &input_ext, &output_ext)
            }
            None => Err(ConversionError::UnsupportedFormat {
                input_format: input_ext,
                output_format: output_ext,
            }),
        }
    }
}

fn convert_with_pandoc(
    ctx: &ConverterContext,
    request: &ConversionRequest,
    progress: &dyn ProgressReporter,
    input_ext: &str,
    output_ext: &str,
) -> ConversionResult<ConversionOutput> {
    let pandoc = ctx.tool_path_or_plugin("pandoc/pandoc.exe")?;

    let mut args: Vec<String> = Vec::new();
    if let Some(from) = pandoc_input_format(input_ext) {
        args.push("-f".to_string());
        args.push(from.to_string());
    }
    if let Some(to) = pandoc_output_format(output_ext) {
        args.push("-t".to_string());
        args.push(to.to_string());
    }
    if matches!(output_ext, "pdf" | "tex" | "latex") {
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

/// LibreOffice 完全静默运行，stderr/stdout 几乎没有进度信号。
/// 因此 UI 层面应该按用户体验直接显示「无限走马灯」直到 Rust 返回。
/// 这里只发一次 `running` 但 progress=None，让前端进入 indeterminate 状态。
fn convert_with_libreoffice(
    ctx: &ConverterContext,
    request: &ConversionRequest,
    progress: &dyn ProgressReporter,
    input_ext: &str,
    output_ext: &str,
) -> ConversionResult<ConversionOutput> {
    // 必须使用 soffice.com（控制台子系统 wrapper），不能用 soffice.exe（GUI 子系统）。
    // Windows 上 soffice.exe 会从调用方控制台脱离，子进程立刻返回但实际工作
    // 还没开始 —— 而我们靠 child.wait() + outdir 里有没有产物来判断成败，结果就是
    // 转换永远「失败」。soffice.com 是同步的，stdout/stderr/exit code 都会按预期返回。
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
    let convert_target = libreoffice_filter(output_ext);

    let mut args: Vec<String> = vec![
        "--headless".to_string(),
        "--norestore".to_string(),
        "--nologo".to_string(),
        "--nofirststartwizard".to_string(),
        format!("-env:UserInstallation={user_profile}"),
    ];

    // 输入侧需要显式过滤器的情况。
    // PDF：LibreOffice 默认按扩展名把 .pdf 关联到 Draw，但 Draw 没有
    // Writer 系列（docx/doc/odt/rtf/txt/html）导出器，会以 "no export filter"
    // 错误退出。强制用 writer_pdf_import，让 PDF 当作 Writer 文档导入。
    if let Some(infilter) = libreoffice_infilter(input_ext, output_ext) {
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

    let mut output = run_tool_with_progress(
        soffice,
        &args,
        Some(output_dir),
        |_| {},
        |_| {},
    )?;

    let produced = expected_libreoffice_output(&request.input_path, output_dir, output_ext);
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

/// LibreOffice 多实例并发会撞用户配置目录的锁，给每次调用挂一个独立的
/// 临时 UserInstallation 隔离。返回值是 `file:///` 形式的 URI。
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

/// 某些输入 LibreOffice 默认会选错应用打开，需要显式指定导入过滤器。
///
/// 目前只针对 PDF：扩展名 `.pdf` 默认关联到 Draw（PDF 是矢量图层组合，Draw
/// 才是 LibreOffice 里能完全描述 PDF 的应用），但 Draw 不会导出 Writer 系列
/// （docx/doc/odt/rtf/txt/html），soffice 会以 `no export filter` 退出。
/// 用 `writer_pdf_import` 强迫 PDF 用 Writer 导入器载入，然后才能用对应的
/// Writer 导出器写盘。
///
/// 注意：PDF→PDF 不需要也不应该用 `writer_pdf_import`（会丢矢量信息），让
/// LibreOffice 走 Draw 默认链路即可。
fn libreoffice_infilter(input_ext: &str, output_ext: &str) -> Option<&'static str> {
    const WRITER_OUTPUTS: &[&str] = &["docx", "doc", "odt", "rtf", "txt", "html", "htm"];
    if input_ext == "pdf" && WRITER_OUTPUTS.contains(&output_ext) {
        Some("writer_pdf_import")
    } else {
        None
    }
}

/// 个别扩展名 LibreOffice 需要指定具体的导出过滤器，否则会产出意料之外的格式。
fn libreoffice_filter(ext: &str) -> &'static str {
    match ext {
        "htm" | "html" => "html",
        "txt" => "txt:Text (encoded):UTF8",
        "csv" => "csv",
        "pdf" => "pdf",
        "docx" => "docx",
        "doc" => "doc",
        "odt" => "odt",
        "rtf" => "rtf",
        "xlsx" => "xlsx",
        "ods" => "ods",
        "pptx" => "pptx",
        "odp" => "odp",
        _ => "pdf",
    }
}

/// LibreOffice 总是按 `<输入文件名>.<目标扩展>` 在 outdir 里写出结果，
/// 这里推断它具体写到哪个路径，方便后续重命名到 request.output_path。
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
    fn pandoc_pairs_route_to_pandoc() {
        assert_eq!(pick_backend("md", "docx"), Some(Backend::Pandoc));
        assert_eq!(pick_backend("md", "html"), Some(Backend::Pandoc));
        assert_eq!(pick_backend("docx", "md"), Some(Backend::Pandoc));
        assert_eq!(pick_backend("rst", "html"), Some(Backend::Pandoc));
        assert_eq!(pick_backend("ipynb", "md"), Some(Backend::Pandoc));
    }

    /// PDF→DOCX 是用户报告闪退的核心场景。新规则把它路由到 Calibre
    /// 而不是 LibreOffice —— LibreOffice 在真实 PDF 上不稳定（Draw 路径 +
    /// no export filter），Calibre 自带 PDF 解析器，稳得多。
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

    /// Calibre 9.x 不再有 .html / .htm 导出器（`No plugin to handle output
    /// format: html`），LibreOffice 兜底（Writer 的 HTML 导出 + writer_pdf_import）。
    /// 这条用户实地踩过 —— agent 选了 ebook-convert 但 Calibre 立刻报错。
    #[test]
    fn pdf_to_html_routes_to_libreoffice_not_calibre() {
        assert_eq!(pick_backend("pdf", "html"), Some(Backend::LibreOffice));
        assert_eq!(pick_backend("pdf", "htm"), Some(Backend::LibreOffice));
    }

    /// PDF→PDF 不绕 Calibre（Calibre 会做电子书重排，破坏原页面布局）。
    /// LibreOffice 兜底处理同格式直传（实际上多半是元数据校正/重压一遍）。
    #[test]
    fn pdf_to_pdf_routes_to_libreoffice() {
        assert_eq!(pick_backend("pdf", "pdf"), Some(Backend::LibreOffice));
    }

    /// PDF→ODT / PDF→DOC 这两个 Calibre 不输出但 LibreOffice 输出的对子，
    /// 仍走 LibreOffice 兜底，并带 writer_pdf_import 滤镜。
    #[test]
    fn pdf_to_libreoffice_only_outputs_still_route_to_libreoffice() {
        assert_eq!(pick_backend("pdf", "odt"), Some(Backend::LibreOffice));
        assert_eq!(pick_backend("pdf", "doc"), Some(Backend::LibreOffice));
    }

    /// 其它电子书互转也归 Calibre：epub→mobi、epub→docx 等。
    #[test]
    fn ebook_pairs_route_to_calibre() {
        assert_eq!(pick_backend("epub", "mobi"), Some(Backend::Calibre));
        assert_eq!(pick_backend("mobi", "epub"), Some(Backend::Calibre));
        assert_eq!(pick_backend("azw3", "epub"), Some(Backend::Calibre));
        assert_eq!(pick_backend("fb2", "epub"), Some(Backend::Calibre));
    }

    /// PDF 输入到 Calc/Impress 系列输出（xlsx/csv/ods/pptx/odp）都没后端。
    /// 早点在 pick 阶段拒掉，让前端拿到 `UnsupportedFormat`，而不是
    /// 「转换中…然后失败」的体验。
    #[test]
    fn pdf_to_spreadsheet_or_presentation_is_unsupported() {
        assert_eq!(pick_backend("pdf", "xlsx"), None);
        assert_eq!(pick_backend("pdf", "csv"), None);
        assert_eq!(pick_backend("pdf", "ods"), None);
        assert_eq!(pick_backend("pdf", "pptx"), None);
        assert_eq!(pick_backend("pdf", "odp"), None);
    }

    #[test]
    fn pdf_infilter_only_applied_for_writer_outputs() {
        // PDF → Writer 系列：必须注入 writer_pdf_import，否则 Draw 没导出器。
        assert_eq!(libreoffice_infilter("pdf", "docx"), Some("writer_pdf_import"));
        assert_eq!(libreoffice_infilter("pdf", "doc"), Some("writer_pdf_import"));
        assert_eq!(libreoffice_infilter("pdf", "odt"), Some("writer_pdf_import"));
        assert_eq!(libreoffice_infilter("pdf", "rtf"), Some("writer_pdf_import"));
        assert_eq!(libreoffice_infilter("pdf", "txt"), Some("writer_pdf_import"));
        assert_eq!(libreoffice_infilter("pdf", "html"), Some("writer_pdf_import"));
        assert_eq!(libreoffice_infilter("pdf", "htm"), Some("writer_pdf_import"));
        // PDF → PDF：不注入 —— Writer 重新渲染 PDF 会丢矢量结构，应该让
        // LibreOffice 走 Draw 默认链路。
        assert_eq!(libreoffice_infilter("pdf", "pdf"), None);
        // 非 PDF 输入：从不注入。
        assert_eq!(libreoffice_infilter("docx", "pdf"), None);
        assert_eq!(libreoffice_infilter("html", "docx"), None);
    }

    #[test]
    fn pdf_output_routes_to_libreoffice_when_input_supported() {
        // 输入是 LibreOffice 能读的，PDF 输出走 soffice 避免 xelatex 依赖。
        assert_eq!(pick_backend("docx", "pdf"), Some(Backend::LibreOffice));
        assert_eq!(pick_backend("html", "pdf"), Some(Backend::LibreOffice));
        assert_eq!(pick_backend("rtf", "pdf"), Some(Backend::LibreOffice));
        // 输入是纯文本/标记族（md/rst/tex），LibreOffice 不认；交回 pandoc，
        // 由用户的 LaTeX 环境决定是否成功。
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
    fn libreoffice_filter_disambiguates_text_export() {
        // txt 必须带 UTF-8 编码后缀，否则 LibreOffice 会弹出编码选择对话框 ——
        // 在 --headless 下会直接挂死。这条断言保护这个不变量。
        assert_eq!(libreoffice_filter("txt"), "txt:Text (encoded):UTF8");
        assert_eq!(libreoffice_filter("htm"), "html");
        assert_eq!(libreoffice_filter("html"), "html");
        assert_eq!(libreoffice_filter("pdf"), "pdf");
        assert_eq!(libreoffice_filter("xlsx"), "xlsx");
        // 未知扩展退化为 PDF（最安全的可视化导出）。
        assert_eq!(libreoffice_filter("totally-unknown"), "pdf");
    }

    #[test]
    fn isolated_user_profile_uri_is_a_file_url_with_three_slashes() {
        let uri = isolated_user_profile_uri();
        // LibreOffice 只认 `file:///...` 形式，少一个 / 它会静默忽略
        // 并退回默认 user profile，导致并发调用撞锁。
        assert!(
            uri.starts_with("file:///"),
            "URI 必须以 file:/// 开头，实际: {uri}"
        );
        // 路径分隔符必须是 `/`，不能含反斜杠。
        assert!(
            !uri.contains('\\'),
            "URI 不应包含反斜杠，实际: {uri}"
        );
        // 隔离目录应当确实被创建出来。
        let path = uri.trim_start_matches("file:///");
        let path = if cfg!(windows) {
            // file:///C:/... 去掉前导 / 才是合法 Windows 路径
            path.to_string()
        } else {
            format!("/{path}")
        };
        assert!(
            Path::new(&path).exists(),
            "隔离 user profile 目录应已创建: {path}"
        );
    }

    #[test]
    fn expected_output_uses_input_stem_for_spreadsheet() {
        let out = expected_libreoffice_output(
            Path::new("C:/in/data.csv"),
            Path::new("C:/out"),
            "xlsx",
        );
        assert_eq!(out, PathBuf::from("C:/out/data.xlsx"));
    }

    /// 探针：用 `from_dev_resources` 解析 `soffice.com`，确认资源目录里
    /// 确实有 console wrapper —— 如果有人误把它换回 `soffice.exe`，
    /// 这条会立刻失败。
    #[test]
    fn libreoffice_uses_console_wrapper_on_disk() {
        let ctx = ConverterContext::from_dev_resources()
            .expect("dev resources should be available");
        let soffice = ctx
            .tool_path("LibreOfficePortable/App/libreoffice/program/soffice.com")
            .expect("soffice.com console wrapper must be present");
        assert!(soffice.ends_with("soffice.com"));
    }
}
