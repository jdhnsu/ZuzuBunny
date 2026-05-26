//! 硬件能力探测：显卡（FFmpeg 可用的硬件编码器）与 CPU。
//!
//! 业务层不应直接 shell-out ffmpeg 去枚举编码器，应通过本模块的 [`capabilities`]
//! 拿到一个按 ffmpeg 路径缓存的 [`HardwareCapabilities`]，再用
//! [`HardwareCapabilities::select_encoder`] 按 (codec, hw_accel) 偏好挑一个最佳实现。

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex, OnceLock},
    thread,
};

/// 显卡厂商 / 硬件加速后端。`Software` 表示纯 CPU 编码。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GpuVendor {
    Nvidia,
    Amd,
    Intel,
    Apple,
    Software,
}

impl GpuVendor {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Nvidia => "nvidia",
            Self::Amd => "amd",
            Self::Intel => "intel",
            Self::Apple => "apple",
            Self::Software => "software",
        }
    }
}

/// 逻辑视频编码格式。和具体编码器（如 `libx264`）解耦。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VideoCodec {
    H264,
    Hevc,
    Av1,
    Vp9,
}

impl VideoCodec {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "h264" | "avc" | "x264" => Some(Self::H264),
            "hevc" | "h265" | "x265" => Some(Self::Hevc),
            "av1" => Some(Self::Av1),
            "vp9" => Some(Self::Vp9),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::H264 => "h264",
            Self::Hevc => "hevc",
            Self::Av1 => "av1",
            Self::Vp9 => "vp9",
        }
    }
}

/// 硬件加速偏好。`Auto` 表示能 GPU 就 GPU，否则 fallback 到软件编码。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HwAccel {
    Auto,
    None,
    Nvidia,
    Amd,
    Intel,
    Apple,
}

impl HwAccel {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "auto" | "" => Some(Self::Auto),
            "none" | "off" | "software" | "cpu" => Some(Self::None),
            "nvidia" | "nvenc" | "cuda" => Some(Self::Nvidia),
            "amd" | "amf" => Some(Self::Amd),
            "intel" | "qsv" => Some(Self::Intel),
            "apple" | "videotoolbox" | "vt" => Some(Self::Apple),
            _ => None,
        }
    }
}

/// FFmpeg 中真正使用的编码器（业务层会把 `name` 透传给 `-c:v`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoEncoder {
    pub name: &'static str,
    pub codec: VideoCodec,
    pub vendor: GpuVendor,
}

impl VideoEncoder {
    pub fn is_hardware(&self) -> bool {
        !matches!(self.vendor, GpuVendor::Software)
    }
}

/// 候选硬件编码器表。Detect 时按 ffmpeg `-encoders` 输出过滤一遍。
const HARDWARE_CANDIDATES: &[VideoEncoder] = &[
    // NVIDIA NVENC
    VideoEncoder { name: "h264_nvenc", codec: VideoCodec::H264, vendor: GpuVendor::Nvidia },
    VideoEncoder { name: "hevc_nvenc", codec: VideoCodec::Hevc, vendor: GpuVendor::Nvidia },
    VideoEncoder { name: "av1_nvenc",  codec: VideoCodec::Av1,  vendor: GpuVendor::Nvidia },
    // AMD AMF
    VideoEncoder { name: "h264_amf",   codec: VideoCodec::H264, vendor: GpuVendor::Amd },
    VideoEncoder { name: "hevc_amf",   codec: VideoCodec::Hevc, vendor: GpuVendor::Amd },
    VideoEncoder { name: "av1_amf",    codec: VideoCodec::Av1,  vendor: GpuVendor::Amd },
    // Intel Quick Sync Video
    VideoEncoder { name: "h264_qsv",   codec: VideoCodec::H264, vendor: GpuVendor::Intel },
    VideoEncoder { name: "hevc_qsv",   codec: VideoCodec::Hevc, vendor: GpuVendor::Intel },
    VideoEncoder { name: "av1_qsv",    codec: VideoCodec::Av1,  vendor: GpuVendor::Intel },
    VideoEncoder { name: "vp9_qsv",    codec: VideoCodec::Vp9,  vendor: GpuVendor::Intel },
    // Apple VideoToolbox
    VideoEncoder { name: "h264_videotoolbox", codec: VideoCodec::H264, vendor: GpuVendor::Apple },
    VideoEncoder { name: "hevc_videotoolbox", codec: VideoCodec::Hevc, vendor: GpuVendor::Apple },
];

