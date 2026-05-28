pub mod router;
pub mod server;
pub mod tools;

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::oneshot;
use tokio::sync::Mutex;
use crate::manager::PluginManager;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpConfig {
    pub enabled: bool,
    pub port: u16,
}

impl Default for McpConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            port: 3015,
        }
    }
}

pub fn get_config_path(plugins_root: &Path) -> PathBuf {
    plugins_root.parent().unwrap_or(plugins_root).join("mcp_config.json")
}

pub fn load_config(plugins_root: &Path) -> McpConfig {
    let path = get_config_path(plugins_root);
    if let Ok(content) = fs::read_to_string(&path) {
        if let Ok(config) = serde_json::from_str::<McpConfig>(&content) {
            return config;
        }
    }
    McpConfig::default()
}

pub fn save_config(plugins_root: &Path, config: &McpConfig) -> Result<(), std::io::Error> {
    let path = get_config_path(plugins_root);
    let content = serde_json::to_string_pretty(config)?;
    fs::write(path, content)
}

struct ActiveServer {
    port: u16,
    shutdown_tx: oneshot::Sender<()>,
}

pub struct McpManager {
    pub plugins_root: PathBuf,
    pub plugin_manager: Arc<PluginManager>,
    active_server: Arc<Mutex<Option<ActiveServer>>>,
}

impl McpManager {
    pub fn new(plugins_root: PathBuf, plugin_manager: Arc<PluginManager>) -> Self {
        Self {
            plugins_root,
            plugin_manager,
            active_server: Arc::new(Mutex::new(None)),
        }
    }

    pub async fn start(&self, app_handle: tauri::AppHandle, port: u16) -> Result<(), String> {
        let mut active = self.active_server.lock().await;

        if let Some(server) = &*active {
            if server.port == port {
                return Ok(());
            }
            let _ = self.stop_internal(&mut active).await;
        }

        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();

        let app_handle_clone = app_handle.clone();
        let plugin_manager_clone = self.plugin_manager.clone();
        let app = router::build_router(app_handle_clone, plugin_manager_clone);

        let addr = format!("127.0.0.1:{}", port);
        let listener = tokio::net::TcpListener::bind(&addr)
            .await
            .map_err(|e| format!("Failed to bind to {}: {}", addr, e))?;

        tokio::spawn(async move {
            axum::serve(listener, app)
                .with_graceful_shutdown(async move {
                    let _ = shutdown_rx.await;
                })
                .await
                .unwrap();
        });

        *active = Some(ActiveServer { port, shutdown_tx });
        Ok(())
    }

    pub async fn stop(&self) -> Result<(), String> {
        let mut active = self.active_server.lock().await;
        self.stop_internal(&mut active).await
    }

    async fn stop_internal(&self, active: &mut Option<ActiveServer>) -> Result<(), String> {
        if let Some(server) = active.take() {
            let _ = server.shutdown_tx.send(());
        }
        Ok(())
    }

    pub async fn is_running(&self) -> bool {
        self.active_server.lock().await.is_some()
    }

    pub async fn running_port(&self) -> Option<u16> {
        self.active_server.lock().await.as_ref().map(|s| s.port)
    }
}
