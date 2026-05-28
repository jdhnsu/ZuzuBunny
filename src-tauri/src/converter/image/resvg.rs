//! Resvg 后端：SVG → 栅格图像转换。
//!
//! 使用 resvg 将 SVG 渲染为 PNG/JPG/WebP/BMP/TIFF/GIF 等栅格格式。
//! Resvg 是纯 SVG 渲染器，速度最快，质量最高。

use super::{
    super::{
        normalize_extension, run_tool_with_progress, ConversionCategory, ConversionOutput,
        ConversionRequest, ConversionResult, Converter, ConverterContext, ProgressReporter,
        ProgressUpdate,
    },
    RESVG_INPUT_FORMATS, RESVG_OUTPUT_FORMATS,
};

pub struct ResvgBackend;

impl Converter for ResvgBackend {
    fn id(&self) -> &'static str {
        "resvg"
    }

    fn category(&self) -> ConversionCategory {
        ConversionCategory::Image
    }

    fn supports(&self, input_ext: &str, output_ext: &str) -> bool {
        RESVG_INPUT_FORMATS.contains(&input_ext) && RESVG_OUTPUT_FORMATS.contains(&output_ext)
    }

    fn convert(
        &self,
        ctx: &ConverterContext,
        request: &ConversionRequest,
        progress: &dyn ProgressReporter,
    ) -> ConversionResult<ConversionOutput> {
        let resvg = ctx.tool_path("resvg/resvg.exe")?;

        let args: Vec<String> = vec![
            request.input_path.to_string_lossy().into_owned(),
            request.output_path.to_string_lossy().into_owned(),
        ];

        let output_ext = normalize_extension(&request.target_format);
        progress.report(ProgressUpdate::running(
            None,
            Some(format!("Resvg 渲染中 (SVG→{})", output_ext)),
        ));

        let mut output = run_tool_with_progress(
            resvg,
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
    fn supports_svg_to_raster() {
        let conv = ResvgBackend;
        assert!(conv.supports("svg", "png"));
        assert!(conv.supports("svg", "jpg"));
        assert!(conv.supports("svg", "webp"));
        assert!(conv.supports("svg", "bmp"));
        assert!(conv.supports("svg", "tiff"));
        assert!(conv.supports("svg", "gif"));
    }

    #[test]
    fn rejects_non_svg_input() {
        let conv = ResvgBackend;
        assert!(!conv.supports("png", "png"));
        assert!(!conv.supports("eps", "png"));
        assert!(!conv.supports("svg", "pdf"));
    }
}