const SOFTWARE_CANDIDATES: &[VideoEncoder] = &[
    VideoEncoder { name: "libx264",    codec: VideoCodec::H264, vendor: GpuVendor::Software },
    VideoEncoder { name: "libx265",    codec: VideoCodec::Hevc, vendor: GpuVendor::Software },
    VideoEncoder { name: "libsvtav1",  codec: VideoCodec::Av1,  vendor: GpuVendor::Software },
    VideoEncoder { name: "libaom-av1", codec: VideoCodec::Av1,  vendor: GpuVendor::Software },
    VideoEncoder { name: "libvpx-vp9", codec: VideoCodec::Vp9,  vendor: GpuVendor::Software },
];

/// CPU 拓扑信息。目前只暴露可用并行度。
#[derive(Debug, Clone, Copy)]
pub struct CpuInfo {
    pub logical_threads: usize,
}

impl CpuInfo {
    pub fn detect() -> Self {
        Self {
            logical_threads: thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(1),
        }
    }
}

/// 全部已探测出的硬件能力。
#[derive(Debug, Clone, Default)]
pub struct HardwareCapabilities {
    pub hardware_encoders: Vec<VideoEncoder>,
    pub software_encoders: Vec<VideoEncoder>,
    pub cpu: CpuInfoSnapshot,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct CpuInfoSnapshot {
    pub logical_threads: usize,
}

impl HardwareCapabilities {
    /// 真正运行一次 `ffmpeg -hide_banner -encoders` 并据此筛选可用编码器。
    pub fn detect(ffmpeg: &Path) -> Self {
        let available = list_ffmpeg_encoders(ffmpeg).unwrap_or_default();
        Self::from_available_encoders(&available, CpuInfo::detect())
    }

    fn from_available_encoders(available: &HashSet<String>, cpu: CpuInfo) -> Self {
        let hardware_encoders = HARDWARE_CANDIDATES
            .iter()
            .filter(|enc| available.contains(enc.name))
            .copied()
            .collect();
        let software_encoders = SOFTWARE_CANDIDATES
            .iter()
            .filter(|enc| available.contains(enc.name))
            .copied()
            .collect();
        Self {
            hardware_encoders,
            software_encoders,
            cpu: CpuInfoSnapshot {
                logical_threads: cpu.logical_threads,
            },
        }
    }

    /// 已探测到的所有 GPU 厂商（去重，按 HARDWARE_CANDIDATES 顺序）。
    pub fn available_vendors(&self) -> Vec<GpuVendor> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for enc in &self.hardware_encoders {
            if seen.insert(enc.vendor) {
                out.push(enc.vendor);
            }
        }
        out
    }

    /// 按 (codec, hw_accel) 偏好挑一个最佳编码器。
    ///
    /// - `HwAccel::Auto`：优先硬件编码，找不到回落软件编码。
    /// - `HwAccel::None`：只看软件编码。
    /// - 指定厂商：只看该厂商，找不到返回 `None`（业务层据此决定是否报错）。
    pub fn select_encoder(&self, codec: VideoCodec, accel: HwAccel) -> Option<VideoEncoder> {
        match accel {
            HwAccel::None => self.find_software(codec),
            HwAccel::Auto => self.find_hardware(codec, None).or_else(|| self.find_software(codec)),
            HwAccel::Nvidia => self.find_hardware(codec, Some(GpuVendor::Nvidia)),
            HwAccel::Amd => self.find_hardware(codec, Some(GpuVendor::Amd)),
            HwAccel::Intel => self.find_hardware(codec, Some(GpuVendor::Intel)),
            HwAccel::Apple => self.find_hardware(codec, Some(GpuVendor::Apple)),
        }
    }

