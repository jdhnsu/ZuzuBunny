use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use zuzubunny_lib::converter::{self, ConversionRequest, ConverterContext, NoopReporter};

#[test]
fn backend_image_converter_writes_expected_output() {
    let ctx = ConverterContext::from_dev_resources().expect("resources should be available");
    let case_dir = make_case_dir("image");
    let input_path = case_dir.join("source.bmp");
    let output_path = case_dir.join("converted.png");
    write_bmp_fixture(&input_path);

    let output = converter::convert(
        &ctx,
        &ConversionRequest {
            input_path,
            output_path: output_path.clone(),
            target_format: "png".to_string(),
            options: HashMap::from([("quality".to_string(), "90".to_string())]),
        },
        &NoopReporter,
    )
    .expect("image conversion should succeed");

    assert_eq!(output.status_code, 0);
    assert_eq!(output.output_path, output_path);
    assert_non_empty_file(&output_path);
}

#[test]
fn backend_video_converter_writes_expected_output() {
    let ctx = ConverterContext::from_dev_resources().expect("resources should be available");
    let case_dir = make_case_dir("video");
    let input_path = case_dir.join("source.mp4");
    let output_path = case_dir.join("converted.gif");
    create_video_fixture(&ctx, &input_path);

    let output = converter::convert(
        &ctx,
        &ConversionRequest {
            input_path,
            output_path: output_path.clone(),
            target_format: "gif".to_string(),
            options: HashMap::new(),
        },
        &NoopReporter,
    )
    .expect("video conversion should succeed");

    assert_eq!(output.status_code, 0);
    assert_eq!(output.output_path, output_path);
    assert_non_empty_file(&output_path);
}

#[test]
fn backend_document_converter_writes_expected_output() {
    let ctx = ConverterContext::from_dev_resources().expect("resources should be available");
    let case_dir = make_case_dir("document");
    let input_path = case_dir.join("source.md");
    let output_path = case_dir.join("converted.html");
    fs::write(&input_path, "# Hello\n\nZuzuBunny converter test.\n").expect("write md fixture");

    let output = converter::convert(
        &ctx,
        &ConversionRequest {
            input_path,
            output_path: output_path.clone(),
            target_format: "html".to_string(),
            options: HashMap::new(),
        },
        &NoopReporter,
    )
    .expect("document conversion should succeed");

    assert_eq!(output.status_code, 0);
    assert_eq!(output.output_path, output_path);
    assert_non_empty_file(&output_path);
}

/// 触发 LibreOffice 后端：html→pdf 不在 Pandoc 路径，会走 soffice。
/// 用来验证 `soffice.com` 调用、headless 模式、--outdir 写盘、产物存在等链路。
#[test]
fn backend_document_html_to_pdf_routes_through_libreoffice() {
    let ctx = ConverterContext::from_dev_resources().expect("resources should be available");
    let case_dir = make_case_dir("document-html-pdf");
    let input_path = case_dir.join("sample.html");
    let output_path = case_dir.join("sample.pdf");
    fs::write(
        &input_path,
        b"<!doctype html><html><body><h1>ZuzuBunny</h1><p>soffice smoke test.</p></body></html>",
    )
    .expect("write html fixture");

    let output = converter::convert(
        &ctx,
        &ConversionRequest {
            input_path,
            output_path: output_path.clone(),
            target_format: "pdf".to_string(),
            options: HashMap::new(),
        },
        &NoopReporter,
    )
    .expect("html->pdf conversion should succeed");

    assert_eq!(output.status_code, 0);
    assert_eq!(output.output_path, output_path);
    assert_non_empty_file(&output_path);
    let header = fs::read(&output_path).expect("read pdf");
    assert!(
        header.starts_with(b"%PDF-"),
        "产物前 4 字节应为 PDF 头，实际: {:?}",
        &header[..header.len().min(8)]
    );
}

