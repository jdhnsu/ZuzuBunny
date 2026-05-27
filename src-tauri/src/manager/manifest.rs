//! 插件状态清单持久化。
//!
//! 负责 `plugins.json` 的序列化/反序列化，与磁盘同步。
//! 锁由 mod.rs 的 PluginManager 统一管理，本模块内部方法不加锁。

use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use super::PluginStatus;

/// 单个插件的持久化条目。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginEntry {
    /// 工具名（如 "pandoc"、"calibre"）。
    pub tool: String,
    /// 安装状态。
    pub status: PluginStatus,
    /// 安装版本号（可选）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// 主可执行文件在 plugins_root 下的相对路径（可选）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exe_path: Option<String>,
}

/// 插件目录的完整状态清单。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginManifest {
    /// tool → PluginEntry 映射表。
    pub entries: HashMap<String, PluginEntry>,

    /// 插件根目录绝对路径（不持久化到 JSON，运行时填充）。
    #[serde(skip)]
    pub root: PathBuf,
}

impl PluginManifest {
    /// 从 `root/plugins.json` 加载清单。文件不存在则返回空清单。
    pub fn load(root: &Path) -> Self {
        let path = root.join("plugins.json");
        match std::fs::read_to_string(&path) {
            Ok(text) => match serde_json::from_str::<PluginManifest>(&text) {
                Ok(mut m) => {
                    m.root = root.to_path_buf();
                    m
                }
                Err(_) => Self::empty(root),
            },
            Err(_) => Self::empty(root),
        }
    }

    /// 空清单（首次安装或无插件场景）。
    fn empty(root: &Path) -> Self {
        Self {
            entries: HashMap::new(),
            root: root.to_path_buf(),
        }
    }

    /// 获取某个工具的条目。
    pub fn get(&self, tool: &str) -> Option<&PluginEntry> {
        self.entries.get(tool)
    }

    /// 获取某个工具的条目（可变）。
    pub fn get_mut(&mut self, tool: &str) -> Option<&mut PluginEntry> {
        self.entries.get_mut(tool)
    }

    /// 写入或更新一个插件条目。
    pub fn upsert(&mut self, entry: PluginEntry) {
        self.entries.insert(entry.tool.clone(), entry);
    }

    /// 移除一个插件条目。
    pub fn remove(&mut self, tool: &str) -> Option<PluginEntry> {
        self.entries.remove(tool)
    }

    /// 获取所有条目的引用。
    pub fn all(&self) -> impl Iterator<Item = &PluginEntry> {
        self.entries.values()
    }

    /// 持久化写入 `plugins_root/plugins.json`。
    pub fn save(&self) -> Result<(), std::io::Error> {
        let json = serde_json::to_string_pretty(self).map_err(|e| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string())
        })?;
        std::fs::create_dir_all(&self.root)?;
        std::fs::write(self.root.join("plugins.json"), json)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_manifest_serialization() {
        let m = PluginManifest::empty(Path::new("/tmp/test"));
        let json = serde_json::to_string(&m).unwrap();
        assert!(json.contains("\"entries\""));
        assert!(!json.contains("\"root\""));
    }

    #[test]
    fn upsert_and_get() {
        let mut m = PluginManifest::empty(Path::new("/tmp/test"));
        m.upsert(PluginEntry {
            tool: "pandoc".into(),
            status: PluginStatus::Installed,
            version: Some("3.2.1".into()),
            exe_path: Some("pandoc/pandoc.exe".into()),
        });
        assert!(m.get("pandoc").is_some());
        assert_eq!(m.get("pandoc").unwrap().status, PluginStatus::Installed);
    }
}
