//! 动态包管理器模块。
//!
//! 统一门面：暴露给命令层和业务层的单例接口。
//!
//! ## 架构
//! - [`PluginManager`] — 门面，持有清单缓存 + 插件根路径
//! - [`manifest`] — `plugins.json` 的本地持久化
//! - [`validator`] — 工具链完整性校验
//! - [`installer`] — ZIP 流式解压与进度回显

pub mod installer;
pub mod manifest;
pub mod validator;

use serde::{Deserialize, Serialize};
use std::{
    fmt,
    path::{Path, PathBuf},
    sync::RwLock,
};

use manifest::PluginManifest;

// ── 公开类型 ──

/// 插件安装状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PluginStatus {
    /// 未安装。
    NotInstalled,
    /// 已安装且可用。
    Installed,
    /// 正在安装/升级中。
    Upgrading,
    /// 已安装但损坏（文件缺失或无法运行）。
    Corrupted,
}

/// 安装错误。
#[derive(Debug, Clone)]
pub enum InstallError {
    /// ZIP 文件读取失败。
    ZipReadFailed(String),
    /// 解压过程中出错。
    ExtractionFailed(String),
    /// 插件已安装（不允许重复安装）。
    AlreadyInstalled(String),
    /// 工具在安装后仍缺失（校验失败）。
    ToolMissing(String),
    /// 校验未通过。
    ValidationFailed(String),
}

impl fmt::Display for InstallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ZipReadFailed(msg) => write!(f, "ZIP 读取失败: {msg}"),
            Self::ExtractionFailed(msg) => write!(f, "解压失败: {msg}"),
            Self::AlreadyInstalled(tool) => write!(f, "插件 {tool} 已安装"),
            Self::ToolMissing(msg) => write!(f, "工具缺失: {msg}"),
            Self::ValidationFailed(msg) => write!(f, "校验失败: {msg}"),
        }
    }
}

impl Serialize for InstallError {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

/// 前端查询用的插件信息。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginInfo {
    pub tool: String,
    pub status: PluginStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

impl PluginInfo {
    /// 该插件是否已安装且可用。
    pub fn is_installed(&self) -> bool {
        self.status == PluginStatus::Installed
    }
}

// ── PluginManager ──

/// 插件管理器：持有清单缓存 + 插件根路径。
///
/// 线程安全：用 `Arc<PluginManager>` 在多线程间共享，内部用 `RwLock`。
pub struct PluginManager {
    manifest: RwLock<PluginManifest>,
    plugins_root: PathBuf,
}

impl PluginManager {
    /// 初始化插件管理器。
    ///
    /// 扫描 `plugins_root` 下的 `plugins.json`，加载已有清单。
    /// 对声明为 `Installed` 的组件执行 validate，发现损坏则标记为 `Corrupted`。
    pub fn init(plugins_root: PathBuf) -> Self {
        std::fs::create_dir_all(&plugins_root).ok();

        let mut manifest = PluginManifest::load(&plugins_root);

        // 冷启动校验：对每个 Installed 的插件做 validate
        let mut dirty = false;
        // 先收集需要校验的工具名，避免 borrow 冲突
        let installed_tools: Vec<String> = manifest
            .all()
            .filter(|e| e.status == PluginStatus::Installed)
            .map(|e| e.tool.clone())
            .collect();

        for tool in installed_tools {
            let result = validator::validate_plugin(&plugins_root, &tool);
            if result.status != PluginStatus::Installed {
                if let Some(e) = manifest.get_mut(&tool) {
                    e.status = PluginStatus::Corrupted;
                    dirty = true;
                }
            }
        }

        if dirty {
            manifest.save().ok();
        }

        Self {
            manifest: RwLock::new(manifest),
            plugins_root,
        }
    }

    /// 插件根目录的绝对路径。
    pub fn plugins_root(&self) -> &Path {
        &self.plugins_root
    }

    /// 给定工具名，返回是否已安装且可用。
    pub fn is_available(&self, tool: &str) -> bool {
        match self.manifest.read() {
            Ok(guard) => guard
                .get(tool)
                .map(|e| e.status == PluginStatus::Installed)
                .unwrap_or(false),
            Err(_) => false,
        }
    }