/// 验证 csv→xlsx 路径（电子表格族强制走 LibreOffice）。
#[test]
fn backend_document_csv_to_xlsx_routes_through_libreoffice() {
    let ctx = ConverterContext::from_dev_resources().expect("resources should be available");
    let case_dir = make_case_dir("document-csv-xlsx");
    let input_path = case_dir.join("data.csv");
    let output_path = case_dir.join("data.xlsx");
    fs::write(&input_path, b"a,b,c\n1,2,3\n4,5,6\n").expect("write csv fixture");

    let output = converter::convert(
        &ctx,
        &ConversionRequest {
            input_path,
            output_path: output_path.clone(),
            target_format: "xlsx".to_string(),
            options: HashMap::new(),
        },
        &NoopReporter,
    )
    .expect("csv->xlsx conversion should succeed");

    assert_eq!(output.status_code, 0);
    assert_eq!(output.output_path, output_path);
    assert_non_empty_file(&output_path);
    // xlsx 是 zip，前两字节应为 "PK"。
    let head = fs::read(&output_path).expect("read xlsx");
    assert!(
        head.starts_with(b"PK"),
        "xlsx 应以 zip 头开始，实际: {:?}",
        &head[..head.len().min(4)]
    );
}

/// LibreOffice 总会按 `<input_stem>.<ext>` 写盘。这里故意把 output_path 的 stem
/// 改成与输入不同，验证 `convert_with_libreoffice` 在拿到 soffice 产物后会
/// 重命名/移动到 request.output_path。
#[test]
fn backend_document_libreoffice_renames_output_to_requested_path() {
    let ctx = ConverterContext::from_dev_resources().expect("resources should be available");
    let case_dir = make_case_dir("document-rename");
    let input_path = case_dir.join("source.html");
    // 故意用一个不同于 source.pdf 的名字。
    let output_path = case_dir.join("renamed-final.pdf");
    fs::write(
        &input_path,
        b"<!doctype html><html><body>rename target</body></html>",
    )
    .expect("write html fixture");

    converter::convert(
        &ctx,
        &ConversionRequest {
            input_path: input_path.clone(),
            output_path: output_path.clone(),
            target_format: "pdf".to_string(),
            options: HashMap::new(),
        },
        &NoopReporter,
    )
    .expect("conversion should succeed");

    assert_non_empty_file(&output_path);
    // 中间产物 source.pdf 应该被搬走或被覆盖之后已不存在。
    let intermediate = case_dir.join("source.pdf");
    assert!(
        !intermediate.exists(),
        "soffice 产物 {} 应该被重命名为 {}",
        intermediate.display(),
        output_path.display(),
    );
}

/// 全链路验证 PDF → DOCX：先用 LibreOffice 把 html 转出 PDF 当 fixture，
/// 再把这个 PDF 转为 DOCX。这个组合曾经是导致软件「窗口闪退」的元凶 ——
/// LibreOffice 处理 PDF 输入时不稳定，新规则改走 **Calibre（ebook-convert.exe）**。
/// 测试既保证 PDF→DOCX 成功，也作为「PDF 输入不再走 LibreOffice」的回归守护。
#[test]
fn backend_document_pdf_to_docx_uses_calibre() {
    let ctx = ConverterContext::from_dev_resources().expect("resources should be available");
    let case_dir = make_case_dir("document-pdf-docx-calibre");
    let pdf_path = case_dir.join("source.pdf");
    create_pdf_fixture(&ctx, &case_dir, &pdf_path);

    let docx_path = case_dir.join("converted.docx");
    let output = converter::convert(
        &ctx,
        &ConversionRequest {
            input_path: pdf_path,
            output_path: docx_path.clone(),
            target_format: "docx".to_string(),
            options: HashMap::new(),
        },
        &NoopReporter,
    )
    .expect("pdf->docx conversion via Calibre should succeed");

    assert_eq!(output.status_code, 0);
    assert_eq!(output.output_path, docx_path);
    assert_non_empty_file(&docx_path);
    // docx 是 zip。
    let head = fs::read(&docx_path).expect("read docx");
    assert!(
        head.starts_with(b"PK"),
        "docx 应以 zip 头开始，实际: {:?}",
        &head[..head.len().min(4)]
    );
}

/// PDF→EPUB 也走 Calibre。EPUB 是 zip，魔数 `PK`。
#[test]
fn backend_document_pdf_to_epub_uses_calibre() {
    let ctx = ConverterContext::from_dev_resources().expect("resources should be available");
    let case_dir = make_case_dir("document-pdf-epub-calibre");
    let pdf_path = case_dir.join("source.pdf");
    create_pdf_fixture(&ctx, &case_dir, &pdf_path);

    let epub_path = case_dir.join("converted.epub");
    converter::convert(
        &ctx,
        &ConversionRequest {
            input_path: pdf_path,
            output_path: epub_path.clone(),
            target_format: "epub".to_string(),
            options: HashMap::new(),
        },
        &NoopReporter,
    )
    .expect("pdf->epub conversion via Calibre should succeed");

    assert_non_empty_file(&epub_path);
    let head = fs::read(&epub_path).expect("read epub");
    assert!(
        head.starts_with(b"PK"),
        "epub 应以 zip 头开始，实际: {:?}",
        &head[..head.len().min(4)]
    );
}

