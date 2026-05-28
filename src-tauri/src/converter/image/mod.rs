//! 图像转换模块：薄路由层 + 共享格式常量。
//!
//! 三个后端各自实现 `Converter` trait，由 `ImageConverter` 根据输入/输出
//! 扩展名选择后端并委托执行。

pub mod magick;
pub mod resvg;
pub mod vips;

use std::ffi::OsStr;

use super::{
    normalize_extension, ConversionCategory, ConversionError, ConversionOutput,
    ConversionRequest, ConversionResult, Converter, ConverterContext, ProgressReporter,
};

// ── 共享格式常量 ──

pub const MAGICK_FORMATS: &[&str] = &[
    "png", "jpg", "jpeg", "webp", "gif", "bmp", "tiff", "tif", "ico", "pdf", "svg",
];

pub const VIPS_INPUT_FORMATS: &[&str] = &["svg", "eps", "psd", "heic", "avif"];

pub const VIPS_OUTPUT_FORMATS: &[&str] = &[
    "svg", "eps", "psd", "heic", "avif", "png", "jpg", "jpeg", "webp", "gif", "bmp", "tiff", "tif",
];

pub const RESVG_INPUT_FORMATS: &[&str] = &["svg"];

pub const RESVG_OUTPUT_FORMATS: &[&str] = &["png", "jpg", "jpeg", "webp", "bmp", "tiff", "tif", "gif"];

// ── 后端选择 ──

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Backend {
    Magick,
    Vips,
    Resvg,
}

/// 选择后端。按优先级排序：
///
/// 1. **Resvg**：SVG 输入 + 栅格输出 → 最快、质量最高的 SVG 渲染。
/// 2. **Vips**：EPS/PSD/HEIC/AVIF 及 SVG→SVG 同格式等 ImageMagick 缺少委托的对子。
/// 3. **ImageMagick** 兜底：PNG/JPG/WebP/GIF/BMP/TIFF/ICO/PDF 等核心格式。
fn pick_backend(input_ext: &str, output_ext: &str) -> Option<Backend> {
    // 1) Resvg 优先：SVG → 栅格
    if RESVG_INPUT_FORMATS.contains(&input_ext) && RESVG_OUTPUT_FORMATS.contains(&output_ext) {
        return Some(Backend::Resvg);
    }

    // 2) Vips 次优：处理 ImageMagick 缺少委托的输入格式
    if VIPS_INPUT_FORMATS.contains(&input_ext) && VIPS_OUTPUT_FORMATS.contains(&output_ext) {
        return Some(Backend::Vips);
    }

    // 3) ImageMagick 兜底
    if MAGICK_FORMATS.contains(&input_ext) && MAGICK_FORMATS.contains(&output_ext) {
        return Some(Backend::Magick);
    }

    None
}

// ── 薄路由 Converter ──

pub struct ImageConverter;

impl Converter for ImageConverter {
    fn id(&self) -> &'static str {
        "image"
    }

    fn category(&self) -> ConversionCategory {
        ConversionCategory::Image
    }

    fn supports(&self, input_ext: &str, output_ext: &str) -> bool {
        pick_backend(input_ext, output_ext).is_some()
    }

    fn convert(
        &self,
        ctx: &ConverterContext,
        request: &ConversionRequest,
        progress: &dyn ProgressReporter,
    ) -> ConversionResult<ConversionOutput> {
        let input_ext = request
            .input_path
            .extension()
            .and_then(OsStr::to_str)
            .map(normalize_extension)
            .unwrap_or_default();
        let output_ext = normalize_extension(&request.target_format);

        match pick_backend(&input_ext, &output_ext) {
            Some(Backend::Resvg) => resvg::ResvgBackend.convert(ctx, request, progress),
            Some(Backend::Vips) => vips::VipsBackend.convert(ctx, request, progress),
            Some(Backend::Magick) => magick::MagickBackend.convert(ctx, request, progress),
            None => Err(ConversionError::UnsupportedFormat {
                input_format: input_ext,
                output_format: output_ext,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── 路由测试 ──

    #[test]
    fn svg_to_raster_routes_to_resvg() {
        assert_eq!(pick_backend("svg", "png"), Some(Backend::Resvg));
        assert_eq!(pick_backend("svg", "jpg"), Some(Backend::Resvg));
        assert_eq!(pick_backend("svg", "webp"), Some(Backend::Resvg));
    }

    #[test]
    fn svg_to_svg_routes_to_vips() {
        assert_eq!(pick_backend("svg", "svg"), Some(Backend::Vips));
    }

    #[test]
    fn eps_routes_to_vips() {
        assert_eq!(pick_backend("eps", "png"), Some(Backend::Vips));
        assert_eq!(pick_backend("eps", "svg"), Some(Backend::Vips));
    }

    #[test]
    fn psd_routes_to_vips() {
        assert_eq!(pick_backend("psd", "png"), Some(Backend::Vips));
        assert_eq!(pick_backend("psd", "jpg"), Some(Backend::Vips));
    }

    #[test]
    fn heic_routes_to_vips() {
        assert_eq!(pick_backend("heic", "jpg"), Some(Backend::Vips));
    }

    #[test]
    fn avif_routes_to_vips() {
        assert_eq!(pick_backend("avif", "png"), Some(Backend::Vips));
    }

    #[test]
    fn core_formats_route_to_magick() {
        assert_eq!(pick_backend("png", "jpg"), Some(Backend::Magick));
        assert_eq!(pick_backend("jpg", "webp"), Some(Backend::Magick));
        assert_eq!(pick_backend("gif", "bmp"), Some(Backend::Magick));
        assert_eq!(pick_backend("pdf", "png"), Some(Backend::Magick));
        assert_eq!(pick_backend("png", "pdf"), Some(Backend::Magick));
    }

    #[test]
    fn unsupported_pair_returns_none() {
        assert_eq!(pick_backend("mp4", "png"), None);
        assert_eq!(pick_backend("docx", "jpg"), None);
        assert_eq!(pick_backend("svg", "mp4"), None);
    }

    #[test]
    fn image_converter_supports_all_pairs() {
        let conv = ImageConverter;
        assert!(conv.supports("png", "jpg"));
        assert!(conv.supports("svg", "png"));
        assert!(conv.supports("eps", "png"));
        assert!(conv.supports("psd", "jpg"));
        assert!(conv.supports("heic", "webp"));
        assert!(conv.supports("avif", "png"));
        assert!(!conv.supports("mp4", "png"));
    }
}
