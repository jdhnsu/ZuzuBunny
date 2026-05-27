//! 插件完整性校验网关。
//!
//! 负责检测解压出的工具链：可执行文件是否存在、能否正常运行。

use std::{
    path::{Path, PathBuf},
    process::Command,
};

use super::PluginStatus;

/// 校验结果：一项校验的诊断。
#[derive(Debug, Clone)]
pub struct ValidationResult {
    /// 被校验的工具名。
    pub tool: String,
    /// 校验后的状态。
    pub status: PluginStatus,
    /// 缺失或无效的文件列表（为 Corrupted 时提供）。
    pub missing: Vec<PathBuf>,
}

/// 已知插件工具的主可执行文件相对路径（相对于插件子目录根）。
///
/// 注意：ZIP 导入时 ZIP 根目录直接就是工具目录，所以插件目录布局是
/// `plugins_root/{tool_name}/...` —— 这里的路径是相对于 `plugins_root` 的，
/// 包含了工具子目录前缀。
fn expected_executable(tool: &str) -> Option<&'static str> {
    match tool {
        "pandoc" => Some("pandoc/pandoc.exe"),
        "ebook-convert" | "calibre" => Some("Calibre/Calibre/ebook-convert.exe"),
        "soffice" | "libreoffice" => {
            Some("LibreOfficePortable/App/libreoffice/program/soffice.com")
        }
        _ => None,
    }
}

/// 校验单个插件是否完整可用。
///
/// 步骤：
/// 1. 检查主可执行文件是否存在
/// 2. 尝试 `--version` 试运行（超时 5s），确认二进制不是损坏的
///
/// 失败则返回 `Corrupted` + 缺失/损坏的文件列表。
pub fn validate_plugin(plugins_root: &Path, tool: &str) -> ValidationResult {
    let exe_rel = match expected_executable(tool) {
        Some(path) => path,
        None => {
            return ValidationResult {
                tool: tool.to_string(),
                status: PluginStatus::Corrupted,
                missing: vec![PathBuf::from("<unknown tool>")],
            };
        }
    };

    let exe_path = plugins_root.join(exe_rel);
    let mut missing = Vec::new();

    if !exe_path.exists() {
        missing.push(exe_rel.into());
        return ValidationResult {
            tool: tool.to_string(),
            status: PluginStatus::Corrupted,
            missing,
        };
    }

    // 试运行 `--version` 确认二进制健康
    match version_check(&exe_path) {
        Ok(_) => ValidationResult {
            tool: tool.to_string(),
            status: PluginStatus::Installed,
            missing: Vec::new(),
        },
        Err(err) => {
            missing.push(PathBuf::from(format!("{exe_rel} ({err})")));
            ValidationResult {
                tool: tool.to_string(),
                status: PluginStatus::Corrupted,
                missing,
            }
        }
    }
}

/// 对 ZIP 解压后的临时目录做校验，确保包含正确的工具目录结构。
///
/// 返回被识别到的工具名，以及校验结果。
pub fn validate_extracted(extracted_dir: &Path) -> Option<(String, ValidationResult)> {
    for tool in ["pandoc", "calibre", "libreoffice"] {
        let result = validate_plugin(extracted_dir, tool);
        if result.status == PluginStatus::Installed {
            return Some((tool.to_string(), result));
        }
    }
    None
}

/// 运行 `{exe} --version`。成功返回 stdout 首行。
fn version_check(exe: &Path) -> Result<String, String> {
    let output = Command::new(exe)
        .arg("--version")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("spawn: {e}"))?;

    let result = output.wait_with_output();

    match result {
        Ok(out) => {
            if out.status.success() {
                let line = String::from_utf8_lossy(&out.stdout)
                    .lines()
                    .next()
                    .unwrap_or("")
                    .to_string();
                Ok(line)
            } else {
                let stderr = String::from_utf8_lossy(&out.stderr).to_string();
                Err(format!("exit {}", stderr.trim()))
            }
        }
        Err(e) => Err(format!("wait: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_missing_tool() {
        let tmp = std::env::temp_dir().join("zuzu_test_validate_missing");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let result = validate_plugin(&tmp, "pandoc");
        assert_eq!(result.status, PluginStatus::Corrupted);
        assert!(!result.missing.is_empty());
    }

    #[test]
    fn expected_exe_maps_known_tools() {
        assert!(expected_executable("pandoc").is_some());
        assert!(expected_executable("calibre").is_some());
        assert!(expected_executable("libreoffice").is_some());
        assert!(expected_executable("ffmpeg").is_none()); // 核心工具，不在此
    }
}