    /// 获取某个插件的状态。
    pub fn status(&self, tool: &str) -> PluginStatus {
        match self.manifest.read() {
            Ok(guard) => guard
                .get(tool)
                .map(|e| e.status)
                .unwrap_or(PluginStatus::NotInstalled),
            Err(_) => PluginStatus::NotInstalled,
        }
    }

    /// 获取所有插件的状态列表（供前端和 Agent 查询）。
    pub fn all_statuses(&self) -> Vec<PluginInfo> {
        match self.manifest.read() {
            Ok(guard) => guard
                .all()
                .map(|e| PluginInfo {
                    tool: e.tool.clone(),
                    status: e.status,
                    version: e.version.clone(),
                })
                .collect(),
            Err(_) => Vec::new(),
        }
    }

    /// 返回已安装插件的主可执行文件路径。
    ///
    /// 如果插件未安装或损坏，返回 `None`。
    pub fn tool_path(&self, tool: &str) -> Option<PathBuf> {
        match self.manifest.read() {
            Ok(guard) => {
                let entry = guard.get(tool)?;
                if entry.status != PluginStatus::Installed {
                    return None;
                }
                let exe_rel = entry.exe_path.as_deref()?;
                Some(self.plugins_root.join(exe_rel))
            }
            Err(_) => None,
        }
    }

    /// 触发 ZIP 安装。
    ///
    /// 将状态设为 `Upgrading`，调用 installer，成功后更新清单。
    /// 失败则自动清理并把清单状态回滚到 `NotInstalled`。
    pub fn install_zip(
        &self,
        zip_path: &Path,
        app: &tauri::AppHandle,
    ) -> Result<String, InstallError> {
        // 解压安装
        let tool = installer::install_zip(zip_path, &self.plugins_root, app)?;

        // 校验
        let result = validator::validate_plugin(&self.plugins_root, &tool);
        if result.status != PluginStatus::Installed {
            installer::cleanup_failed_install(&self.plugins_root, &tool);
            return Err(InstallError::ValidationFailed(format!(
                "校验失败: 缺少 {:?}",
                result.missing
            )));
        }

        // 提取版本号（如果能拿到的话）
        let exe_rel = match tool.as_str() {
            "pandoc" => Some("pandoc/pandoc.exe"),
            "calibre" | "ebook-convert" => Some("Calibre/Calibre/ebook-convert.exe"),
            "libreoffice" | "soffice" => {
                Some("LibreOfficePortable/App/libreoffice/program/soffice.com")
            }
            _ => None,
        };

        // 更新清单
        match self.manifest.write() {
            Ok(mut guard) => {
                guard.upsert(manifest::PluginEntry {
                    tool: tool.clone(),
                    status: PluginStatus::Installed,
                    version: None,
                    exe_path: exe_rel.map(String::from),
                });
                guard.save().ok();
            }
            Err(_) => {
                installer::cleanup_failed_install(&self.plugins_root, &tool);
                return Err(InstallError::ExtractionFailed(
                    "清单写入失败（RwLock 中毒）".into(),
                ));
            }
        }

        Ok(tool)
    }

    /// 卸载一个插件：删除磁盘上的目录并从清单中移除。
    pub fn uninstall(&self, tool: &str) -> Result<(), InstallError> {
        match self.manifest.write() {
            Ok(mut guard) => {
                if guard.get(tool).is_none() {
                    return Err(InstallError::ValidationFailed(format!(
                        "插件 {tool} 不存在"
                    )));
                }

                // 删除插件目录
                let dir = self.plugins_root.join(tool);
                if dir.exists() {
                    std::fs::remove_dir_all(&dir).ok();
                }

                guard.remove(tool);
                guard.save().ok();
                Ok(())
            }
            Err(_) => Err(InstallError::ExtractionFailed("清单写入失败".into())),
        }
    }

    /// 手动校验一个已安装插件，并更新清单状态。
    pub fn validate(&self, tool: &str) -> validator::ValidationResult {
        let result = validator::validate_plugin(&self.plugins_root, tool);

        match self.manifest.write() {
            Ok(mut guard) => {
                if let Some(entry) = guard.get_mut(tool) {
                    entry.status = result.status;
                    guard.save().ok();
                }
            }
            Err(_) => {}
        }

        result
    }
}
