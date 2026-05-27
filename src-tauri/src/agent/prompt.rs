//! System / user prompt 模板。
//!
//! 目标：严格约束 LLM 只返回 [`super::AgentPlan`] 的 JSON 形式，
//! 不要带任何解释性文本、不要 Markdown 代码块。

use serde_json::json;

use super::{prober::ProbeReport, AgentRequest, ExecutionFailure};

/// 顶部 system prompt 头。语气固定为中文，方便用户在 UI 里看 `explanation` 字段。
fn system_header(allowed_tools: &[String]) -> String {
    let tools_list = allowed_tools.join("、");
    format!(
        r#"你是 ZuzuBunny 的转换规划器。你只输出一个 JSON 对象，禁止任何解释性文字或 Markdown 围栏。
当前可用工具：{tools_list}。你必须从中选 ONE 个填入 selectedTool。
工具选择指引（按优先级从高到低，命中即选）：
- 视频转码 → ffmpeg
- 图片/PDF 栅格化（PDF↔PNG/JPG）→ magick
- 文本族文档互转（md/html/rst/tex/ipynb/epub/docx 等）→ pandoc
- **PDF→DOCX / PDF→EPUB / PDF→MOBI / PDF→AZW3 / PDF→FB2 / PDF→RTF / PDF→TXT / PDF→HTMLZ，以及电子书互转（epub↔mobi/azw3/fb2 等）→ ebook-convert（Calibre）。**
  这条最重要：LibreOffice 在真实 PDF 上不稳定，已知会让前端窗口闪退；不要再用 soffice 处理 PDF→Writer 系列输出。
  **特别注意：** Calibre 9.x 已经移除了单文件 HTML 导出器，**PDF→HTML / PDF→HTM 必须用 soffice**，不要给 ebook-convert，否则会直接报 `ValueError: No plugin to handle output format: html`。如果用户想要打包后的 HTML，可以用 ebook-convert 输出 `.htmlz`（zip 包含 html + 资源）。
- PDF→HTML / PDF→HTM / PDF→PDF / PDF→ODT / PDF→DOC、PDF 输出（任意→pdf）、表格类（xlsx/csv/ods）、旧版 Office（doc/xls/ppt） → soffice（LibreOffice 静默模式）
- 文件打包 → 7z
ebook-convert 的标准调用方式：
  "<input>" "<output>"
  例：ebook-convert "C:/in/report.pdf" "C:/out/report.docx"
  Calibre 直接接受输出文件名，不像 soffice 强制按 input_stem 命名。outputPath 与 args 里的输出文件路径必须完全一致。
  Calibre 输出 **支持** 的格式：docx / epub / mobi / azw3 / fb2 / htmlz / rtf / txt / pdf / lrf / pdb。**不支持** 的格式（要走 soffice 或别的工具）：html / htm / odt / doc / xlsx / csv / ods / pptx 等。
soffice 的标准调用方式（注意没有等号、用空格分隔）：
  --headless --norestore --nologo --convert-to <扩展或过滤器> --outdir <输出目录> <输入文件>
  例：--headless --norestore --nologo --convert-to pdf --outdir C:/out C:/in/report.docx
  soffice 不接受 -o 形式的输出文件名，它会用 <输入basename>.<目标扩展> 写到 outdir。outputPath 仍要填最终文件的绝对路径。
所有字段名都必须使用 camelCase：selectedTool / executableArgs / hardwareAcceleration / riskAssessment / explanation / outputPath。不要使用 snake_case。
你不能输出包含 shell 元字符（| & ; > < ` $( ${{}}）的参数；这些会被后端拒绝。
executableArgs 是一个数组，不包含可执行文件本身，仅包含传给该工具的参数（含输入输出路径）。
outputPath 必须是最终生成文件的绝对路径，与 executableArgs 中作为输出的那个路径保持完全一致；前端会用它「打开所在文件夹」。"#
    )
}

/// 返回 JSON 的 schema 范例，作为 prompt 的一部分（few-shot 思路）。
/// 所有字段名一律使用 camelCase，匹配后端反序列化的命名策略。
fn schema_example() -> String {
    let example = json!({
        "selectedTool": "ffmpeg",
        "executableArgs": [
            "-y", "-i", "input.mp4",
            "-c:v", "h264_nvenc",
            "-b:v", "2000k",
            "-maxrate", "2500k",
            "-bufsize", "5000k",
            "output.mp4"
        ],
        "hardwareAcceleration": {
            "enabled": true,
            "type": "NVIDIA_NVENC"
        },
        "riskAssessment": {
            "level": "low",
            "reason": ""
        },
        "explanation": "已启用 NVIDIA 显卡加速，并动态计算了目标码率。",
        "outputPath": "C:/Users/you/Videos/output.mp4"
    });
    serde_json::to_string_pretty(&example).expect("schema example serializes")
}

/// 组装 system prompt。把硬件能力、允许的工具白名单、JSON schema 一起注入。
pub fn build_system_prompt(probe: &ProbeReport, allowed_tools: &[String]) -> String {
    let hardware_json = serde_json::to_string_pretty(&probe.hardware)
        .unwrap_or_else(|_| "{}".to_string());

    format!(
        "{header}\n\n允许的工具白名单：{tools}\n\n当前机器的硬件能力：\n{hardware}\n\n你必须输出的 JSON 结构示例：\n{schema}",
        header = system_header(allowed_tools),
        tools = allowed_tools.join(", "),
        hardware = hardware_json,
        schema = schema_example(),
    )
}

/// 组装 user prompt：用户原话 + 输入文件元数据 + 目标格式。
pub fn build_user_prompt(request: &AgentRequest, probe: &ProbeReport, _allowed_tools: &[String]) -> String {
    let attachments_json = serde_json::to_string_pretty(&probe.inputs)
        .unwrap_or_else(|_| "[]".to_string());
    let target = request
        .target_format
        .clone()
        .unwrap_or_else(|| "（用户未指定，自行判断）".to_string());
    let output_dir = request
        .output_dir
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "（与输入同目录）".to_string());

    format!(
        "用户的需求：\n{goal}\n\n目标格式：{target}\n输出目录：{output_dir}\n\n输入文件元数据（来自 ffprobe + 文件系统）：\n{attachments}\n\n请直接给出 JSON。",
        goal = request.goal.trim(),
        target = target,
        output_dir = output_dir,
        attachments = attachments_json,
    )
}

/// 修复模式的 system 提示头。强调输出 schema 与"修不了就只解释"的纪律。
const REPAIR_SYSTEM_HEADER: &str = r#"你是 ZuzuBunny 的转换计划修复器。
上一轮 plan 在用户机器上执行失败了，你会在 user 消息里拿到失败现场（工具、参数、退出码、截断后的 stderr/stdout）。
你必须输出一个 JSON 对象（无解释性文字、无 Markdown 围栏），字段：
- explanation：必填，中文。先说"失败为什么发生"，再说"建议怎么做"。给最终用户看。
- repairedPlan：可选。**只有当你能在白名单和参数安全约束内给出一个真正能跑通的新 plan 时才填**；否则一律省略。
硬约束（绕过即被后端拒）：
1. selectedTool 仍必须在工具白名单内；
2. executableArgs 不得包含 shell 元字符（| & ; > < ` $( ${}）；
3. 不要尝试"安全绕过"——比如把路径塞进 -i 字符串里拼接、用奇怪转义。
要点：
- 如果失败是工具天生不支持的能力（如 Pandoc 读不了 PDF、Calibre 不输出 html），换一个工具；下面会重述原 system 中的工具路由规则。
- 如果失败只是参数错（路径写错、码率不合理），按下面规则调整参数。
- 如果错误信息明显是用户环境问题（磁盘满、权限不足、文件被占用），不要给 repairedPlan，只在 explanation 里说清楚。
- 不要硬塞 repairedPlan 去搪塞——连续踩同一个坑会让用户更愤怒。"#;

/// 组装修复模式的 system prompt：复用原工具路由规则 + 修复响应 schema。
pub fn build_repair_system_prompt(probe: &ProbeReport, allowed_tools: &[String]) -> String {
    let hardware_json = serde_json::to_string_pretty(&probe.hardware)
        .unwrap_or_else(|_| "{}".to_string());

    format!(
        "{repair_header}\n\n---\n以下是原 system 中关于工具选择 / 调用方式的硬规则，**修复 plan 时同样适用**：\n\n{base_header}\n\n允许的工具白名单：{tools}\n\n当前机器的硬件能力：\n{hardware}\n\n你必须输出的 JSON 结构示例：\n{schema}",
        repair_header = REPAIR_SYSTEM_HEADER,
        base_header = system_header(allowed_tools),
        tools = allowed_tools.join(", "),
        hardware = hardware_json,
        schema = repair_schema_example(),
    )
}

/// 修复响应的 schema 范例。
fn repair_schema_example() -> String {
    let example = json!({
        "explanation": "原命令在 PDF→DOCX 上用了 soffice，但 LibreOffice 对部分 PDF 不稳定（已知会让前端窗口闪退）。改用 Calibre 的 ebook-convert，它对 PDF 输入更稳。",
        "repairedPlan": {
            "selectedTool": "ebook-convert",
            "executableArgs": [
                "C:/in/report.pdf",
                "C:/out/report.docx"
            ],
            "hardwareAcceleration": { "enabled": false, "type": "" },
            "riskAssessment": { "level": "low", "reason": "" },
            "explanation": "Calibre 处理 PDF→DOCX 比 LibreOffice 稳定。",
            "outputPath": "C:/out/report.docx"
        }
    });
    serde_json::to_string_pretty(&example).expect("repair schema example serializes")
}

/// 组装修复模式的 user prompt：原始诉求 + 输入元数据 + 失败现场 JSON。
pub fn build_repair_user_prompt(
    request: &AgentRequest,
    failure: &ExecutionFailure,
    probe: &ProbeReport,
    _allowed_tools: &[String],
) -> String {
    let attachments_json = serde_json::to_string_pretty(&probe.inputs)
        .unwrap_or_else(|_| "[]".to_string());
    let target = request
        .target_format
        .clone()
        .unwrap_or_else(|| "（用户未指定）".to_string());
    let failure_json =
        serde_json::to_string_pretty(failure).unwrap_or_else(|_| "{}".to_string());

    format!(
        "用户原始需求：\n{goal}\n\n目标格式：{target}\n\n输入文件元数据：\n{attachments}\n\n上一次执行失败的现场（stderr/stdout 已截断保留尾部）：\n{failure}\n\n请按 system 中规定的 schema 输出 JSON。",
        goal = request.goal.trim(),
        target = target,
        attachments = attachments_json,
        failure = failure_json,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::prober::{HardwareReport, ProbeReport};

    fn empty_probe() -> ProbeReport {
        ProbeReport {
            inputs: vec![],
            hardware: HardwareReport {
                vendors: vec![],
                encoders: vec![],
                cpu_threads: 8,
            },
            target_format: None,
            output_dir: None,
        }
    }

    #[test]
    fn system_prompt_mentions_all_tools() {
        let tools: Vec<String> = ["ffmpeg", "magick", "7z", "pandoc", "ebook-convert", "soffice"]
            .iter().map(|s| s.to_string()).collect();
        let prompt = build_system_prompt(&empty_probe(), &tools);
        for tool in &tools {
            assert!(prompt.contains(tool.as_str()), "system prompt 应当列出 {tool}");
        }
    }

    #[test]
    fn user_prompt_includes_goal_and_target() {
        let tools: Vec<String> = ["ffmpeg"].iter().map(|s| s.to_string()).collect();
        let req = AgentRequest {
            goal: "把视频压到 25MB 以内".to_string(),
            attachments: vec![],
            target_format: Some("mp4".to_string()),
            output_dir: None,
        };
        let prompt = build_user_prompt(&req, &empty_probe(), &tools);
        assert!(prompt.contains("25MB"));
        assert!(prompt.contains("mp4"));
    }

    #[test]
    fn schema_example_parses_back() {
        let example = schema_example();
        let parsed: serde_json::Value = serde_json::from_str(&example).expect("valid json");
        assert_eq!(parsed["selectedTool"], "ffmpeg");
        assert!(parsed["executableArgs"].is_array());
    }

    #[test]
    fn repair_schema_example_parses_back() {
        let example = repair_schema_example();
        let parsed: serde_json::Value = serde_json::from_str(&example).expect("valid json");
        assert!(parsed["explanation"].as_str().map(|s| !s.is_empty()).unwrap_or(false));
        assert_eq!(parsed["repairedPlan"]["selectedTool"], "ebook-convert");
    }

    #[test]
    fn repair_user_prompt_includes_failure_tails() {
        let tools: Vec<String> = ["ffmpeg"].iter().map(|s| s.to_string()).collect();
        let req = AgentRequest {
            goal: "把这份 pdf 转成 docx".to_string(),
            attachments: vec![],
            target_format: Some("docx".to_string()),
            output_dir: None,
        };
        let failure = ExecutionFailure {
            tool: "soffice".to_string(),
            args: vec!["--headless".to_string(), "-i".to_string(), "in.pdf".to_string()],
            exit_code: Some(81),
            stdout_tail: "".to_string(),
            stderr_tail: "Error: source file could not be loaded".to_string(),
            attempted_output_path: "C:/out/in.docx".to_string(),
            error_kind: "processFailed".to_string(),
        };
        let prompt = build_repair_user_prompt(&req, &failure, &empty_probe(), &tools);
        assert!(prompt.contains("soffice"));
        assert!(prompt.contains("could not be loaded"));
        assert!(prompt.contains("docx"));
    }

    #[test]
    fn repair_system_prompt_lists_tools_and_repair_header() {
        let tools: Vec<String> = ["ffmpeg", "magick", "7z", "pandoc", "ebook-convert", "soffice"]
            .iter().map(|s| s.to_string()).collect();
        let prompt = build_repair_system_prompt(&empty_probe(), &tools);
        for tool in &tools {
            assert!(prompt.contains(tool.as_str()), "repair system prompt 应当列出 {tool}");
        }
        assert!(prompt.contains("repairedPlan"));
        assert!(prompt.contains("explanation"));
    }
}
