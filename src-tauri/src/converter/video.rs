use std::sync::{Arc, Mutex};

use super::{
    run_tool_with_progress, ConversionCategory, ConversionError, ConversionOutput,
    ConversionRequest, ConversionResult, Converter, ConverterContext, ProgressReporter,
    ProgressUpdate,
};
use crate::system::hardware::{self, GpuVendor, HwAccel, VideoCodec, VideoEncoder};

const VIDEO_FORMATS: &[&str] = &[
    "mp4", "mkv", "mov", "avi", "webm", "flv", "wmv", "m4v", "mpg", "mpeg", "ts", "gif",
];

pub struct VideoConverter;

impl Converter for VideoConverter {
    fn id(&self) -> &'static str {
        "video"
    }

    fn category(&self) -> ConversionCategory {
        ConversionCategory::Video
    }

    fn supports(&self, input_ext: &str, output_ext: &str) -> bool {
        VIDEO_FORMATS.contains(&input_ext) && VIDEO_FORMATS.contains(&output_ext)
    }

    fn convert(
        &self,
        ctx: &ConverterContext,
        request: &ConversionRequest,
        progress: &dyn ProgressReporter,
    ) -> ConversionResult<ConversionOutput> {
        let ffmpeg = ctx.tool_path("ffmpeg/bin/ffmpeg.exe")?;
        let mut args = vec![
            "-hide_banner".to_string(),
            "-y".to_string(),
            "-i".to_string(),
            request.input_path.to_string_lossy().into_owned(),
        ];

        let selected = resolve_video_encoder(&ffmpeg, request)?;
        if let Some(encoder) = selected.as_ref() {
            args.push("-c:v".to_string());
            args.push(encoder.spec.clone());
            args.extend(encoder.extra_args.iter().cloned());
            if let Some(report) = encoder.message.as_deref() {
                progress.report(ProgressUpdate::running(None, Some(report.to_string())));
            }
        }

        if let Some(audio_codec) = request.options.get("audio_codec") {
            args.push("-c:a".to_string());
            args.push(audio_codec.clone());
        }

        args.push(request.output_path.to_string_lossy().into_owned());

        let state = Arc::new(Mutex::new(FfmpegProgress::default()));
        let stderr_state = Arc::clone(&state);

        let mut output = run_tool_with_progress(
            ffmpeg,
            &args,
            request.output_path.parent(),
            |_| {},
            move |line| {
                let mut guard = stderr_state.lock().expect("ffmpeg state poisoned");
                if let Some(update) = guard.consume_line(line) {
                    progress.report(update);
                }
            },
        )?;
        output.output_path = request.output_path.clone();
        Ok(output)
    }
}

/// 业务侧决定本次 `-c:v` 用什么。优先级（高 -> 低）：
/// 1. `video_codec` 选项：直接指定 ffmpeg encoder 名（向后兼容，跳过硬件探测）。
/// 2. `codec` + `hw_accel`：走 `system::hardware` 按厂商偏好挑一个。
/// 3. 都没传：返回 None，由 ffmpeg 根据容器自动选。
fn resolve_video_encoder(
    ffmpeg: &std::path::Path,
    request: &ConversionRequest,
) -> ConversionResult<Option<SelectedEncoder>> {
    if let Some(explicit) = request.options.get("video_codec") {
        return Ok(Some(SelectedEncoder {
            spec: explicit.clone(),
            extra_args: Vec::new(),
            message: None,
        }));
    }

    let codec = match request.options.get("codec") {
        Some(value) => VideoCodec::parse(value).ok_or_else(|| {
            ConversionError::UnsupportedFormat {
                input_format: value.clone(),
                output_format: request.target_format.clone(),
            }
        })?,
        None => return Ok(None),
    };

    let accel = match request.options.get("hw_accel") {
        Some(value) => HwAccel::parse(value).ok_or_else(|| ConversionError::UnsupportedFormat {
            input_format: value.clone(),
            output_format: request.target_format.clone(),
        })?,
        None => HwAccel::Auto,
    };

    let caps = hardware::capabilities(ffmpeg);
    let encoder = caps.select_encoder(codec, accel).ok_or_else(|| {
        ConversionError::UnsupportedFormat {
            input_format: format!("{}/{:?}", codec.as_str(), accel),
            output_format: request.target_format.clone(),
        }
    })?;

    let message = if encoder.is_hardware() {
        Some(format!(
            "硬件加速：{} ({})",
            encoder.name,
            encoder.vendor.as_str()
        ))
    } else {
        Some(format!("软件编码：{}", encoder.name))
    };

    Ok(Some(SelectedEncoder {
        spec: encoder.name.to_string(),
        extra_args: default_encoder_args(&encoder),
        message,
    }))
}