    fn find_hardware(&self, codec: VideoCodec, vendor: Option<GpuVendor>) -> Option<VideoEncoder> {
        self.hardware_encoders
            .iter()
            .find(|enc| enc.codec == codec && vendor.map_or(true, |v| enc.vendor == v))
            .copied()
    }

    fn find_software(&self, codec: VideoCodec) -> Option<VideoEncoder> {
        self.software_encoders
            .iter()
            .find(|enc| enc.codec == codec)
            .copied()
    }
}

type CapabilitiesCache = Mutex<HashMap<PathBuf, Arc<HardwareCapabilities>>>;

fn cache() -> &'static CapabilitiesCache {
    static CACHE: OnceLock<CapabilitiesCache> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 拿到给定 ffmpeg 二进制的能力。首次调用会真正运行 ffmpeg；后续调用走缓存。
pub fn capabilities(ffmpeg: &Path) -> Arc<HardwareCapabilities> {
    {
        let map = cache().lock().expect("hardware capabilities cache poisoned");
        if let Some(existing) = map.get(ffmpeg) {
            return Arc::clone(existing);
        }
    }

    let caps = Arc::new(HardwareCapabilities::detect(ffmpeg));
    let mut map = cache().lock().expect("hardware capabilities cache poisoned");
    Arc::clone(map.entry(ffmpeg.to_path_buf()).or_insert(caps))
}

