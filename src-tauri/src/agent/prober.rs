//! 动态探针：
//! - 对音视频源文件调用 `ffprobe` 拿到格式 / 流元数据；
//! - 调用 [`crate::system::hardware`] 拿当前机器上 ffmpeg 实际能用的硬件编码器。
//!
//! 这一层只产出「事实」，不做决策。决策由 LLM 根据 [`ProbeReport`] 完成。

use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Serialize;

use crate::converter::ConverterContext;
use crate::system::hardware::{self, GpuVendor, HardwareCapabilities, VideoEncoder};

use super::AgentRequest;

const MEDIA_EXTS: &[&str] = &[
    "mp4", "mkv", "mov", "avi", "webm", "flv", "wmv", "m4v", "mpg", "mpeg", "ts", "gif", "mp3",
    "wav", "flac", "aac", "ogg", "m4a",
];

/// 单个输入文件的探测结果。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InputProbe {
    pub path: PathBuf,
    pub exists: bool,
    pub size_bytes: Option<u64>,
    pub extension: Option<String>,
    /// 如果是音视频，会塞一段精简的 ffprobe JSON（仅保留几个常用字段）。
    pub media: Option<MediaInfo>,
}

/// `ffprobe` 简化版输出（不直接透传原始结构以免 prompt 过大）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaInfo {
    pub format_name: Option<String>,
    pub duration_seconds: Option<f64>,
    pub bit_rate: Option<u64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
    pub frame_rate: Option<String>,
}

/// 当前环境下可用的硬件加速汇总。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareReport {
    pub vendors: Vec<String>,
    pub encoders: Vec<EncoderEntry>,
    pub cpu_threads: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EncoderEntry {
    pub name: String,
    pub codec: String,
    pub vendor: String,
    pub hardware: bool,
}

/// 一次 plan 调用所需的全部上下文。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbeReport {
    pub inputs: Vec<InputProbe>,
    pub hardware: HardwareReport,
    pub target_format: Option<String>,
    pub output_dir: Option<PathBuf>,
}

/// 探针执行器。持有 `ConverterContext` 以便正确解析 `ffprobe` / `ffmpeg` 路径。
pub struct Prober<'ctx> {
    ctx: &'ctx ConverterContext,
}

impl<'ctx> Prober<'ctx> {
    pub fn new(ctx: &'ctx ConverterContext) -> Self {
        Self { ctx }
    }

    pub fn probe(&self, request: &AgentRequest) -> Result<ProbeReport, ProbeError> {
        let ffprobe = self.ctx.tool_path("ffmpeg/bin/ffprobe.exe").ok();
        let ffmpeg = self.ctx.tool_path("ffmpeg/bin/ffmpeg.exe").ok();

        let inputs = request
            .attachments
            .iter()
            .map(|path| probe_input(path, ffprobe.as_deref()))
            .collect();

        let hardware = match ffmpeg.as_deref() {
            Some(ffmpeg_path) => report_hardware(&hardware::capabilities(ffmpeg_path)),
            None => HardwareReport {
                vendors: Vec::new(),
                encoders: Vec::new(),
                cpu_threads: hardware::CpuInfo::detect().logical_threads,
            },
        };

        Ok(ProbeReport {
            inputs,
            hardware,
            target_format: request.target_format.clone(),
            output_dir: request.output_dir.clone(),
        })
    }
}

fn probe_input(path: &Path, ffprobe: Option<&Path>) -> InputProbe {
    let metadata = std::fs::metadata(path).ok();
    let exists = metadata.is_some();
    let size_bytes = metadata.as_ref().map(|m| m.len());
    let extension = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase());

    let media = match (&extension, ffprobe, exists) {
        (Some(ext), Some(ffprobe_path), true) if MEDIA_EXTS.contains(&ext.as_str()) => {
            probe_media(ffprobe_path, path)
        }
        _ => None,
    };

    InputProbe {
        path: path.to_path_buf(),
        exists,
        size_bytes,
        extension,
        media,
    }
}