/// 用户实地报告的案例：PDF→HTML 时 agent 选了 ebook-convert，但 Calibre 9.x
/// 已经移除了单文件 HTML 导出器，立刻报 `ValueError: No plugin to handle
/// output format: html`。新路由把 PDF→HTML/HTM 让回 LibreOffice 兜底，
/// 由 Writer + writer_pdf_import 完成。本测试既验证产物正确，也作为
/// "PDF→HTML 永远不要再走 Calibre" 的回归守护。
#[test]
fn backend_document_pdf_to_html_uses_libreoffice() {
    let ctx = ConverterContext::from_dev_resources().expect("resources should be available");
    let case_dir = make_case_dir("document-pdf-html-libreoffice");
    let pdf_path = case_dir.join("source.pdf");
    create_pdf_fixture(&ctx, &case_dir, &pdf_path);

    let html_path = case_dir.join("converted.html");
    converter::convert(
        &ctx,
        &ConversionRequest {
            input_path: pdf_path,
            output_path: html_path.clone(),
            target_format: "html".to_string(),
            options: HashMap::new(),
        },
        &NoopReporter,
    )
    .expect("pdf->html conversion via LibreOffice should succeed");

    assert_non_empty_file(&html_path);
    // LibreOffice Writer 的 HTML 输出以 `<!DOCTYPE` 或 `<html` 开头（不带 BOM）。
    let head = fs::read(&html_path).expect("read html");
    let prefix = String::from_utf8_lossy(&head[..head.len().min(64)]).to_ascii_lowercase();
    assert!(
        prefix.contains("<html") || prefix.contains("<!doctype"),
        "html 文件前缀应当包含 <html 或 <!doctype，实际起头: {prefix}"
    );
}

/// PDF→ODT 是 Calibre 不输出的格式（ODT 不在 CALIBRE_OUTPUT_FORMATS），
/// 所以仍走 LibreOffice 兜底 + writer_pdf_import 滤镜。这条守护
/// "LibreOffice 仍然处理少数 PDF 输入"的子路径不被无意中砍掉。
#[test]
fn backend_document_pdf_to_odt_uses_libreoffice_writer_pdf_import() {
    let ctx = ConverterContext::from_dev_resources().expect("resources should be available");
    let case_dir = make_case_dir("document-pdf-odt-libreoffice");
    let pdf_path = case_dir.join("source.pdf");
    create_pdf_fixture(&ctx, &case_dir, &pdf_path);

    let odt_path = case_dir.join("converted.odt");
    converter::convert(
        &ctx,
        &ConversionRequest {
            input_path: pdf_path,
            output_path: odt_path.clone(),
            target_format: "odt".to_string(),
            options: HashMap::new(),
        },
        &NoopReporter,
    )
    .expect("pdf->odt conversion via LibreOffice should succeed");

    assert_non_empty_file(&odt_path);
    // ODT 也是 zip，前缀 PK。
    let head = fs::read(&odt_path).expect("read odt");
    assert!(
        head.starts_with(b"PK"),
        "odt 应以 zip 头开始，实际: {:?}",
        &head[..head.len().min(4)]
    );
}

/// PDF→XLSX 在 LibreOffice 里没有可行路径（Calc 没 PDF 导入器）。
/// 走到 backend 之前 `pick_backend` 就应该返回 None，让用户收到清晰的
/// `UnsupportedFormat` 而不是「转换中…」后的失败。
#[test]
fn backend_document_pdf_to_xlsx_is_unsupported_format() {
    use zuzubunny_lib::converter::ConversionError;

    let ctx = ConverterContext::from_dev_resources().expect("resources should be available");
    let case_dir = make_case_dir("document-pdf-xlsx-unsupported");
    let pdf_path = case_dir.join("source.pdf");
    create_pdf_fixture(&ctx, &case_dir, &pdf_path);

    let xlsx_path = case_dir.join("converted.xlsx");
    let err = converter::convert(
        &ctx,
        &ConversionRequest {
            input_path: pdf_path,
            output_path: xlsx_path,
            target_format: "xlsx".to_string(),
            options: HashMap::new(),
        },
        &NoopReporter,
    )
    .expect_err("pdf->xlsx should be rejected up front");

    assert!(
        matches!(err, ConversionError::UnsupportedFormat { .. }),
        "expected UnsupportedFormat, got {err:?}"
    );
}

