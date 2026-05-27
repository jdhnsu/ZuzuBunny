//! ZIP 流式解压安装器。
//!
//! 使用 `zip` crate 纯 Rust 解压，每 5% 发射 `zip_progress` 事件给前端。
//! 解压到临时目录，校验通过后原子移动到目标位置。

use serde::Serialize;
use std::{
    fs,
    io,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use tauri::Emitter;
use zip::ZipArchive;

use super::validator;
use super::InstallError;

/// 发给前端的进度 payload。
#[derive(Debug, Clone, Serialize)]
pub struct ZipProgressPayload {
    pub progress: f32,
    pub message: String,
}

/// 导入并安装一个 ZIP 插件包。
///
/// 流程：
/// 1. 读取 ZIP，计算总未压缩大小
/// 2. 解压到临时目录 `plugins_root/.tmp_{uuid}/`
/// 3. 每 5% 发一次 `zip_progress` 事件
/// 4. 校验解压结果
/// 5. 原子移动工具目录到 `plugins_root/{tool}/`
/// 6. 清理临时目录
///
/// 失败时自动清理半成品。
pub fn install_zip(
    zip_path: &Path,
    plugins_root: &Path,
    app: &tauri::AppHandle,
) -> Result<String, InstallError> {
    let file = fs::File::open(zip_path)
        .map_err(|e| InstallError::ZipReadFailed(e.to_string()))?;

    let mut archive =
        ZipArchive::new(file).map_err(|e| InstallError::ZipReadFailed(e.to_string()))?;

    // 计算总大小用于进度估算
    let total_size: u64 = (0..archive.len())
        .filter_map(|i| archive.by_index(i).ok().map(|e| e.size()))
        .sum();

    // 生成临时目录名
    let tmp_dir = make_tmp_dir(plugins_root);
    fs::create_dir_all(&tmp_dir)
        .map_err(|e| InstallError::ExtractionFailed(e.to_string()))?;

    emit_progress(app, 0.0, "开始解压…");

    // 逐 entry 解压
    let mut extracted_bytes: u64 = 0;
    let mut last_pct: u32 = 0;

    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| InstallError::ZipReadFailed(e.to_string()))?;

        let entry_name = entry
            .name()
            .to_string();

        // 跳过目录 entry（或显式创建父目录）
        let out_path = tmp_dir.join(&entry_name);

        if entry_name.ends_with('/') || entry_name.ends_with('\\') {
            fs::create_dir_all(&out_path)
                .map_err(|e| InstallError::ExtractionFailed(e.to_string()))?;
        } else {
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| InstallError::ExtractionFailed(e.to_string()))?;
            }

            let mut out_file = fs::File::create(&out_path)
                .map_err(|e| InstallError::ExtractionFailed(e.to_string()))?;

            let written = io::copy(&mut entry, &mut out_file)
                .map_err(|e| InstallError::ExtractionFailed(e.to_string()))?;
            extracted_bytes += written;
        }

        // 进度报告：每 5% 或每个 entry 顶部
        if total_size > 0 {
            let pct = ((extracted_bytes as f64 / total_size as f64) * 100.0) as u32;
            let bucket = (pct / 5) * 5;
            if bucket > last_pct {
                last_pct = bucket;
                let progress = (bucket as f32) / 100.0;
                emit_progress(app, progress, &format!("解压中 {bucket}%…"));
            }
        }
    }

    // 校验解压结果
    let (tool, _) = validator::validate_extracted(&tmp_dir)
        .ok_or_else(|| InstallError::ExtractionFailed(
            "未在 ZIP 中发现已知工具目录（pandoc/、Calibre/、LibreOfficePortable/）".into()
        ))?;

    // 原子移动
    let dest = plugins_root.join(&tool);
    let old = plugins_root.join(format!(".old_{tool}"));

    emit_progress(app, 0.92, &format!("正在安装 {tool}…"));

    // 如果目标已存在，先移到 .old_ 备份
    if dest.exists() {
        if old.exists() {
            fs::remove_dir_all(&old).ok();
        }
        fs::rename(&dest, &old)
            .map_err(|e| InstallError::ExtractionFailed(e.to_string()))?;
    }

    // 移动工具目录到 plugins_root/
    let src_tool = tmp_dir.join(&tool);
    if src_tool.exists() {
        fs::rename(&src_tool, &dest)
            .map_err(|e| InstallError::ExtractionFailed(e.to_string()))?;
    } else {
        // ZIP 可能嵌套了一层；尝试整个 tmp 内容当作工具目录
        move_dir_contents(&tmp_dir, &dest)
            .map_err(|e| InstallError::ExtractionFailed(e.to_string()))?;
    }

    // 清理
    cleanup_tmp(&tmp_dir);
    if old.exists() {
        fs::remove_dir_all(&old).ok();
    }

    emit_progress(app, 1.0, &format!("{tool} 安装完成"));
    Ok(tool)
}

/// 清理失败安装的残留文件。
pub fn cleanup_failed_install(plugins_root: &Path, tool: &str) {
    let dest = plugins_root.join(tool);
    let old = plugins_root.join(format!(".old_{tool}"));
    let _ = fs::remove_dir_all(&dest);

    // 如果有 .old_ 备份则恢复
    if old.exists() {
        let _ = fs::rename(&old, &dest);
    }
}

// ── 内部工具函数 ──

fn make_tmp_dir(plugins_root: &Path) -> PathBuf {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    plugins_root.join(format!(".tmp_{ts}"))
}

fn cleanup_tmp(tmp: &Path) {
    let _ = fs::remove_dir_all(tmp);
}

/// 将 `src` 的内容移动到 `dest`（不移动 `src` 自身）。
fn move_dir_contents(src: &Path, dest: &Path) -> io::Result<()> {
    fs::create_dir_all(dest)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let target = dest.join(entry.file_name());
        fs::rename(entry.path(), target)?;
    }
    Ok(())
}

fn emit_progress(app: &tauri::AppHandle, progress: f32, message: &str) {
    let payload = ZipProgressPayload {
        progress,
        message: message.to_string(),
    };
    let _ = app.emit("zip_progress", payload);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_payload_serialization() {
        let p = ZipProgressPayload {
            progress: 0.5,
            message: "解压中 50%…".into(),
        };
        let json = serde_json::to_string(&p).unwrap();
        assert!(json.contains("0.5"));
        assert!(json.contains("50%"));
    }

    #[test]
    fn make_tmp_dir_produces_unique_paths() {
        let root = Path::new("/tmp/test");
        let a = make_tmp_dir(root);
        std::thread::sleep(std::time::Duration::from_millis(2));
        let b = make_tmp_dir(root);
        assert_ne!(a, b);
    }
}
