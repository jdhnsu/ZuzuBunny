//! 图片分析工具。
//!
//! 策略：
//! 1. 读取图片文件 → base64 编码
//! 2. 通过 HTTP 发送到 LLM vision API（需要 vision-capable 模型）
//! 3. 如果模型不支持 vision，回退到基本元数据（尺寸、格式、文件大小）
//!
//! 注意：实际视觉分析需要调用 LLM API，这个工具只在 Agent Loop 上下文中工作。
//! 工具本身只做文件读取和 base64 编码，实际的 vision 调用由 runtime.rs 中的循环处理。

use std::{fs, path::PathBuf, time::Instant};

use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use serde_json::Value;

use super::super::types::{ToolContext, ToolResult};
use super::Tool;

/// 文本输出截断上限。
const OUTPUT_LIMIT: usize = 4000;

pub struct AnalyzeImageTool;

impl Tool for AnalyzeImageTool {
    fn name(&self) -> &'static str {
        "analyze_image"
    }

    fn description(&self) -> &'static str {
        "分析工作区中的图片文件：读取图片内容，返回 base64 编码供视觉分析，或返回基本元数据（尺寸、格式、文件大小）"
    }

    fn input_schema(&self) -> Value {
        serde_json::json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "要分析的图片文件路径（绝对路径或相对于工作区）"
                }
            },
            "required": ["path"]
        })
    }

    fn execute(&self, input: &Value, ctx: &ToolContext) -> ToolResult {
        let path_str = match input.get("path").and_then(|v| v.as_str()) {
            Some(s) => s,
            None => return ToolResult::fail("", "缺少 path 参数", 0),
        };

        let start = Instant::now();
        let path = PathBuf::from(path_str);

        // 解析路径
        let resolved = if path.is_absolute() {
            path.clone()
        } else {
            ctx.workspace.join(&path)
        };

        if !resolved.exists() {
            return ToolResult::fail(
                format!("文件不存在：{}", resolved.display()),
                "文件不存在",
                start.elapsed().as_millis(),
            );
        }

        let metadata = match fs::metadata(&resolved) {
            Ok(m) => m,
            Err(e) => {
                return ToolResult::fail(
                    "",
                    format!("读取元数据失败：{e}"),
                    start.elapsed().as_millis(),
                )
            }
        };

        if !metadata.is_file() {
            return ToolResult::fail(
                format!("{} 不是文件", resolved.display()),
                "目标不是文件",
                start.elapsed().as_millis(),
            );
        }

        // 检查文件扩展名是否为图片
        let ext = resolved
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase());
        let is_known_image = ext.as_deref().map(is_image_ext).unwrap_or(false);

        // 读取文件内容
        let data = match fs::read(&resolved) {
            Ok(d) => d,
            Err(e) => {
                return ToolResult::fail(
                    "",
                    format!("读取文件失败：{e}"),
                    start.elapsed().as_millis(),
                )
            }
        };

        // 尝试用 image crate 获取尺寸（如果可用）
        let dimensions = detect_dimensions(&data);

        // 生成 base64
        let base64_str = BASE64.encode(&data);
        let mime = mime_type(&resolved);
        let data_uri = format!("data:{mime};base64,{base64_str}");

        // 构建输出：包含元数据和 base64 前缀（base64 太长不全部输出）
        let mut output = format!(
            "图片分析\n文件：{}\n大小：{} KB（{} 字节）\n格式：{mime}\n",
            resolved.display(),
            metadata.len() / 1024,
            metadata.len(),
        );

        if let Some((w, h)) = dimensions {
            output.push_str(&format!("尺寸：{w} × {h} 像素\n"));
        }

        if !is_known_image {
            output.push_str("⚠ 文件扩展名不是常见图片格式，可能无法正确解析。\n");
        }

        output.push_str(&format!(
            "Base64 数据长度：{} 字符\n",
            base64_str.len()
        ));

        // 在输出末尾附加完整的 data URI（供 LLM vision API 使用）
        // 但如果太大则不附加
        if data_uri.len() <= 50_000 {
            output.push_str(&format!("\n--- 图像数据 ---\n{data_uri}"));
        } else {
            output.push_str(&format!(
                "\n（图像数据过大（{} 字符），不直接包含在输出中，已编码为 base64 待分析）",
                data_uri.len()
            ));
        }

        let display = if output.len() > OUTPUT_LIMIT {
            let mut cut = OUTPUT_LIMIT;
            while cut > 0 && !output.is_char_boundary(cut) {
                cut -= 1;
            }
            format!("{}…（已截断）", &output[..cut])
        } else {
            output
        };

        ToolResult::ok(display, start.elapsed().as_millis())
    }
}

/// 检查文件扩展名是否为已知图片格式。
fn is_image_ext(ext: &str) -> bool {
    matches!(
        ext,
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "ico" | "tiff" | "tif" | "svg"
    )
}

/// 根据文件扩展名推断 MIME 类型。
fn mime_type(path: &PathBuf) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("bmp") => "image/bmp",
        Some("svg") => "image/svg+xml",
        Some("ico") => "image/x-icon",
        Some("tiff") | Some("tif") => "image/tiff",
        _ => "application/octet-stream",
    }
}

