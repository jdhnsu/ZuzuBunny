use super::{
    output_format, run_tool, ConversionCategory, ConversionOutput, ConversionRequest,
    ConversionResult, Converter, ConverterContext,
};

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
    ) -> ConversionResult<ConversionOutput> {
        let ffmpeg = ctx.tool_path("ffmpeg/bin/ffmpeg.exe")?;
        let mut args = vec![
            "-y".to_string(),
            "-i".to_string(),
            request.input_path.to_string_lossy().into_owned(),
        ];

        if let Some(video_codec) = request.options.get("video_codec") {
            args.push("-c:v".to_string());
            args.push(video_codec.clone());
        }

        if let Some(audio_codec) = request.options.get("audio_codec") {
            args.push("-c:a".to_string());
            args.push(audio_codec.clone());
        }

        args.push(request.output_path.to_string_lossy().into_owned());

        let mut output = run_tool(ffmpeg, &args, request.output_path.parent())?;
        output.output_path = request.output_path.clone();
        let _ = output_format(request);
        Ok(output)
    }
}
