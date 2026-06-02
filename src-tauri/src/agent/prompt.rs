//! System / user prompt 模板（Agent Loop 版本）。
//!
//! 包含详细的工具选择路由规则，继承自旧版 prompt 的高准确率策略。

use super::context::{build_context, build_repair_hint, build_user_context};
use super::types::{AgentSession, FileType};
use super::tools::ToolRegistry;

/// System Prompt 的后半部分 —— 硬规则 + 工具路由表 + JSON 约束。
/// （角色声明和上下文由 build_system_prompt 在前面注入）
fn system_header(registry: &ToolRegistry, primary_type: Option<&FileType>) -> String {
    let tool_descriptions = registry.describe_filtered(primary_type);
    format!(
        r#"【硬规则 —— 违反即被后端拒绝】
1. 每次只输出一个 JSON 对象：{{"thought": "...", "tool": "...", "input": {{...}}}}。
2. 禁止输出任何解释性文字、Markdown 围栏、代码块。**只输出纯 JSON。**
3. 所有文件路径必须使用**绝对路径**（如 C:\Users\...\file.png）。
4. 命令**不得**包含 shell 元字符：| & ; > < ` $() ${{}}。命中即被后端拒绝。
5. 工具执行失败时，在下一轮分析 error 字段，换一种方式重试。
6. 当任务完成或无法继续时，使用 tool: "finish"，input.summary 包含中文总结。
7. finish 的 summary 必须涵盖：做了什么操作、为什么失败（如有）、如何修复。

【工具选择路由 —— 按优先级从高到低，命中即选】
- 视频转码 / 音视频处理 → ffmpeg
- 图片互转（PNG/JPG/WebP/GIF/BMP/TIFF/ICO/PDF栅格化）→ magick
- 文件打包（压缩为 zip/7z/tar）→ 7z
- 文本族文档互转（md/html/rst/tex/ipynb/epub/docx 等）→ pandoc
- **PDF→DOCX / PDF→EPUB / PDF→MOBI / PDF→AZW3 / PDF→FB2 / PDF→RTF / PDF→TXT / PDF→HTMLZ**
  以及电子书互转（epub↔mobi/azw3/fb2 等）→ **ebook-convert（Calibre）**
  ⚠ 这一条最重要：LibreOffice 处理 PDF 输入不稳定（已知会让窗口闪退），
  绝不要用 soffice 处理 PDF→Writer 系列输出！
  ⚠ Calibre 9.x 移除了单文件 HTML 导出器 → PDF→HTML / PDF→HTM 必须用 soffice！
- PDF→HTML / PDF→HTM / PDF→PDF / PDF→ODT / PDF→DOC、
  PDF 输出（任意→pdf）、表格类（xlsx/csv/ods）、旧版 Office（doc/xls/ppt）
  → soffice（LibreOffice 静默模式）
- 列出文件 / 读文件内容 / 查看目录 → read_file / list_files
- 写文件 / 创建脚本 → write_file
- 执行 Windows 命令（echo/dir/copy/move/type/find/mkdir 等）→ cmd
- 复杂对象操作、JSON/CSV 处理 → powershell
- 图片内容分析（查看图片尺寸/格式/内容）→ analyze_image

【工具调用规范】
ffmpeg：args 数组不包含 ffmpeg 本身，如 ["-y","-i","C:/in.mp4","-c:v","libx264","C:/out.mp4"]
magick：args 如 ["C:/in.png","C:/out.webp"] 即可（v7 自动识别格式）
7z：args 如 ["a","-tzip","C:/out.zip","C:/in.txt"]（a=压缩，第一个位置参数是输出）
pandoc：args 如 ["C:/in.md","-o","C:/out.html"]
ebook-convert：args 如 ["C:/in.pdf","C:/out.docx"]（输入 输出 两个位置参数，Calibre 自动推断）
soffice：args 如 ["--headless","--norestore","--nologo","--convert-to","pdf","--outdir","C:/out","C:/in.docx"]
  ⚠ soffice 不接受 -o 形式的输出文件名，用 input_stem.target_ext 写到 outdir
- **所有转换输出文件必须保存到 zuzu_out/ 子目录下**，格式：<zuzu_out>/<输入文件basename>.<目标扩展名>
cmd：input.command 字符串，如 "dir"、"echo hello"、"copy a.txt b.txt"
powershell：input.command 字符串，如 "Get-ChildItem"、"Get-Content file.txt"

【可用工具列表】
{tool_descriptions}

【finish 格式】
{{"thought":"任务完成","tool":"finish","input":{{"summary":"完整中文总结，说明做了什么、为什么失败（如有）、修复建议"}}}}
"#
    )
}

/// 组装 system prompt。上下文放在规则之前，确保 LLM 优先看到关键数据。
pub fn build_system_prompt(session: &AgentSession, registry: &ToolRegistry) -> String {
    let ctx = build_context(session);
    let context_text = build_user_context(&ctx);

    // 推断主文件类型，用于工具 schema 按需展开
    let primary_type = session
        .attached_files
        .iter()
        .find(|f| matches!(f.source, super::types::FileSource::UserUpload))
        .map(|f| &f.file_type);

    let header = system_header(registry, primary_type);

    let must_use = "⚠ 以上路径和文件名是你必须使用的真实数据。\n";
    let outputs_rule = if !session.attached_files.is_empty() {
        format!("⚠ 所有转换输出文件必须保存到：{}\n", ctx.outputs_dir)
    } else {
        String::new()
    };

    format!(
        "你是 ZuzuBunny 的 AI 转换规划器，运行在用户的 Windows 桌面上。\n\n\
         【当前会话上下文 —— 请仔细阅读，这是你唯一的真实数据来源】\n\n\
         {context_text}\n\n\
         {must_use}{outputs_rule}\n\
         {header}"
    )
}

/// 组装 user prompt（每轮用户输入时调用）。
pub fn build_user_prompt(
    session: &AgentSession,
    user_message: &str,
    _registry: &ToolRegistry,
) -> String {
    let ctx = build_context(session);
    let repair_hint = build_repair_hint(&ctx);

    let mut parts = Vec::new();
    if let Some(hint) = repair_hint {
        parts.push(hint);
    }
    parts.push(format!("【用户任务】\n{user_message}"));
    parts.push(build_user_context(&ctx));
    parts.push("请直接输出 JSON，不要带任何 markdown 标记。".to_string());
    parts.join("\n\n")
}

/// 组装首次 system prompt（Session 初始化时）。
pub fn build_initial_system_prompt(session: &AgentSession, registry: &ToolRegistry) -> String {
    build_system_prompt(session, registry)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::tools::ToolRegistry;
    use crate::agent::types::AgentSession;
    use std::path::PathBuf;

    fn make_session() -> AgentSession {
        AgentSession::new("test-1".into(), PathBuf::from("/tmp/ws"))
    }

    #[test]
    fn system_prompt_includes_routing_rules() {
        let reg = ToolRegistry::new();
        let session = make_session();
        let prompt = build_system_prompt(&session, &reg);
        assert!(prompt.contains("read_file"));
        assert!(prompt.contains("ffmpeg"));
        assert!(prompt.contains("Calibre"));
        assert!(prompt.contains("soffice"));
        assert!(prompt.contains("finish"));
        assert!(prompt.contains("硬规则"));
    }

    #[test]
    fn system_prompt_calibre_rule() {
        let reg = ToolRegistry::new();
        let session = make_session();
        let prompt = build_system_prompt(&session, &reg);
        // 关键规则：PDF→DOCX 走 Calibre 不走 LibreOffice
        assert!(prompt.contains("绝不要用 soffice"));
        assert!(prompt.contains("PDF→DOCX"));
        assert!(prompt.contains("ebook-convert"));
    }

    #[test]
    fn user_prompt_includes_task() {
        let reg = ToolRegistry::new();
        let session = make_session();
        let prompt = build_user_prompt(&session, "把 PNG 转成 WebP", &reg);
        assert!(prompt.contains("PNG"));
        assert!(prompt.contains("WebP"));
    }
}
