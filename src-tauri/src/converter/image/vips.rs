//! Vips 后端：扩展格式图片转换。
//!
//! 使用 libvips 处理 EPS/PSD/HEIC/AVIF 等 ImageMagick 便携版缺少委托的格式，
//! 也处理 SVG→SVG 同格式直传。

use std::ffi::OsStr;

use super::{
    super::{
        normalize_extension, run_tool_with_progress, ConversionCategory, ConversionOutput,
        ConversionRequest, ConversionResult, Converter, ConverterContext, ProgressReporter,
        ProgressUpdate,
    },
    VIPS_INPUT_FORMATS, VIPS_OUTPUT_FORMATS,
};

pub struct VipsBackend;

impl Converter for VipsBackend {
    fn id(&self) -> &'static str {
        "vips"
    }

    fn category(&self) -> ConversionCategory {
        ConversionCategory::Image
    }

    fn supports(&self, input_ext: &str, output_ext: &str) -> bool {
        VIPS_INPUT_FORMATS.contains(&input_ext) && VIPS_OUTPUT_FORMATS.contains(&output_ext)
    }

    fn convert(
        &self,
        ctx: &ConverterContext,
        request: &ConversionRequest,
        progress: &dyn ProgressReporter,
    ) -> ConversionResult<ConversionOutput> {
        let vips = ctx.tool_path("vips/bin/vips.exe")?;

        let output_ext = normalize_extension(&request.target_format);

        // vips copy 自动根据扩展名选择编解码器
        let mut args: Vec<String> = vec!["copy".to_string()];
        args.push(request.input_path.to_string_lossy().into_owned());
        args.push(format!(
            "{}[Q={}]",
            request.output_path.to_string_lossy(),
            request
                .options
                .get("quality")
                .and_then(|q| q.parse::<u32>().ok())
                .unwrap_or(85)
        ));

        progress.report(ProgressUpdate::running(
            None,
            Some(format!("Vips 处理中 ({}→{})", request.input_path.extension().and_then(OsStr::to_str).unwrap_or("?"), output_ext)),
        ));

        let mut output = run_tool_with_progress(
            vips,
            &args,
            request.output_path.parent(),
            |_| {},
            |_| {},
        )?;
        output.output_path = request.output_path.clone();
        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supports_eps() {
        let conv = VipsBackend;
        assert!(conv.supports("eps", "png"));
        assert!(conv.supports("eps", "eps"));
    }

    #[test]
    fn supports_psd() {
        let conv = VipsBackend;
        assert!(conv.supports("psd", "jpg"));
        assert!(conv.supports("psd", "png"));
    }

    #[test]
    fn supports_heic() {
        let conv = VipsBackend;
        assert!(conv.supports("heic", "jpg"));
        assert!(conv.supports("heic", "png"));
    }

    #[test]
    fn supports_avif() {
        let conv = VipsBackend;
        assert!(conv.supports("avif", "png"));
        assert!(conv.supports("avif", "jpg"));
    }

    #[test]
    fn supports_svg() {
        let conv = VipsBackend;
        assert!(conv.supports("svg", "svg"));
        assert!(conv.supports("svg", "png"));
    }

    #[test]
    fn rejects_unsupported() {
        let conv = VipsBackend;
        assert!(!conv.supports("mp4", "png"));
        assert!(!conv.supports("docx", "jpg"));
    }
}