/// 解析 `ffmpeg -hide_banner -encoders` 标准输出，返回 encoder 名字集合。
fn list_ffmpeg_encoders(ffmpeg: &Path) -> Option<HashSet<String>> {
    let output = Command::new(ffmpeg)
        .args(["-hide_banner", "-encoders"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    Some(parse_encoder_list(&stdout))
}

fn parse_encoder_list(stdout: &str) -> HashSet<String> {
    let mut names = HashSet::new();
    let mut started = false;
    for line in stdout.lines() {
        let trimmed = line.trim_start();
        if !started {
            if trimmed.starts_with("------") {
                started = true;
            }
            continue;
        }
        // 每行形如 " V....D libx264              H.264 / AVC ..."
        // flags 是第一段，encoder 名字是第二段
        let mut parts = trimmed.split_whitespace();
        let flags = match parts.next() {
            Some(value) => value,
            None => continue,
        };
        // Video 编码器一定以 'V' 开头；忽略 A/S（音频/字幕）以及说明行
        if !flags.starts_with('V') {
            continue;
        }
        if let Some(name) = parts.next() {
            names.insert(name.to_string());
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_caps(available: &[&str]) -> HardwareCapabilities {
        let set: HashSet<String> = available.iter().map(|s| s.to_string()).collect();
        HardwareCapabilities::from_available_encoders(&set, CpuInfo { logical_threads: 8 })
    }

    #[test]
    fn parses_ffmpeg_encoder_list_skipping_header() {
        let stdout = "\
Encoders:
 V..... = Video
 A..... = Audio
 ------
 V....D libx264              H.264 / AVC / MPEG-4 AVC
 V....D libx265              HEVC
 V..... h264_nvenc           NVIDIA NVENC H.264 encoder (codec h264)
 A....D aac                  AAC (Advanced Audio Coding)
 V..... mpeg4                MPEG-4 part 2
";
        let names = parse_encoder_list(stdout);
        assert!(names.contains("libx264"));
        assert!(names.contains("libx265"));
        assert!(names.contains("h264_nvenc"));
        assert!(names.contains("mpeg4"));
        assert!(!names.contains("aac"), "音频编码器不应被采集");
        assert!(!names.contains("Encoders:"));
    }

    #[test]
    fn detects_hardware_and_software_encoders() {
        let caps = make_caps(&[
            "libx264",
            "libx265",
            "h264_nvenc",
            "hevc_nvenc",
            "h264_qsv",
            "libvpx-vp9",
        ]);
        let hw_names: Vec<&str> = caps.hardware_encoders.iter().map(|e| e.name).collect();
        assert!(hw_names.contains(&"h264_nvenc"));
        assert!(hw_names.contains(&"hevc_nvenc"));
        assert!(hw_names.contains(&"h264_qsv"));

        let sw_names: Vec<&str> = caps.software_encoders.iter().map(|e| e.name).collect();
        assert!(sw_names.contains(&"libx264"));
        assert!(sw_names.contains(&"libx265"));
        assert!(sw_names.contains(&"libvpx-vp9"));

        let vendors = caps.available_vendors();
        assert!(vendors.contains(&GpuVendor::Nvidia));
        assert!(vendors.contains(&GpuVendor::Intel));
        assert!(!vendors.contains(&GpuVendor::Amd));
    }

    #[test]
    fn auto_prefers_hardware_then_falls_back_to_software() {
        let caps = make_caps(&["libx264", "h264_nvenc"]);
        let auto = caps
            .select_encoder(VideoCodec::H264, HwAccel::Auto)
            .expect("auto should pick something");
        assert_eq!(auto.name, "h264_nvenc");
        assert!(auto.is_hardware());

        let sw_only = make_caps(&["libx264"]);
        let auto_sw = sw_only
            .select_encoder(VideoCodec::H264, HwAccel::Auto)
            .expect("auto should fall back");
        assert_eq!(auto_sw.name, "libx264");
        assert!(!auto_sw.is_hardware());
    }

    #[test]
    fn none_skips_hardware_even_when_present() {
        let caps = make_caps(&["libx264", "h264_nvenc"]);
        let chosen = caps
            .select_encoder(VideoCodec::H264, HwAccel::None)
            .expect("software should be selectable");
        assert_eq!(chosen.name, "libx264");
    }

    #[test]
    fn explicit_vendor_requires_match() {
        let caps = make_caps(&["libx264", "h264_nvenc"]);
        assert_eq!(
            caps.select_encoder(VideoCodec::H264, HwAccel::Nvidia)
                .map(|e| e.name),
            Some("h264_nvenc"),
        );
        assert!(caps
            .select_encoder(VideoCodec::H264, HwAccel::Amd)
            .is_none());
        assert!(caps
            .select_encoder(VideoCodec::H264, HwAccel::Intel)
            .is_none());
    }

    #[test]
    fn parses_codec_and_accel_aliases() {
        assert_eq!(VideoCodec::parse("H264"), Some(VideoCodec::H264));
        assert_eq!(VideoCodec::parse("x265"), Some(VideoCodec::Hevc));
        assert_eq!(VideoCodec::parse("AV1"), Some(VideoCodec::Av1));
        assert_eq!(VideoCodec::parse("vp9"), Some(VideoCodec::Vp9));
        assert!(VideoCodec::parse("zzz").is_none());

        assert_eq!(HwAccel::parse("auto"), Some(HwAccel::Auto));
        assert_eq!(HwAccel::parse("nvenc"), Some(HwAccel::Nvidia));
        assert_eq!(HwAccel::parse("cuda"), Some(HwAccel::Nvidia));
        assert_eq!(HwAccel::parse("qsv"), Some(HwAccel::Intel));
        assert_eq!(HwAccel::parse("videotoolbox"), Some(HwAccel::Apple));
        assert!(HwAccel::parse("unknown").is_none());
    }

    #[test]
    fn cpu_info_returns_at_least_one_thread() {
        let info = CpuInfo::detect();
        assert!(info.logical_threads >= 1);
    }
}
