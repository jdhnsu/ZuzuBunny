use super::{
    run_tool, ConversionCategory, ConversionOutput, ConversionRequest, ConversionResult, Converter,
    ConverterContext,
};

const IMAGE_FORMATS: &[&str] = &[
    "png", "jpg", "jpeg", "webp", "gif", "bmp", "tiff", "tif", "ico", "heic", "avif",
];

pub struct ImageConverter;

impl Converter for ImageConverter {
    fn id(&self) -> &'static str {
        "image"
    }

    fn category(&self) -> ConversionCategory {
        ConversionCategory::Image
    }

    fn supports(&self, input_ext: &str, output_ext: &str) -> bool {
        IMAGE_FORMATS.contains(&input_ext) && IMAGE_FORMATS.contains(&output_ext)
    }

    fn convert(
        &self,
        ctx: &ConverterContext,
        request: &ConversionRequest,
    ) -> ConversionResult<ConversionOutput> {
        let magick = ctx.tool_path("ImageMagick/magick.exe")?;
        let mut args = vec![request.input_path.to_string_lossy().into_owned()];

        if let Some(resize) = request.options.get("resize") {
            args.push("-resize".to_string());
            args.push(resize.clone());
        }

        if let Some(quality) = request.options.get("quality") {
            args.push("-quality".to_string());
            args.push(quality.clone());
        }

        args.push(request.output_path.to_string_lossy().into_owned());

        let mut output = run_tool(magick, &args, request.output_path.parent())?;
        output.output_path = request.output_path.clone();
        Ok(output)
    }
}
