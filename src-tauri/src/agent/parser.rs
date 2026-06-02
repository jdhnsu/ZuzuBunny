//! LLM JSON 输出解析器。
//!
//! LLM 的 JSON 输出常常带有 Markdown 围栏、trailing comma、单引号等问题。
//! 本模块对这些常见问题进行容错修复。

use super::types::{AgentAction, AgentError};

/// 从 LLM 原始输出中提取 `AgentAction`。
///
/// 容错策略（按顺序尝试）：
/// 1. 直接解析原始字符串
/// 2. 去掉 Markdown ` ```json ` / ` ``` ` 围栏后解析
/// 3. 截取第一个 `{` 到最后一个 `}` 后解析
/// 4. 修复常见 JSON 错误后解析
pub fn parse_action(raw: &str) -> Result<AgentAction, AgentError> {
    let raw = raw.trim();

    if raw.is_empty() {
        return Err(AgentError::Parse {
            message: "LLM 返回为空".to_string(),
            raw: Some(raw.to_string()),
        });
    }

    // 策略 1：直接解析
    if let Ok(action) = serde_json::from_str::<AgentAction>(raw) {
        return Ok(validate_action(action)?);
    }

    // 策略 2：去除 Markdown 围栏
    let cleaned = strip_markdown_fence(raw);
    if cleaned != raw {
        if let Ok(action) = serde_json::from_str::<AgentAction>(&cleaned) {
            return Ok(validate_action(action)?);
        }
    }

    // 策略 3：截取 JSON 对象
    if let Some(json_section) = extract_json_object(&cleaned) {
        if json_section != cleaned {
            if let Ok(action) = serde_json::from_str::<AgentAction>(&json_section) {
                return Ok(validate_action(action)?);
            }
        }

        // 策略 4：修复常见 JSON 错误
        let repaired = repair_json(&json_section);
        if let Ok(action) = serde_json::from_str::<AgentAction>(&repaired) {
            return Ok(validate_action(action)?);
        }
    }

    Err(AgentError::Parse {
        message: "无法从 LLM 输出中解析 AgentAction".to_string(),
        raw: Some(raw.to_string()),
    })
}

/// 验证 action 的必要字段。
fn validate_action(action: AgentAction) -> Result<AgentAction, AgentError> {
    if action.tool.is_empty() {
        return Err(AgentError::Parse {
            message: "tool 字段为空".to_string(),
            raw: None,
        });
    }
    Ok(action)
}

/// 去除 Markdown 代码围栏。
fn strip_markdown_fence(text: &str) -> String {
    let text = text.trim();
    // 匹配 ```json ... ``` 或 ``` ... ```
    if text.starts_with("```") {
        let after_fence = text.strip_prefix("```").unwrap_or(text);
        let after_fence = after_fence.trim_start();
        let inner = if let Some(rest) = after_fence.strip_prefix("json") {
            rest
        } else {
            after_fence
        };
        // 去掉尾部 ```
        if let Some(rest) = inner.strip_suffix("```") {
            return rest.trim().to_string();
        }
        let end = inner.rfind("```").unwrap_or(inner.len());
        return inner[..end].trim().to_string();
    }
    text.to_string()
}

/// 从文本中提取第一个 `{` 到最后一个 `}` 之间的内容。
fn extract_json_object(text: &str) -> Option<String> {
    let first_brace = text.find('{')?;
    let last_brace = text.rfind('}')?;

    if last_brace <= first_brace {
        return None;
    }

    Some(text[first_brace..=last_brace].to_string())
}

/// 修复 LLM 常见的 JSON 语法错误。
fn repair_json(json: &str) -> String {
    let mut result = json.to_string();

    // 1. 移除 trailing commas：在 `]` 或 `}` 前的逗号
    result = remove_trailing_commas(&result);

    // 2. 单引号 → 双引号（谨慎处理，避免替换字符串内容的引号）
    //    只替换键值上下文中明显的单引号
    result = fix_obvious_single_quotes(&result);

    // 3. 移除注释 `// ...`（简单处理行尾注释）
    result = remove_line_comments(&result);

    result
}

/// 移除 JSON 对象/数组中的 trailing comma。
fn remove_trailing_commas(json: &str) -> String {
    // 简单正则替换：, 后面紧跟 } 或 ]
    let mut result = json.to_string();
    // 处理 `,\n}` / `, }` / `,\r\n]` 等
    let patterns = [
        (",\n}", "\n}"),
        (",\r\n}", "\r\n}"),
        (", }", " }"),
        (",}", "}"),
        (",\n]", "\n]"),
        (",\r\n]", "\r\n]"),
        (", ]", " ]"),
        (",]", "]"),
    ];
    for (pat, rep) in &patterns {
        result = result.replace(pat, rep);
    }
    result
}