/// 针对不同硬件后端给一组保守的默认参数，避免裸 `-c:v` 在边角格式上失败。
fn default_encoder_args(encoder: &VideoEncoder) -> Vec<String> {
    match encoder.vendor {
        GpuVendor::Nvidia => vec!["-preset".into(), "p4".into()],
        GpuVendor::Amd => vec!["-quality".into(), "balanced".into()],
        GpuVendor::Intel => vec!["-preset".into(), "medium".into()],
        GpuVendor::Apple | GpuVendor::Software => Vec::new(),
    }
}

#[derive(Debug)]
struct SelectedEncoder {
    spec: String,
    extra_args: Vec<String>,
    message: Option<String>,
}

#[derive(Default)]
struct FfmpegProgress {
    duration_secs: Option<f32>,
    last_reported_percent: Option<u32>,
}

impl FfmpegProgress {
    fn consume_line(&mut self, line: &str) -> Option<ProgressUpdate> {
        if self.duration_secs.is_none() {
            if let Some(secs) = parse_duration_line(line) {
                self.duration_secs = Some(secs);
            }
        }

        let current_secs = parse_time_field(line)?;
        let Some(total) = self.duration_secs else {
            return Some(ProgressUpdate::running(
                None,
                Some(format!("已处理 {}", format_seconds(current_secs))),
            ));
        };

        if total <= 0.0 {
            return None;
        }

        let ratio = (current_secs / total).clamp(0.0, 1.0);
        let percent_bucket = (ratio * 100.0).round() as u32;
        if self
            .last_reported_percent
            .map(|prev| prev == percent_bucket)
            .unwrap_or(false)
        {
            return None;
        }
        self.last_reported_percent = Some(percent_bucket);

        Some(ProgressUpdate::running(
            Some(ratio),
            Some(format!(
                "{} / {}",
                format_seconds(current_secs),
                format_seconds(total)
            )),
        ))
    }
}

fn parse_duration_line(line: &str) -> Option<f32> {
    let trimmed = line.trim_start();
    let rest = trimmed.strip_prefix("Duration:")?.trim();
    let token = rest.split([',', ' ']).next()?;
    parse_hms(token)
}

fn parse_time_field(line: &str) -> Option<f32> {
    let idx = line.find("time=")?;
    let after = &line[idx + 5..];
    let token = after.split_whitespace().next()?;
    parse_hms(token)
}

fn parse_hms(token: &str) -> Option<f32> {
    let mut parts = token.split(':');
    let hours: f32 = parts.next()?.parse().ok()?;
    let minutes: f32 = parts.next()?.parse().ok()?;
    let seconds: f32 = parts.next()?.parse().ok()?;
    if !hours.is_finite() || !minutes.is_finite() || !seconds.is_finite() {
        return None;
    }
    Some(hours * 3600.0 + minutes * 60.0 + seconds)
}