fn create_pdf_fixture(ctx: &ConverterContext, dir: &Path, pdf_path: &Path) {
    // 用 LibreOffice 自己把 html 烤成 PDF —— 这条链路已经被另一个测试守住。
    let html_path = dir.join("seed.html");
    fs::write(
        &html_path,
        b"<!doctype html><html><body><h1>Seed</h1><p>PDF fixture for tests.</p></body></html>",
    )
    .expect("write seed html");

    converter::convert(
        ctx,
        &ConversionRequest {
            input_path: html_path,
            output_path: pdf_path.to_path_buf(),
            target_format: "pdf".to_string(),
            options: HashMap::new(),
        },
        &NoopReporter,
    )
    .expect("seed html->pdf conversion should succeed");
    assert_non_empty_file(pdf_path);
}

#[test]
fn backend_archive_converter_writes_expected_output() {
    let ctx = ConverterContext::from_dev_resources().expect("resources should be available");
    let case_dir = make_case_dir("archive");
    let input_path = case_dir.join("payload.txt");
    let output_path = case_dir.join("payload.zip");
    fs::write(&input_path, b"hello zuzubunny").expect("write payload fixture");

    let output = converter::convert(
        &ctx,
        &ConversionRequest {
            input_path,
            output_path: output_path.clone(),
            target_format: "zip".to_string(),
            options: HashMap::new(),
        },
        &NoopReporter,
    )
    .expect("archive conversion should succeed");

    assert_eq!(output.status_code, 0);
    assert_eq!(output.output_path, output_path);
    assert_non_empty_file(&output_path);
}

fn create_video_fixture(ctx: &ConverterContext, output_path: &Path) {
    let ffmpeg = ctx
        .tool_path("ffmpeg/bin/ffmpeg.exe")
        .expect("ffmpeg should be available");
    let args = vec![
        "-y".to_string(),
        "-f".to_string(),
        "lavfi".to_string(),
        "-i".to_string(),
        "testsrc=size=64x64:rate=5:duration=0.4".to_string(),
        "-an".to_string(),
        "-c:v".to_string(),
        "mpeg4".to_string(),
        output_path.to_string_lossy().into_owned(),
    ];

    converter::run_tool(ffmpeg, &args, output_path.parent()).expect("create video fixture");
    assert_non_empty_file(output_path);
}

fn write_bmp_fixture(path: &Path) {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"BM");
    bytes.extend_from_slice(&70u32.to_le_bytes());
    bytes.extend_from_slice(&[0, 0, 0, 0]);
    bytes.extend_from_slice(&54u32.to_le_bytes());
    bytes.extend_from_slice(&40u32.to_le_bytes());
    bytes.extend_from_slice(&2i32.to_le_bytes());
    bytes.extend_from_slice(&2i32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&24u16.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&2835i32.to_le_bytes());
    bytes.extend_from_slice(&2835i32.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&[
        0x00, 0x00, 0xff, 0x00, 0xff, 0x00, 0x00, 0x00, // bottom row: red, green
        0xff, 0x00, 0x00, 0xff, 0xff, 0xff, 0x00, 0x00, // top row: blue, white
    ]);

    fs::write(path, bytes).expect("write bmp fixture");
}

fn make_case_dir(name: &str) -> PathBuf {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system time should be after unix epoch")
        .as_millis();
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("converter-backend-tests")
        .join(format!("{name}-{stamp}-{}", std::process::id()));

    fs::create_dir_all(&dir).expect("create test case dir");
    dir
}

fn assert_non_empty_file(path: &Path) {
    let metadata = fs::metadata(path).unwrap_or_else(|err| {
        panic!("{} should exist: {err}", path.display());
    });

    assert!(metadata.len() > 0, "{} should not be empty", path.display());
}
