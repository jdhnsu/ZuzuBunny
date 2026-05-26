use std::{
    fs,
    sync::{Arc, Mutex},
};

use super::{
    run_tool_with_progress, ConversionCategory, ConversionError, ConversionOutput,
    ConversionRequest, ConversionResult, Converter, ConverterContext, ProgressReporter,
    ProgressUpdate,
};

const ARCHIVE_FORMATS: &[&str] = &["zip", "7z", "tar"];

pub struct ArchiveConverter;

impl Converter for ArchiveConverter {
    fn id(&self) -> &'static str {
        "archive"
    }

    fn category(&self) -> ConversionCategory {
        ConversionCategory::Archive
    }

    fn supports(&self, _input_ext: &str, output_ext: &str) -> bool {
        ARCHIVE_FORMATS.contains(&output_ext)
    }

    fn convert(
        &self,
        ctx: &ConverterContext,
        request: &ConversionRequest,
        progress: &dyn ProgressReporter,
    ) -> ConversionResult<ConversionOutput> {
        let seven_zip = ctx.tool_path("7zip/7za.exe")?;
        let archive_type = match request.target_format.trim().to_ascii_lowercase().as_str() {
            "zip" => "zip",
            "7z" => "7z",
            "tar" => "tar",
            other => {
                return Err(ConversionError::UnsupportedFormat {
                    input_format: request
                        .input_path
                        .extension()
                        .and_then(|s| s.to_str())
                        .unwrap_or("")
                        .to_string(),
                    output_format: other.to_string(),
                });
            }
        };

        if request.output_path.exists() {
            fs::remove_file(&request.output_path).map_err(|err| ConversionError::Io {
                message: format!(
                    "failed to remove existing archive {}: {err}",
                    request.output_path.display()
                ),
            })?;
        }

        let args = vec![
            "a".to_string(),
            format!("-t{archive_type}"),
            "-bsp1".to_string(),
            "-bso0".to_string(),
            "-y".to_string(),
            request.output_path.to_string_lossy().into_owned(),
            request.input_path.to_string_lossy().into_owned(),
        ];

        let state = Arc::new(Mutex::new(SevenZipProgress::default()));
        let stderr_state = Arc::clone(&state);

        let mut output = run_tool_with_progress(
            seven_zip,
            &args,
            request.output_path.parent(),
            |_| {},
            move |line| {
                let mut guard = stderr_state.lock().expect("7zip state poisoned");
                if let Some(update) = guard.consume_line(line) {
                    progress.report(update);
                }
            },
        )?;
        output.output_path = request.output_path.clone();
        Ok(output)
    }
}

#[derive(Default)]
struct SevenZipProgress {
    last_reported_percent: Option<u32>,
}

impl SevenZipProgress {
    fn consume_line(&mut self, line: &str) -> Option<ProgressUpdate> {
        let percent = parse_percent(line)?;
        if self
            .last_reported_percent
            .map(|prev| prev == percent)
            .unwrap_or(false)
        {
            return None;
        }
        self.last_reported_percent = Some(percent);

        let ratio = (percent as f32 / 100.0).clamp(0.0, 1.0);
        Some(ProgressUpdate::running(
            Some(ratio),
            Some(format!("压缩中 {percent}%")),
        ))
    }
}

fn parse_percent(line: &str) -> Option<u32> {
    let trimmed = line.trim();
    let bytes = trimmed.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if i < bytes.len() && bytes[i] == b'%' {
                return trimmed[start..i].parse().ok();
            }
            continue;
        }
        i += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_leading_percent() {
        assert_eq!(parse_percent(" 42% file.bin"), Some(42));
    }

    #[test]
    fn parses_zero_percent() {
        assert_eq!(parse_percent("  0%"), Some(0));
    }

    #[test]
    fn parses_three_digit_percent() {
        assert_eq!(parse_percent("100% done"), Some(100));
    }

    #[test]
    fn ignores_non_percent_lines() {
        assert!(parse_percent("Scanning the drive:").is_none());
    }

    #[test]
    fn emits_progress_once_per_bucket() {
        let mut state = SevenZipProgress::default();
        assert!(state.consume_line(" 25%").is_some());
        assert!(state.consume_line(" 25% file.bin").is_none());
        assert!(state.consume_line(" 26%").is_some());
    }
}