fn format_seconds(seconds: f32) -> String {
    let total = seconds.max(0.0) as u32;
    let hours = total / 3600;
    let minutes = (total % 3600) / 60;
    let secs = total % 60;
    if hours > 0 {
        format!("{hours:02}:{minutes:02}:{secs:02}")
    } else {
        format!("{minutes:02}:{secs:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_duration_with_decimal_seconds() {
        let line = "  Duration: 00:01:23.45, start: 0.000000, bitrate: 1234 kb/s";
        assert!((parse_duration_line(line).unwrap() - 83.45).abs() < 0.01);
    }

    #[test]
    fn parses_time_field_from_progress_line() {
        let line = "frame=  234 fps= 23 q=28.0 size= 1280kB time=00:00:09.71 bitrate=1080kbits/s speed=0.948x";
        assert!((parse_time_field(line).unwrap() - 9.71).abs() < 0.01);
    }

    #[test]
    fn ignores_lines_without_time_field() {
        let mut state = FfmpegProgress {
            duration_secs: Some(60.0),
            last_reported_percent: None,
        };
        assert!(state.consume_line("input #0, mov, ...").is_none());
    }

    #[test]
    fn emits_progress_when_duration_known() {
        let mut state = FfmpegProgress {
            duration_secs: Some(100.0),
            last_reported_percent: None,
        };
        let update = state
            .consume_line("frame=1 fps=1 q=1 size=1kB time=00:00:25.00 bitrate=1")
            .expect("should emit");
        assert_eq!(update.progress, Some(0.25));
    }

    #[test]
    fn deduplicates_same_percent_bucket() {
        let mut state = FfmpegProgress {
            duration_secs: Some(100.0),
            last_reported_percent: None,
        };
        assert!(state
            .consume_line("time=00:00:50.00 bitrate=1")
            .is_some());
        assert!(state
            .consume_line("time=00:00:50.10 bitrate=1")
            .is_none());
        assert!(state
            .consume_line("time=00:00:51.00 bitrate=1")
            .is_some());
    }

    #[test]
    fn emits_indeterminate_when_duration_unknown() {
        let mut state = FfmpegProgress::default();
        let update = state
            .consume_line("time=00:00:05.00 bitrate=1")
            .expect("should emit indeterminate");
        assert!(update.progress.is_none());
    }

    fn request_with_options(pairs: &[(&str, &str)]) -> ConversionRequest {
        let mut options = std::collections::HashMap::new();
        for (k, v) in pairs {
            options.insert((*k).to_string(), (*v).to_string());
        }
        ConversionRequest {
            input_path: std::path::PathBuf::from("in.mp4"),
            output_path: std::path::PathBuf::from("out.webm"),
            target_format: "webm".to_string(),
            options,
        }
    }

    #[test]
    fn resolve_returns_none_when_no_codec_specified() {
        let path = std::path::PathBuf::from("fake-ffmpeg");
        let request = request_with_options(&[]);
        // 没有 codec/video_codec：业务层不应该尝试触发硬件探测，应直接返回 None。
        let selected = resolve_video_encoder(&path, &request).expect("ok");
        assert!(selected.is_none());
    }

    #[test]
    fn explicit_video_codec_short_circuits() {
        let path = std::path::PathBuf::from("fake-ffmpeg");
        let request = request_with_options(&[("video_codec", "mpeg4")]);
        // 直接给 video_codec 时应原样透传，不依赖硬件能力。
        let selected = resolve_video_encoder(&path, &request)
            .expect("ok")
            .expect("should select explicit codec");
        assert_eq!(selected.spec, "mpeg4");
        assert!(selected.extra_args.is_empty());
        assert!(selected.message.is_none());
    }

    #[test]
    fn unknown_codec_alias_rejected() {
        let path = std::path::PathBuf::from("fake-ffmpeg");
        let request = request_with_options(&[("codec", "xyz")]);
        let err = resolve_video_encoder(&path, &request).expect_err("应拒绝未知 codec");
        assert!(matches!(err, ConversionError::UnsupportedFormat { .. }));
    }

    #[test]
    fn unknown_hw_accel_rejected() {
        let path = std::path::PathBuf::from("fake-ffmpeg");
        let request = request_with_options(&[("codec", "h264"), ("hw_accel", "magic")]);
        let err = resolve_video_encoder(&path, &request).expect_err("应拒绝未知 hw_accel");
        assert!(matches!(err, ConversionError::UnsupportedFormat { .. }));
    }

    #[test]
    fn nvidia_default_args_use_p4_preset() {
        let encoder = VideoEncoder {
            name: "h264_nvenc",
            codec: VideoCodec::H264,
            vendor: GpuVendor::Nvidia,
        };
        assert_eq!(default_encoder_args(&encoder), vec!["-preset", "p4"]);
    }

    #[test]
    fn software_default_args_empty() {
        let encoder = VideoEncoder {
            name: "libx264",
            codec: VideoCodec::H264,
            vendor: GpuVendor::Software,
        };
        assert!(default_encoder_args(&encoder).is_empty());
    }
}