fn probe_media(ffprobe: &Path, input: &Path) -> Option<MediaInfo> {
    let output = Command::new(ffprobe)
        .args([
            "-v",
            "error",
            "-show_format",
            "-show_streams",
            "-of",
            "json",
        ])
        .arg(input)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).ok()?;
    let format = json.get("format");
    let streams = json.get("streams").and_then(|v| v.as_array());

    let format_name = format.and_then(|f| f.get("format_name")).and_then(|v| v.as_str()).map(str::to_string);
    let duration_seconds = format
        .and_then(|f| f.get("duration"))
        .and_then(|v| v.as_str())
        .and_then(|s| s.parse::<f64>().ok());
    let bit_rate = format
        .and_then(|f| f.get("bit_rate"))
        .and_then(|v| v.as_str())
        .and_then(|s| s.parse::<u64>().ok());

    let mut info = MediaInfo {
        format_name,
        duration_seconds,
        bit_rate,
        width: None,
        height: None,
        video_codec: None,
        audio_codec: None,
        frame_rate: None,
    };

    if let Some(arr) = streams {
        for stream in arr {
            let codec_type = stream.get("codec_type").and_then(|v| v.as_str()).unwrap_or("");
            let codec_name = stream
                .get("codec_name")
                .and_then(|v| v.as_str())
                .map(str::to_string);
            match codec_type {
                "video" if info.video_codec.is_none() => {
                    info.video_codec = codec_name;
                    info.width = stream.get("width").and_then(|v| v.as_u64()).map(|n| n as u32);
                    info.height = stream.get("height").and_then(|v| v.as_u64()).map(|n| n as u32);
                    info.frame_rate = stream
                        .get("avg_frame_rate")
                        .and_then(|v| v.as_str())
                        .map(str::to_string);
                }
                "audio" if info.audio_codec.is_none() => {
                    info.audio_codec = codec_name;
                }
                _ => {}
            }
        }
    }

    Some(info)
}

fn report_hardware(caps: &HardwareCapabilities) -> HardwareReport {
    let vendors = caps
        .available_vendors()
        .into_iter()
        .map(|v| vendor_label(v).to_string())
        .collect();
    let mut encoders: Vec<EncoderEntry> = caps
        .hardware_encoders
        .iter()
        .map(|enc| encoder_entry(*enc, true))
        .collect();
    encoders.extend(
        caps.software_encoders
            .iter()
            .map(|enc| encoder_entry(*enc, false)),
    );
    HardwareReport {
        vendors,
        encoders,
        cpu_threads: caps.cpu.logical_threads,
    }
}

fn encoder_entry(enc: VideoEncoder, hardware: bool) -> EncoderEntry {
    EncoderEntry {
        name: enc.name.to_string(),
        codec: enc.codec.as_str().to_string(),
        vendor: vendor_label(enc.vendor).to_string(),
        hardware,
    }
}

fn vendor_label(vendor: GpuVendor) -> &'static str {
    match vendor {
        GpuVendor::Nvidia => "NVIDIA",
        GpuVendor::Amd => "AMD",
        GpuVendor::Intel => "Intel",
        GpuVendor::Apple => "Apple",
        GpuVendor::Software => "Software",
    }
}

/// 探针层错误。
#[derive(Debug)]
pub enum ProbeError {
    Io(String),
}

impl std::fmt::Display for ProbeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for ProbeError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_media_extension() {
        assert!(MEDIA_EXTS.contains(&"mp4"));
        assert!(MEDIA_EXTS.contains(&"flac"));
        assert!(!MEDIA_EXTS.contains(&"docx"));
    }

    #[test]
    fn vendor_label_strings_are_stable() {
        assert_eq!(vendor_label(GpuVendor::Nvidia), "NVIDIA");
        assert_eq!(vendor_label(GpuVendor::Software), "Software");
    }
}
