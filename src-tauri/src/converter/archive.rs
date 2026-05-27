//! 归档压缩器 —— 纯 Rust 实现（zip + sevenz-rust + tar），
//! 不再依赖外部 7za.exe。输入可以是文件或目录，输出为 zip / 7z / tar。

use std::{
    fs::{self, File},
    io,
    path::Path,
    time::Instant,
};

use super::{
    ConversionCategory, ConversionError, ConversionOutput, ConversionRequest,
    ConversionResult, Converter, ConverterContext, ProgressReporter, ProgressUpdate,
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
        _ctx: &ConverterContext,
        request: &ConversionRequest,
        progress: &dyn ProgressReporter,
    ) -> ConversionResult<ConversionOutput> {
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

        let started = Instant::now();

        progress.report(ProgressUpdate::running(
            None,
            Some(format!("正在创建 {archive_type} 归档…")),
        ));

        match archive_type {
            "zip" => create_zip(&request.input_path, &request.output_path)?,
            "7z" => create_7z(&request.input_path, &request.output_path)?,
            "tar" => create_tar(&request.input_path, &request.output_path)?,
            _ => unreachable!(),
        }

        let elapsed = started.elapsed();

        progress.report(ProgressUpdate::running(Some(1.0), Some("归档完成".into())));

        Ok(ConversionOutput {
            output_path: request.output_path.clone(),
            duration_ms: elapsed.as_millis(),
            status_code: 0,
            stdout: String::new(),
            stderr: String::new(),
        })
    }
}

// ── ZIP ──

fn create_zip(input: &Path, output: &Path) -> ConversionResult<()> {
    let file = File::create(output).map_err(io_err)?;
    let mut writer = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);

    add_to_zip(input, input, &mut writer, options)?;
    writer.finish().map_err(|e| ConversionError::Io {
        message: e.to_string(),
    })?;
    Ok(())
}

fn add_to_zip(
    base: &Path,
    entry: &Path,
    writer: &mut zip::ZipWriter<File>,
    options: zip::write::SimpleFileOptions,
) -> ConversionResult<()> {
    if entry.is_dir() {
        for child in fs::read_dir(entry).map_err(io_err)? {
            let child = child.map_err(io_err)?;
            add_to_zip(base, &child.path(), writer, options)?;
        }
    } else {
        let name = archive_entry_name(base, entry);
        writer.start_file(name, options).map_err(|e| ConversionError::Io {
            message: e.to_string(),
        })?;
        let mut src = File::open(entry).map_err(io_err)?;
        io::copy(&mut src, writer).map_err(io_err)?;
    }
    Ok(())
}

// ── 7Z ──

fn create_7z(input: &Path, output: &Path) -> ConversionResult<()> {
    let file = File::create(output).map_err(io_err)?;
    let mut writer = sevenz_rust::SevenZWriter::new(file).map_err(|e| ConversionError::Io {
        message: e.to_string(),
    })?;

    add_to_7z(input, input, &mut writer)?;

    writer.finish().map_err(|e| ConversionError::Io {
        message: e.to_string(),
    })?;
    Ok(())
}

fn add_to_7z(
    base: &Path,
    entry: &Path,
    writer: &mut sevenz_rust::SevenZWriter<File>,
) -> ConversionResult<()> {
    use std::io::Cursor;

    if entry.is_dir() {
        for child in fs::read_dir(entry).map_err(io_err)? {
            let child = child.map_err(io_err)?;
            add_to_7z(base, &child.path(), writer)?;
        }
    } else {
        let name = archive_entry_name(base, entry);

        let data = fs::read(entry).map_err(io_err)?;
        let entry = sevenz_rust::SevenZArchiveEntry::from_path(entry, name);
        writer
            .push_archive_entry(entry, Some(Cursor::new(data)))
            .map_err(|e| ConversionError::Io {
                message: e.to_string(),
            })?;
    }
    Ok(())
}

// ── TAR ──