/// 尝试从图片数据中检测尺寸（PNG, JPEG, GIF, BMP, WebP 头部解析）。
fn detect_dimensions(data: &[u8]) -> Option<(u32, u32)> {
    if data.len() < 24 {
        return None;
    }

    // PNG：前 8 字节签名 + IHDR chunk
    if data.starts_with(b"\x89PNG\r\n\x1a\n") && data.len() >= 24 {
        // IHDR 在偏移 16 处：宽度(4) + 高度(4)
        let w = u32::from_be_bytes([data[16], data[17], data[18], data[19]]);
        let h = u32::from_be_bytes([data[20], data[21], data[22], data[23]]);
        return Some((w, h));
    }

    // JPEG：SOI(FF D8) + marker
    if data.starts_with(&[0xFF, 0xD8]) {
        // 扫描找到 SOF0 (FF C0) marker
        return detect_jpeg_dimensions(data);
    }

    // GIF：GIF89a 或 GIF87a
    if (data.starts_with(b"GIF89a") || data.starts_with(b"GIF87a")) && data.len() >= 10 {
        let w = u16::from_le_bytes([data[6], data[7]]) as u32;
        let h = u16::from_le_bytes([data[8], data[9]]) as u32;
        return Some((w, h));
    }

    // BMP：BM 签名
    if data.starts_with(b"BM") && data.len() >= 26 {
        let w = u32::from_le_bytes([data[18], data[19], data[20], data[21]]);
        let h = u32::from_le_bytes([data[22], data[23], data[24], data[25]]);
        return Some((w, h));
    }

    // WebP：RIFF + WEBP
    if data.starts_with(b"RIFF") && data.len() >= 30 && &data[8..12] == b"WEBP" {
        return detect_webp_dimensions(data);
    }

    None
}

/// 扫描 JPEG 找到 SOFx marker 获取尺寸。
fn detect_jpeg_dimensions(data: &[u8]) -> Option<(u32, u32)> {
    let mut pos = 2;
    while pos + 4 <= data.len() {
        // Marker: FF XX
        if data[pos] != 0xFF {
            return None;
        }
        let marker = data[pos + 1];

        // SOF0-3 markers
        if (0xC0..=0xC3).contains(&marker) && pos + 9 <= data.len() {
            let h = u16::from_be_bytes([data[pos + 5], data[pos + 6]]) as u32;
            let w = u16::from_be_bytes([data[pos + 7], data[pos + 8]]) as u32;
            return Some((w, h));
        }

        // SOS (DA), EOI (D9) → 结束
        if marker == 0xD9 || marker == 0xDA {
            return None;
        }

        // 跳过 padding (FF 00, 多位 FF)
        if marker == 0x00 {
            pos += 2;
            continue;
        }

        // 读取 segment 长度
        if pos + 4 > data.len() {
            return None;
        }
        let seg_len = u16::from_be_bytes([data[pos + 2], data[pos + 3]]) as usize;
        pos += 2 + seg_len;
        if pos > data.len() {
            return None;
        }
    }
    None
}

/// 检测 WebP 尺寸。
fn detect_webp_dimensions(data: &[u8]) -> Option<(u32, u32)> {
    // VP8 (lossy): "VP8 "
    if data.len() >= 30 && &data[12..16] == b"VP8 " {
        let w = u16::from_le_bytes([data[26], data[27]]) as u32 & 0x3FFF;
        let h = u16::from_le_bytes([data[28], data[29]]) as u32 & 0x3FFF;
        return Some((w, h));
    }
    // VP8L (lossless): "VP8L"
    if data.len() >= 25 && &data[12..16] == b"VP8L" {
        let bits = u32::from_le_bytes([data[21], data[22], data[23], data[24]]);
        let w = (bits & 0x3FFF) + 1;
        let h = ((bits >> 14) & 0x3FFF) + 1;
        return Some((w, h));
    }
    // VP8X (extended): "VP8X"
    if data.len() >= 30 && &data[12..16] == b"VP8X" {
        let w = (u32::from_le_bytes([data[24], data[25], data[26], 0]) & 0xFFFFFF) + 1;
        let h = (u32::from_le_bytes([data[27], data[28], data[29], 0]) & 0xFFFFFF) + 1;
        return Some((w, h));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_dimensions() {
        // 最小的 1x1 PNG（红色像素）
        let png = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, // signature
            0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, // IHDR len + "IHDR"
            0x00, 0x00, 0x00, 0x10, // width = 16
            0x00, 0x00, 0x00, 0x20, // height = 32
        ];
        let dims = detect_dimensions(png).unwrap();
        assert_eq!(dims, (16, 32));
    }

    #[test]
    fn gif_dimensions() {
        // GIF89a header with 100x200
        let mut gif = b"GIF89a".to_vec();
        gif.extend_from_slice(&100u16.to_le_bytes());
        gif.extend_from_slice(&200u16.to_le_bytes());
        gif.resize(20, 0);
        let dims = detect_dimensions(&gif).unwrap();
        assert_eq!(dims, (100, 200));
    }

    #[test]
    fn unknown_format_returns_none() {
        assert!(detect_dimensions(b"not an image file").is_none());
    }

    #[test]
    fn mime_type_detection() {
        assert_eq!(mime_type(&PathBuf::from("test.png")), "image/png");
        assert_eq!(mime_type(&PathBuf::from("test.jpg")), "image/jpeg");
        assert_eq!(mime_type(&PathBuf::from("test.unknown")), "application/octet-stream");
    }
}
