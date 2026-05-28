use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    fs,
    path::PathBuf,
    sync::{Arc, Mutex},
    thread, time::Instant,
};

use super::{
    normalize_extension, ConversionError, ConversionRequest, ConversionResult, ConverterContext,
    ConverterRegistry, FnReporter, ProgressUpdate,
};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewBatchArgs {
    pub directory: PathBuf,
    pub source_format: String,
    pub target_format: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewBatchResult {
    pub out_dir: PathBuf,
    pub source_format: String,
    pub target_format: String,
    pub files: Vec<BatchFileInfo>,
    pub total_count: usize,
    pub skipped_unsupported: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchFileInfo {
    pub name: String,
    pub input_path: PathBuf,
    pub output_path: PathBuf,
    pub size_bytes: u64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchConvertArgs {
    pub files: Vec<BatchConvertTask>,
    pub out_dir: PathBuf,
    pub target_format: String,
    #[serde(default)]
    pub options: std::collections::HashMap<String, String>,
    #[serde(default = "default_concurrency")]
    pub max_concurrency: usize,
}

fn default_concurrency() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get().max(1).min(8))
        .unwrap_or(4)
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchConvertTask {
    pub index: usize,
    pub input_path: PathBuf,
    pub output_path: PathBuf,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchItemResult {
    pub index: usize,
    pub input_path: PathBuf,
    pub output_path: PathBuf,
    pub success: bool,
    pub duration_ms: u128,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchProgress {
    pub stage: &'static str,
    pub total: usize,
    pub completed: usize,
    pub failed: usize,
    pub current_file: Option<String>,
    pub current_progress: Option<f32>,
    pub overall_progress: f32,
    pub message: Option<String>,
}

impl Default for BatchProgress {
    fn default() -> Self {
        Self {
            stage: "converting",
            total: 0,
            completed: 0,
            failed: 0,
            current_file: None,
            current_progress: None,
            overall_progress: 0.0,
            message: None,
        }
    }
}

pub fn preview_batch(_ctx: &ConverterContext, args: &PreviewBatchArgs) -> ConversionResult<PreviewBatchResult> {
    let source_format = normalize_extension(&args.source_format);
    let target_format = normalize_extension(&args.target_format);
    let out_dir = args.directory.join(format!("out_{}", target_format));

    let mut files = Vec::new();
    let mut skipped_unsupported = 0;

    let entries = fs::read_dir(&args.directory)?;
    let registry = ConverterRegistry::default();

    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }

        let ext = path.extension().and_then(|e| e.to_str()).map(normalize_extension);
        let ext = match ext {
            Some(e) => e,
            None => continue,
        };

        if ext != source_format {
            continue;
        }

        if registry.find(&ext, &target_format).is_none() {
            skipped_unsupported += 1;
            continue;
        }

        let name = path.file_name().unwrap_or_default().to_string_lossy().to_string();
        let output_path = out_dir.join(format!(
            "{}.{}",
            path.file_stem().unwrap_or_default().to_string_lossy(),
            target_format
        ));
        let size_bytes = fs::metadata(&path)?.len();

        files.push(BatchFileInfo {
            name,
            input_path: path,
            output_path,
            size_bytes,
        });
    }

    files.sort_by(|a, b| a.name.cmp(&b.name));

    if files.is_empty() && skipped_unsupported == 0 {
        return Err(ConversionError::Io {
            message: format!("目录中没有匹配的 .{} 文件", source_format),
        });
    }

    if files.is_empty() && skipped_unsupported > 0 {
        return Err(ConversionError::Io {
            message: format!("所有 .{} 文件均不支持转为 .{}", source_format, target_format),
        });
    }

    let total_count = files.len();

    Ok(PreviewBatchResult {
        out_dir,
        source_format,
        target_format,
        files,
        total_count,
        skipped_unsupported,
    })
}

pub fn run_batch(
    ctx: &ConverterContext,
    args: &BatchConvertArgs,
    on_progress: tauri::ipc::Channel<BatchProgress>,
) -> Vec<BatchItemResult> {
    if args.files.is_empty() {
        let _ = on_progress.send(BatchProgress {
            stage: "done",
            total: 0,
            completed: 0,
            failed: 0,
            current_file: None,
            current_progress: None,
            overall_progress: 1.0,
            message: Some("没有文件需要转换".into()),
        });
        return Vec::new();
    }

    fs::create_dir_all(&args.out_dir).ok();

    let queue: Arc<Mutex<VecDeque<BatchConvertTask>>> =
        Arc::new(Mutex::new(args.files.clone().into()));

    let results: Arc<Mutex<Vec<BatchItemResult>>> =
        Arc::new(Mutex::new(Vec::with_capacity(args.files.len())));

    let progress: Arc<Mutex<BatchProgress>> = Arc::new(Mutex::new(BatchProgress {
        stage: "converting",
        total: args.files.len(),
        ..Default::default()
    }));

    let num_workers = args.max_concurrency.min(args.files.len());
    let ctx = Arc::new(ctx.clone());

    thread::scope(|s| {
        for _ in 0..num_workers {
            let queue = queue.clone();
            let results = results.clone();
            let progress = progress.clone();
            let ctx = ctx.clone();
            let on_progress = on_progress.clone();

            s.spawn(move || {
                let registry = ConverterRegistry::default();

                loop {
                    let task = {
                        let mut guard = queue.lock().unwrap();
                        guard.pop_front()
                    };

                    let task = match task {
                        Some(t) => t,
                        None => break,
                    };

                    let file_name = task
                        .input_path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_string();

                    {
                        let mut guard = progress.lock().unwrap();
                        guard.current_file = Some(file_name.clone());
                        guard.current_progress = None;
                        let _ = on_progress.send(guard.clone());
                    }

                    let started_at = Instant::now();
                    let request = ConversionRequest {
                        input_path: task.input_path.clone(),
                        output_path: task.output_path.clone(),
                        target_format: args.target_format.clone(),
                        options: args.options.clone(),
                    };

                    let sub_reporter = {
                        let progress = progress.clone();
                        let on_progress = on_progress.clone();
                        FnReporter(move |update: ProgressUpdate| {
                            let current_progress = update.progress;
                            if let Ok(mut guard) = progress.lock() {
                                guard.current_progress = current_progress;
                                let _ = on_progress.send(guard.clone());
                            }
                        })
                    };

                    let result = registry.convert(&ctx, &request, &sub_reporter);

                    let item = BatchItemResult {
                        index: task.index,
                        input_path: task.input_path,
                        output_path: task.output_path,
                        success: result.is_ok(),
                        duration_ms: started_at.elapsed().as_millis(),
                        error: result.err().map(|e| e.to_string()),
                    };

                    {
                        let mut guard = progress.lock().unwrap();
                        if item.success {
                            guard.completed += 1;
                        } else {
                            guard.failed += 1;
                        }
                        guard.current_file = None;
                        guard.current_progress = None;
                        guard.overall_progress = (guard.completed as f32 + guard.failed as f32)
                            / guard.total as f32;
                        let _ = on_progress.send(guard.clone());
                    }

                    if let Ok(mut guard) = results.lock() {
                        guard.push(item);
                    }
                }
            });
        }
    });

    let mut final_results = results.lock().unwrap().clone();
    final_results.sort_by_key(|r| r.index);

    let _ = on_progress.send(BatchProgress {
        stage: "done",
        total: final_results.len(),
        completed: final_results.iter().filter(|r| r.success).count(),
        failed: final_results.iter().filter(|r| !r.success).count(),
        current_file: None,
        current_progress: None,
        overall_progress: 1.0,
        message: Some("批量转换完成".into()),
    });

    final_results
}