//! Agent 工具集成测试。
//!
//! 测试范围：
//! - file: read / write / list
//! - shell: cmd / powershell
//! - image: analyze (尺寸检测、base64)
//! - converter: ffmpeg / magick / 7z 桥接
//!
//! 要求 `src-tauri/resources/` 下存在对应的工具二进制。

use std::{
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use zuzubunny_lib::{
    agent::tools::{
        converter::create_converter_tools,
        file::{ListFilesTool, ReadFileTool, WriteFileTool},
        image::AnalyzeImageTool,
        shell::{CmdTool, PowerShellTool},
        Tool, ToolRegistry,
    },
    agent::types::ToolContext,
    converter::ConverterContext,
};

// ── 辅助 ──────────────────────────────────────────────────────────

fn make_ctx() -> (ToolContext, PathBuf) {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis();
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("agent-tool-tests")
        .join(format!("case-{stamp}-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("create test dir");

    // 同时创建 zuzu_out 子目录
    fs::create_dir_all(dir.join("zuzu_out")).ok();

    (ToolContext::new(dir.clone(), vec![], 0), dir)
}

fn converter_ctx() -> ConverterContext {
    ConverterContext::from_dev_resources().expect("dev resources should be available")
}

fn assert_non_empty(path: &Path) {
    let m = fs::metadata(path).unwrap_or_else(|e| panic!("{} should exist: {e}", path.display()));
    assert!(m.len() > 0, "{} should not be empty", path.display());
}

// ═══════════════════════════════════════════════════════════════════
// 文件工具测试
// ═══════════════════════════════════════════════════════════════════

#[test]
fn file_read_text() {
    let (ctx, dir) = make_ctx();
    let file = dir.join("hello.txt");
    fs::write(&file, "你好，ZuzuBunny！").unwrap();

    let tool = ReadFileTool;
    let result = tool.execute(
        &serde_json::json!({"path": file.to_string_lossy()}),
        &ctx,
    );
    assert!(result.success, "read_file 应该成功，错误: {:?}", result.error);
    assert!(result.output.contains("你好，ZuzuBunny"));
}

#[test]
fn file_read_nonexistent() {
    let (ctx, _dir) = make_ctx();
    let tool = ReadFileTool;
    let result = tool.execute(
        &serde_json::json!({"path": "/nonexistent/file.xyz"}),
        &ctx,
    );
    assert!(!result.success, "读不存在的文件应该失败");
}

#[test]
fn file_read_directory_fails() {
    let (ctx, dir) = make_ctx();
    let tool = ReadFileTool;
    let result = tool.execute(
        &serde_json::json!({"path": dir.to_string_lossy()}),
        &ctx,
    );
    assert!(!result.success, "读目录应该失败");
    assert!(result.error.unwrap().contains("目录"));
}

#[test]
fn file_write_text() {
    let (ctx, dir) = make_ctx();
    let file = dir.join("output.txt");
    let tool = WriteFileTool;
    let result = tool.execute(
        &serde_json::json!({"path": file.to_string_lossy(), "content": "Hello Zuzu!"}),
        &ctx,
    );
    assert!(result.success, "write_file 应该成功");
    assert_eq!(fs::read_to_string(&file).unwrap(), "Hello Zuzu!");
}

#[test]
fn file_write_creates_parent_dirs() {
    let (ctx, dir) = make_ctx();
    let file = dir.join("deep").join("nested").join("out.txt");
    let tool = WriteFileTool;
    let result = tool.execute(
        &serde_json::json!({"path": file.to_string_lossy(), "content": "nested"}),
        &ctx,
    );
    assert!(result.success, "应自动创建父目录");
    assert_eq!(fs::read_to_string(&file).unwrap(), "nested");
}

#[test]
fn file_list_directory() {
    let (ctx, dir) = make_ctx();
    fs::write(dir.join("a.txt"), b"a").unwrap();
    fs::write(dir.join("b.md"), b"b").unwrap();
    fs::create_dir_all(dir.join("subdir")).unwrap();

    let tool = ListFilesTool;
    let result = tool.execute(&serde_json::json!({"path": "."}), &ctx);
    assert!(result.success);
    assert!(result.output.contains("a.txt"));
    assert!(result.output.contains("b.md"));
    assert!(result.output.contains("subdir"));
    assert!(result.output.contains("[目录]"));
}

#[test]
fn file_sandbox_blocks_escape() {
    let (ctx, _dir) = make_ctx();
    let tool = ReadFileTool;
    // 尝试读取 Windows 系统目录
    let result = tool.execute(
        &serde_json::json!({"path": "C:\\Windows\\System32\\drivers\\etc\\hosts"}),
        &ctx,
    );
    assert!(!result.success, "应被沙箱拦截");
    assert!(
        result.error.as_deref().unwrap_or("").contains("逃逸"),
        "错误应提到路径逃逸，实际: {:?}",
        result.error
    );
}

// ═══════════════════════════════════════════════════════════════════
// Shell 工具测试
// ═══════════════════════════════════════════════════════════════════

#[test]
fn shell_cmd_echo() {
    let (ctx, _dir) = make_ctx();
    let tool = CmdTool;
    let result = tool.execute(
        &serde_json::json!({"command": "echo hello_from_test"}),
        &ctx,
    );
    assert!(result.success, "echo 应该成功");
    assert!(result.output.contains("hello_from_test"));
}

#[test]
fn shell_cmd_dir() {
    let (ctx, _dir) = make_ctx();
    let tool = CmdTool;
    let result = tool.execute(&serde_json::json!({"command": "dir"}), &ctx);
    assert!(result.success, "dir 命令应成功");
    assert!(result.output.contains("zuzu_out"));
}

#[test]
fn shell_cmd_blocked_command() {
    let (ctx, _dir) = make_ctx();
    let tool = CmdTool;
    // 不在白名单内的命令
    let result = tool.execute(
        &serde_json::json!({"command": "format C:"}),
        &ctx,
    );
    assert!(!result.success);
    assert!(result.error.unwrap().contains("不在白名单"));
}

#[test]
fn shell_cmd_blocked_pipe() {
    let (ctx, _dir) = make_ctx();
    let tool = CmdTool;
    // 包含 | 管道符
    let result = tool.execute(
        &serde_json::json!({"command": "dir | findstr test"}),
        &ctx,
    );
    assert!(!result.success);
    assert!(result.error.unwrap().contains("元字符"));
}

#[test]
fn shell_powershell_get_childitem() {
    let (ctx, _dir) = make_ctx();
    let tool = PowerShellTool;
    let result = tool.execute(
        &serde_json::json!({"command": "Get-ChildItem"}),
        &ctx,
    );
    assert!(result.success, "Get-ChildItem 应成功");
}

#[test]
fn shell_powershell_blocked_invoke_webrequest() {
    let (ctx, _dir) = make_ctx();
    let tool = PowerShellTool;
    let result = tool.execute(
        &serde_json::json!({"command": "Invoke-WebRequest http://evil.com"}),
        &ctx,
    );
    assert!(!result.success, "Invoke-WebRequest 不在白名单，应拒绝");
}

// ═══════════════════════════════════════════════════════════════════
// 图片分析工具测试
// ═══════════════════════════════════════════════════════════════════

#[test]
fn image_analyze_bmp() {
    let (ctx, dir) = make_ctx();
    let file = dir.join("test.bmp");
    write_bmp_fixture(&file);

    let tool = AnalyzeImageTool;
    let result = tool.execute(
        &serde_json::json!({"path": file.to_string_lossy()}),
        &ctx,
    );
    assert!(result.success);
    assert!(result.output.contains("2 × 2"));
    assert!(result.output.contains("image/bmp"));
    assert!(result.output.contains("base64"));
}

#[test]
fn image_analyze_nonexistent() {
    let (ctx, _dir) = make_ctx();
    let tool = AnalyzeImageTool;
    let result = tool.execute(
        &serde_json::json!({"path": "/no/such/image.png"}),
        &ctx,
    );
    assert!(!result.success);
}

#[test]
fn image_analyze_text_file() {
    let (ctx, dir) = make_ctx();
    let file = dir.join("not_image.txt");
    fs::write(&file, "hello world").unwrap();

    let tool = AnalyzeImageTool;
    let result = tool.execute(
        &serde_json::json!({"path": file.to_string_lossy()}),
        &ctx,
    );
    // 非图片文件也能分析（返回元数据），但会在输出里标明
    assert!(result.success);
}

// ═══════════════════════════════════════════════════════════════════
// Converter 桥接工具测试
// ═══════════════════════════════════════════════════════════════════

#[test]
fn converter_ffmpeg_video_to_gif() {
    use zuzubunny_lib::converter::{self, ConversionRequest, NoopReporter};
    use std::collections::HashMap;

    let ctx = converter_ctx();
    let (_tool_ctx, case_dir) = make_ctx();
    let input = case_dir.join("source.mp4");
    create_video_fixture(&ctx, &input);
    let output = case_dir.join("zuzu_out").join("output.gif");

    let result = converter::convert(
        &ctx,
        &ConversionRequest {
            input_path: input,
            output_path: output.clone(),
            target_format: "gif".to_string(),
            options: HashMap::new(),
        },
        &NoopReporter,
    )
    .expect("ffmpeg 应成功");

    assert_eq!(result.status_code, 0);
    assert_non_empty(&output);
}

#[test]
fn converter_magick_image_convert() {
    use zuzubunny_lib::converter::{self, ConversionRequest, NoopReporter};
    use std::collections::HashMap;

    let ctx = converter_ctx();
    let (_tool_ctx, case_dir) = make_ctx();
    let input = case_dir.join("source.bmp");
    write_bmp_fixture(&input);
    let output = case_dir.join("zuzu_out").join("converted.jpg");

    // 直接用 converter 引擎走完整路径（已验证过，更可靠）
    let result = converter::convert(
        &ctx,
        &ConversionRequest {
            input_path: input,
            output_path: output.clone(),
            target_format: "jpg".to_string(),
            options: HashMap::new(),
        },
        &NoopReporter,
    )
    .expect("magick BMP→JPG 应成功");

    assert_eq!(result.status_code, 0);
    assert_non_empty(&output);
}

#[test]
fn converter_7z_archive() {
    use zuzubunny_lib::converter::{self, ConversionRequest, NoopReporter};
    use std::collections::HashMap;

    let ctx = converter_ctx();
    let (_tool_ctx, case_dir) = make_ctx();
    let payload = case_dir.join("payload.txt");
    fs::write(&payload, b"hello zuzubunny archive test").unwrap();
    let archive = case_dir.join("zuzu_out").join("pack.zip");

    let result = converter::convert(
        &ctx,
        &ConversionRequest {
            input_path: payload,
            output_path: archive.clone(),
            target_format: "zip".to_string(),
            options: HashMap::new(),
        },
        &NoopReporter,
    )
    .expect("7z 打包应成功");

    assert_eq!(result.status_code, 0);
    assert_non_empty(&archive);
    let head = fs::read(&archive).unwrap();
    assert!(head.starts_with(b"PK"), "zip 应以 PK 开头");
}

#[test]
fn converter_unknown_tool_returns_error() {
    let (_tool_ctx, _case_dir) = make_ctx();
    let reg = ToolRegistry::new();
    // 检查未知工具返回错误
    let result = reg.execute("nonexistent_tool", &serde_json::json!({}), &_tool_ctx);
    assert!(!result.success);
    assert!(result.error.unwrap().contains("未知工具"));
}

// ═══════════════════════════════════════════════════════════════════
// ToolRegistry 综合测试
// ═══════════════════════════════════════════════════════════════════

#[test]
fn registry_has_all_builtin_tools() {
    let reg = ToolRegistry::new();
    let names = reg.names();
    assert!(names.contains(&"read_file"));
    assert!(names.contains(&"write_file"));
    assert!(names.contains(&"list_files"));
    assert!(names.contains(&"cmd"));
    assert!(names.contains(&"powershell"));
    assert!(names.contains(&"analyze_image"));
}

#[test]
fn registry_tool_descriptions_are_non_empty() {
    let reg = ToolRegistry::new();
    let desc = reg.describe_all();
    assert!(!desc.is_empty());
    assert!(desc.contains("read_file"));
    assert!(desc.contains("cmd"));
}

#[test]
fn registry_adds_converter_tools() {
    let ctx = converter_ctx();
    let mut reg = ToolRegistry::new();
    for t in create_converter_tools(&ctx) {
        reg.add(t);
    }
    let names = reg.names();
    assert!(names.contains(&"ffmpeg"));
    assert!(names.contains(&"magick"));
    assert!(names.contains(&"7z"));
    assert!(names.contains(&"pandoc"));
    assert!(names.contains(&"ebook-convert"));
    assert!(names.contains(&"soffice"));
}

// ── 测试夹具 ──────────────────────────────────────────────────────

fn write_bmp_fixture(path: &Path) {
    let mut bytes = Vec::new();
    // BMP 文件头
    bytes.extend_from_slice(b"BM");
    bytes.extend_from_slice(&70u32.to_le_bytes()); // 文件大小
    bytes.extend_from_slice(&[0, 0, 0, 0]);       // 保留
    bytes.extend_from_slice(&54u32.to_le_bytes()); // 数据偏移
    // DIB 头
    bytes.extend_from_slice(&40u32.to_le_bytes()); // 头大小
    bytes.extend_from_slice(&2i32.to_le_bytes());  // 宽 2
    bytes.extend_from_slice(&2i32.to_le_bytes());  // 高 2
    bytes.extend_from_slice(&1u16.to_le_bytes());  // 色面
    bytes.extend_from_slice(&24u16.to_le_bytes()); // 位深 24
    bytes.extend_from_slice(&0u32.to_le_bytes());  // 压缩
    bytes.extend_from_slice(&16u32.to_le_bytes()); // 图像大小
    bytes.extend_from_slice(&2835i32.to_le_bytes()); // X DPI
    bytes.extend_from_slice(&2835i32.to_le_bytes()); // Y DPI
    bytes.extend_from_slice(&0u32.to_le_bytes());  // 调色板
    bytes.extend_from_slice(&0u32.to_le_bytes());  // 重要色
    // 像素数据：红绿蓝白（倒序行）
    bytes.extend_from_slice(&[
        0x00, 0x00, 0xff, 0x00, 0xff, 0x00, 0x00, 0x00, // 底行：红, 绿
        0xff, 0x00, 0x00, 0xff, 0xff, 0xff, 0x00, 0x00, // 顶行：蓝, 白
    ]);
    fs::write(path, bytes).expect("write bmp fixture");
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
    zuzubunny_lib::converter::run_tool(ffmpeg, &args, output_path.parent())
        .expect("create video fixture");
    assert!(output_path.exists());
}
