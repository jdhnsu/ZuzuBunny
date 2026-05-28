//! ImageMagick 后端：核心图片格式转换。
//!
//! 处理 PNG/JPG/WebP/GIF/BMP/TIFF/ICO/PDF 等格式的双向转换，
//! 带 `-monitor` 进度解析。

use std::ffi::OsStr;
use std::sync::{Arc, Mutex};

use super::{
    super::{
        normalize_extension, run_tool_with_progress, ConversionCategory, ConversionOutput,
        ConversionRequest, ConversionResult, Converter, ConverterContext, ProgressReporter,
        ProgressUpdate,
    },
    MAGICK_FORMATS,
};

pub struct MagickBackend;

impl Converter for MagickBackend {
    fn id(&self) -> &'static str {
        "magick"
    }

    fn category(&self) -> ConversionCategory {
        ConversionCategory::Image
    }

    fn supports(&self, input_ext: &str, output_ext: &str) -> bool {
        MAGICK_FORMATS.contains(&input_ext) && MAGICK_FORMATS.contains(&output_ext)
    }

    fn convert(
        &self,
        ctx: &ConverterContext,
        request: &ConversionRequest,
        progress: &dyn ProgressReporter,
    ) -> ConversionResult<ConversionOutput> {
        let magick = ctx.tool_path("ImageMagick/magick.exe")?;

        let input_ext = request
            .input_path
            .extension()
            .and_then(OsStr::to_str)
            .map(normalize_extension)
            .unwrap_or_default();
        let output_ext = normalize_extension(&request.target_format);
        let input_is_pdf = input_ext == "pdf";
        let output_is_multipage = matches!(output_ext.as_str(), "pdf" | "tiff" | "tif" | "gif");

        let mut args = vec!["-monitor".to_string()];

        if input_is_pdf {
            let density = request
                .options
                .get("density")
                .cloned()
                .unwrap_or_else(|| "150".to_string());
            args.push("-density".to_string());
            args.push(density);
        }

        let input_arg = if input_is_pdf && !output_is_multipage {
            let page = request
                .options
                .get("page")
                .cloned()
                .unwrap_or_else(|| "0".to_string());
            format!("{}[{}]", request.input_path.to_string_lossy(), page)
        } else {
            request.input_path.to_string_lossy().into_owned()
        };
        args.push(input_arg);

        if let Some(resize) = request.options.get("resize") {
            args.push("-resize".to_string());
            args.push(resize.clone());
        }

        if let Some(quality) = request.options.get("quality") {
            args.push("-quality".to_string());
            args.push(quality.clone());
        }

        if input_is_pdf && !output_is_multipage {
            args.push("-flatten".to_string());
        }

        args.push(request.output_path.to_string_lossy().into_owned());

        let state = Arc::new(Mutex::new(MagickProgress::default()));
        let stderr_state = Arc::clone(&state);

        let mut output = run_tool_with_progress(
            magick,
            &args,
            request.output_path.parent(),
            |_| {},
            move |line| {
                let mut guard = stderr_state.lock().expect("magick state poisoned");
                if let Some(update) = guard.consume_line(line) {
                    progress.report(update);
                }
            },
        )?;
        output.output_path = request.output_path.clone();
        Ok(output)
    }
}

// ── 进度解析 ──

#[derive(Default)]
struct MagickProgress {
    last_reported_percent: Option<u32>,
}

impl MagickProgress {
    fn consume_line(&mut self, line: &str) -> Option<ProgressUpdate> {
        let (current, total) = parse_monitor_line(line)?;
        if total == 0 {
            return None;
        }

        let ratio = (current as f32 / total as f32).clamp(0.0, 1.0);
        let bucket = (ratio * 100.0).round() as u32;
        if self
            .last_reported_percent
            .map(|prev| prev == bucket)
            .unwrap_or(false)
        {
            return None;
        }
        self.last_reported_percent = Some(bucket);

        let stage_label = parse_stage_label(line).unwrap_or("处理中");
        Some(ProgressUpdate::running(
            Some(ratio),
            Some(format!("{stage_label} {current}/{total}")),
        ))
    }
}

fn parse_monitor_line(line: &str) -> Option<(u32, u32)> {
    let colon = line.rfind(':')?;
    let rest = line[colon + 1..].trim();
    let mut parts = rest.split_whitespace();
    let current: u32 = parts.next()?.parse().ok()?;
    let of = parts.next()?;
    if !of.eq_ignore_ascii_case("of") {
        return None;
    }
    let total_token = parts.next()?.trim_end_matches(',');
    let total: u32 = total_token.parse().ok()?;
    Some((current, total))
}

fn parse_stage_label(line: &str) -> Option<&str> {
    let colon = line.find(':')?;
    let label = line[..colon].trim();
    if label.is_empty() {
        None
    } else if let Some(bracket) = label.find('[') {
        Some(label[..bracket].trim())
    } else {
        Some(label)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_monitor_line_with_brackets() {
        let line = "load image[input.png]: 5 of 10";
        assert_eq!(parse_monitor_line(line), Some((5, 10)));
    }

    #[test]
    fn parses_monitor_line_without_brackets() {
        let line = "save image: 42 of 100";
        assert_eq!(parse_monitor_line(line), Some((42, 100)));
    }

    #[test]
    fn ignores_non_monitor_line() {
        assert!(parse_monitor_line("magick: improper image header").is_none());
    }

    #[test]
    fn emits_progress_with_ratio() {
        let mut state = MagickProgress::default();
        let update = state
            .consume_line("load image[input.png]: 25 of 100")
            .expect("should emit");
        assert_eq!(update.progress, Some(0.25));
    }

    #[test]
    fn deduplicates_same_percent_bucket() {
        let mut state = MagickProgress::default();
        assert!(state
            .consume_line("save image[out.png]: 50 of 100")
            .is_some());
        assert!(state
            .consume_line("save image[out.png]: 50 of 100")
            .is_none());
    }

    #[test]
    fn supports_pdf_as_input_and_output() {
        let conv = MagickBackend;
        assert!(conv.supports("pdf", "png"));
        assert!(conv.supports("pdf", "jpg"));
        assert!(conv.supports("png", "pdf"));
        assert!(conv.supports("pdf", "pdf"));
    }
}