fn create_tar(input: &Path, output: &Path) -> ConversionResult<()> {
    let file = File::create(output).map_err(io_err)?;
    let mut builder = tar::Builder::new(file);
    add_to_tar(input, input, &mut builder)?;
    builder.finish().map_err(io_err)?;
    Ok(())
}

fn add_to_tar(
    base: &Path,
    entry: &Path,
    builder: &mut tar::Builder<File>,
) -> ConversionResult<()> {
    if entry.is_dir() {
        builder
            .append_dir(
                archive_entry_name(base, entry),
                entry,
            )
            .map_err(io_err)?;
        for child in fs::read_dir(entry).map_err(io_err)? {
            let child = child.map_err(io_err)?;
            add_to_tar(base, &child.path(), builder)?;
        }
    } else {
        builder
            .append_path_with_name(
                entry,
                archive_entry_name(base, entry),
            )
            .map_err(io_err)?;
    }
    Ok(())
}

// ── helpers ──

/// Extract the relative archive entry name.
/// When `entry == base` (single-file archive), use the file name.
fn archive_entry_name(base: &Path, entry: &Path) -> String {
    if entry == base {
        return entry
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file")
            .to_string();
    }
    entry
        .strip_prefix(base)
        .unwrap_or(entry)
        .to_string_lossy()
        .replace('\\', "/")
}

fn io_err(e: io::Error) -> ConversionError {
    ConversionError::Io {
        message: e.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn resolve_test_resource(name: &str) -> std::path::PathBuf {
        let p = std::path::Path::new("resources").join(name);
        if p.exists() {
            return p;
        }
        // dev mode fallback: CARGO_MANIFEST_DIR/resources/
        let dev = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("resources")
            .join(name);
        if dev.exists() {
            return dev;
        }
        p
    }

    fn tmp_output(ext: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join("zuzu-archive-test");
        std::fs::create_dir_all(&dir).ok();
        dir.join(format!("test.{ext}"))
    }

    fn read_archive_names(path: &std::path::Path, ext: &str) -> Vec<String> {
        match ext {
            "zip" => read_zip_names(path),
            "tar" => read_tar_names(path),
            _ => Vec::new(),
        }
    }

    fn read_zip_names(path: &std::path::Path) -> Vec<String> {
        let file = File::open(path).unwrap();
        let mut archive = zip::ZipArchive::new(file).unwrap();
        (0..archive.len())
            .filter_map(|i| archive.by_index(i).ok().map(|e| e.name().to_string()))
            .collect()
    }

    fn read_tar_names(path: &std::path::Path) -> Vec<String> {
        let file = File::open(path).unwrap();
        let mut archive = tar::Archive::new(file);
        archive
            .entries()
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path().unwrap().to_string_lossy().into_owned()))
            .collect()
    }

    #[test]
    fn create_zip_single_file() {
        let src = resolve_test_resource("7zip/License.txt");
        let dst = tmp_output("zip");
        let _ = std::fs::remove_file(&dst);
        create_zip(&src, &dst).unwrap();
        assert!(dst.exists());
        let names = read_zip_names(&dst);
        assert!(names.iter().any(|n| n.ends_with("License.txt")));
    }

    #[test]
    fn create_tar_single_file() {
        let src = resolve_test_resource("7zip/License.txt");
        let dst = tmp_output("tar");
        let _ = std::fs::remove_file(&dst);
        create_tar(&src, &dst).unwrap();
        assert!(dst.exists());
        let names = read_tar_names(&dst);
        assert!(names.iter().any(|n| n.ends_with("License.txt")));
    }

    #[test]
    fn create_7z_single_file() {
        let src = resolve_test_resource("7zip/License.txt");
        let dst = tmp_output("7z");
        let _ = std::fs::remove_file(&dst);
        create_7z(&src, &dst).unwrap();
        assert!(dst.exists());
        // 7z 不需要解压验证，只需确认创建成功
        let meta = std::fs::metadata(&dst).unwrap();
        assert!(meta.len() > 0);
    }
}