/// 修复单引号键/值（简单处理）。
fn fix_obvious_single_quotes(json: &str) -> String {
    // 简单处理：如果整个 JSON 没有双引号，则可能是全单引号模式
    if !json.contains('"') && json.contains('\'') {
        return json.replace('\'', "\"");
    }
    json.to_string()
}

/// 移除单行注释 `//`。
fn remove_line_comments(json: &str) -> String {
    let lines: Vec<&str> = json.lines().collect();
    let cleaned: Vec<String> = lines
        .iter()
        .map(|line| {
            // 简单处理：在 " 之外找到 // 并截断
            if let Some(pos) = find_comment_position(line) {
                line[..pos].to_string()
            } else {
                line.to_string()
            }
        })
        .collect();
    cleaned.join("\n")
}

/// 找到行注释 `//` 的位置（跳过字符串内容中的 //）。
fn find_comment_position(line: &str) -> Option<usize> {
    let chars: Vec<char> = line.chars().collect();
    let mut in_string = false;
    let mut string_char = '"';

    for i in 0..chars.len().saturating_sub(1) {
        if chars[i] == '"' || chars[i] == '\'' {
            if !in_string {
                in_string = true;
                string_char = chars[i];
            } else if chars[i] == string_char {
                // 检查是否是转义引号
                let escaped = i > 0 && chars[i - 1] == '\\';
                if !escaped {
                    in_string = false;
                }
            }
        }
        if !in_string && chars[i] == '/' && chars[i + 1] == '/' {
            return Some(i);
        }
    }
    None
}

/// 尝试从 LLM 输出里解析 `finish` action。
/// 
/// 如果解析出的 action.tool == "finish"，返回 summary 文本。
/// 否则返回 None（表示应继续循环）。
pub fn is_finish(action: &AgentAction) -> bool {
    action.tool == "finish"
}

/// 从 finish action 中提取总结文本。
pub fn extract_summary(action: &AgentAction) -> String {
    action
        .input
        .get("summary")
        .and_then(|v| v.as_str())
        .unwrap_or(&action.thought)
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_valid_action() {
        let raw = r#"{"thought":"测试","tool":"read_file","input":{"path":"/tmp/a.txt"}}"#;
        let action = parse_action(raw).expect("valid");
        assert_eq!(action.tool, "read_file");
    }

    #[test]
    fn parse_with_markdown_fence() {
        let raw = r#"```json
{"thought":"测试","tool":"cmd","input":{"command":"dir"}}
```"#;
        let action = parse_action(raw).expect("with fence");
        assert_eq!(action.tool, "cmd");
    }

    #[test]
    fn parse_with_surrounding_text() {
        let raw = r#"这是分析：
{"thought":"明白","tool":"finish","input":{"summary":"完成"}}
以上是结果"#;
        let action = parse_action(raw).expect("with surrounding");
        assert_eq!(action.tool, "finish");
    }

    #[test]
    fn parse_empty_returns_error() {
        let err = parse_action("").unwrap_err();
        assert!(matches!(err, AgentError::Parse { .. }));
    }

    #[test]
    fn extract_json_root_object() {
        let text = "prefix {\"a\": 1} suffix {\"b\": 2}";
        let extracted = extract_json_object(text).unwrap();
        assert_eq!(extracted, "{\"a\": 1} suffix {\"b\": 2}");
    }

    #[test]
    fn is_finish_detection() {
        let action = AgentAction {
            thought: "完成".into(),
            tool: "finish".into(),
            input: serde_json::json!({"summary": "完成了"}),
        };
        assert!(is_finish(&action));
    }

    #[test]
    fn extract_summary_from_finish() {
        let action = AgentAction {
            thought: "分析完毕".into(),
            tool: "finish".into(),
            input: serde_json::json!({"summary": "转换完成"}),
        };
        assert_eq!(extract_summary(&action), "转换完成");
    }

    #[test]
    fn strip_markdown_fence_basic() {
        assert_eq!(strip_markdown_fence("```json\n{}\n```"), "{}");
        assert_eq!(strip_markdown_fence("```\n{}\n```"), "{}");
    }

    #[test]
    fn find_comment_in_json() {
        assert_eq!(find_comment_position("{\"a\": 1 // comment"), Some(10));
        assert_eq!(find_comment_position("\"a // string\" // comment"), Some(14));
        assert_eq!(find_comment_position("no comment"), None);
    }
}
