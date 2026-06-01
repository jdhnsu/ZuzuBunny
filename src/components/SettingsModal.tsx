import { useEffect, useState, useCallback } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { AnimatePresence, motion } from "framer-motion";
import { Icon } from "./Icon";
import { DEFAULT_AGENT_SETTINGS, type AgentSettings, type PluginInfo, type ZipProgress } from "../types";

type SettingsModalProps = {
  open: boolean;
  initialTab?: "ai" | "plugins" | "mcp";
  settings: AgentSettings;
  theme?: "light" | "dark";
  onToggleTheme?: () => void;
  onClose: () => void;
  onSave: (settings: AgentSettings) => void;
  onReset: () => void;
};

const PRESETS: { label: string; baseUrl: string; model: string }[] = [
  { label: "OpenAI", baseUrl: "https://api.openai.com/v1", model: "gpt-4o-mini" },
  { label: "Ollama (本地)", baseUrl: "http://localhost:11434/v1", model: "qwen2.5:7b-instruct" },
  { label: "DeepSeek", baseUrl: "https://api.deepseek.com/v1", model: "deepseek-chat" },
];

const CORE_TOOLS: { tool: string; name: string; desc: string }[] = [
  { tool: "ffmpeg", name: "FFmpeg", desc: "视频转码引擎" },
  { tool: "magick", name: "ImageMagick", desc: "图片处理引擎" },
  { tool: "7z", name: "7-Zip", desc: "压缩与归档工具" },
];

const PLUGIN_META: Record<string, { name: string; desc: string }> = {
  pandoc: { name: "Pandoc", desc: "文档转换核心：支持 MD、HTML、DOCX、EPUB、TEX 等格式互转" },
  calibre: { name: "Calibre", desc: "电子书转换引擎：处理 PDF ↔ EPUB / MOBI / DOCX 等电子书格式" },
  libreoffice: { name: "LibreOffice", desc: "办公文档转换：支持 DOC、XLS、PPT、ODT 及 PDF 排版输出" },
};

export function SettingsModal({
  open,
  initialTab = "ai",
  settings,
  theme = "light",
  onToggleTheme,
  onClose,
  onSave,
  onReset,
}: SettingsModalProps) {
  const [draft, setDraft] = useState<AgentSettings>(settings);
  const [showKey, setShowKey] = useState(false);
  const [tab, setTab] = useState<"ai" | "plugins" | "mcp">(initialTab);

  useEffect(() => {
    if (open) {
      setDraft(settings);
      setShowKey(false);
      setTab(initialTab);
    }
  }, [open, settings, initialTab]);

  function update<K extends keyof AgentSettings>(key: K, value: AgentSettings[K]) {
    setDraft((prev) => ({ ...prev, [key]: value }));
  }

  function handleSave() {
    onSave({
      baseUrl: draft.baseUrl.trim(),
      apiKey: draft.apiKey.trim(),
      model: draft.model.trim(),
      temperature: clampTemperature(draft.temperature),
      mcpEnabled: draft.mcpEnabled,
      mcpPort: draft.mcpPort,
    });
  }

  function applyPreset(baseUrl: string, model: string) {
    setDraft((prev) => ({ ...prev, baseUrl, model }));
  }

  return (
    <AnimatePresence>
      {open && (
        <motion.div
          className="modal-backdrop"
          initial={{ opacity: 0 }}
          animate={{ opacity: 1 }}
          exit={{ opacity: 0 }}
          transition={{ duration: 0.15 }}
          onMouseDown={(event) => {
            if (event.target === event.currentTarget) onClose();
          }}
        >
          <motion.div
            className="modal"
            role="dialog"
            aria-modal="true"
            aria-label="设置"
            initial={{ opacity: 0, scale: 0.95, y: 8 }}
            animate={{ opacity: 1, scale: 1, y: 0 }}
            exit={{ opacity: 0, scale: 0.95, y: 8 }}
            transition={{ duration: 0.2, ease: "easeOut" }}
          >
        <header className="modal-head">
          <h2>设置</h2>
          <div className="settings-tabs">
            <button
              type="button"
              className={`settings-tab ${tab === "ai" ? "active" : ""}`}
              onClick={() => setTab("ai")}
            >
              AI 模型
            </button>
            <button
              type="button"
              className={`settings-tab ${tab === "plugins" ? "active" : ""}`}
              onClick={() => setTab("plugins")}
            >
              插件
            </button>
            <button
              type="button"
              className={`settings-tab ${tab === "mcp" ? "active" : ""}`}
              onClick={() => setTab("mcp")}
            >
              MCP 服务
            </button>
          </div>
          <button
            className="modal-close"
            type="button"
            aria-label="关闭"
            onClick={onClose}
          >
            <Icon name="close" />
          </button>
        </header>

        <div className="modal-body">
          <AnimatePresence mode="wait">
            {tab === "ai" ? (
              <motion.div
                key="ai"
                initial={{ opacity: 0, x: -8 }}
                animate={{ opacity: 1, x: 0 }}
                exit={{ opacity: 0, x: 8 }}
                transition={{ duration: 0.15 }}
              >
              {onToggleTheme ? (
                <div className="theme-toggle" onClick={onToggleTheme}>
                  <span className="theme-toggle-label">
                    <Icon name="spark" />
                    深色模式
                  </span>
                  <span
                    className={theme === "dark" ? "theme-toggle-switch on" : "theme-toggle-switch"}
                    role="switch"
                    aria-checked={theme === "dark"}
                    aria-label="切换深色模式"
                  />
                </div>
              ) : null}
              <section className="modal-section">
                <h3>AI 模型</h3>
            <p className="modal-section-hint">
              使用任何兼容 OpenAI Chat Completions 协议的服务（OpenAI / Ollama / DeepSeek / vLLM 等）。
            </p>

            <div className="modal-presets">
              {PRESETS.map((preset) => (
                <button
                  key={preset.label}
                  type="button"
                  className="modal-preset"
                  onClick={() => applyPreset(preset.baseUrl, preset.model)}
                >
                  {preset.label}
                </button>
              ))}
            </div>

            <label className="modal-field">
              <span>Base URL</span>
              <input
                value={draft.baseUrl}
                onChange={(event) => update("baseUrl", event.target.value)}
                placeholder="https://api.openai.com/v1"
                spellCheck={false}
              />
            </label>

            <label className="modal-field">
              <span>API Key</span>
              <div className="modal-secret-row">
                <input
                  type={showKey ? "text" : "password"}
                  value={draft.apiKey}
                  onChange={(event) => update("apiKey", event.target.value)}
                  placeholder="sk-... （本地 Ollama 可留空）"
                  spellCheck={false}
                  autoComplete="off"
                />
                <button
                  type="button"
                  className="button button-muted"
                  onClick={() => setShowKey((prev) => !prev)}
                >
                  {showKey ? "隐藏" : "显示"}
                </button>
              </div>
            </label>

            <label className="modal-field">
              <span>模型名</span>
              <input
                value={draft.model}
                onChange={(event) => update("model", event.target.value)}
                placeholder="gpt-4o-mini"
                spellCheck={false}
              />
            </label>

            <label className="modal-field">
              <span>采样温度（{draft.temperature.toFixed(2)}）</span>
              <input
                type="range"
                min={0}
                max={1}
                step={0.05}
                value={draft.temperature}
                onChange={(event) => update("temperature", Number(event.target.value))}
              />
              <small className="modal-field-hint">
                建议 0.10 ~ 0.20；越低越倾向于稳定地输出同一份命令。
              </small>
            </label>
          </section>

          <footer className="modal-foot">
            <button
              type="button"
              className="button button-muted"
              onClick={() => {
                onReset();
                setDraft(DEFAULT_AGENT_SETTINGS);
              }}
            >
              重置默认
            </button>
            <div className="modal-foot-actions">
              <button type="button" className="button button-muted" onClick={onClose}>
                取消
              </button>
              <button type="button" className="button button-primary" onClick={handleSave}>
                保存
              </button>
            </div>
          </footer>
          </motion.div>
          ) : tab === "plugins" ? (
            <motion.div
              key="plugins"
              initial={{ opacity: 0, x: -8 }}
              animate={{ opacity: 1, x: 0 }}
              exit={{ opacity: 0, x: 8 }}
              transition={{ duration: 0.15 }}
            >
              <PluginsTab />
            </motion.div>
          ) : (
            <motion.div
              key="mcp"
              initial={{ opacity: 0, x: -8 }}
              animate={{ opacity: 1, x: 0 }}
              exit={{ opacity: 0, x: 8 }}
              transition={{ duration: 0.15 }}
            >
              <section className="modal-section">
                <h3>Model Context Protocol (MCP) 服务</h3>
                <p className="modal-section-hint">
                  启用本地 MCP 服务以支持其它 AI 编程工具（如 Cursor, Windsurf, Codex）跨进程调用 ZuzuBunny 的文件转换能力。
                </p>

                <div className="theme-toggle" style={{ margin: "20px 0", cursor: "pointer" }} onClick={() => update("mcpEnabled", !draft.mcpEnabled)}>
                  <span className="theme-toggle-label">
                    <Icon name="settings" />
                    启用 MCP 服务
                  </span>
                  <span
                    className={draft.mcpEnabled ? "theme-toggle-switch on" : "theme-toggle-switch"}
                    role="switch"
                    aria-checked={draft.mcpEnabled}
                    aria-label="启用 MCP 服务"
                  />
                </div>

                <label className="modal-field">
                  <span>服务端口</span>
                  <input
                    type="number"
                    value={draft.mcpPort}
                    onChange={(event) => update("mcpPort", Math.max(1, Math.min(65535, Number(event.target.value) || 3015)))}
                    placeholder="3015"
                    disabled={!draft.mcpEnabled}
                    spellCheck={false}
                  />
                  <small className="modal-field-hint">
                    默认端口为 3015。若端口冲突，请更换为其它空闲端口。
                  </small>
                </label>

                {draft.mcpEnabled && (
                  <div style={{ marginTop: "24px", padding: "12px", background: "rgba(255,255,255,0.03)", borderRadius: "8px", border: "1px dashed rgba(255,255,255,0.08)" }}>
                    <p style={{ margin: 0, fontSize: "0.85rem", color: "var(--text-muted)" }}>
                      服务已就绪！您可以在浏览器中访问以下指南以查看详细配置说明：
                    </p>
                    <a 
                      href={`http://localhost:${draft.mcpPort}/mcp/doc`} 
                      target="_blank" 
                      rel="noopener noreferrer"
                      style={{ display: "inline-block", marginTop: "8px", color: "var(--primary-color)", fontSize: "0.9rem", fontWeight: 600, textDecoration: "none" }}
                    >
                      打开 MCP 配置与使用指南 &rarr;
                    </a>
                  </div>
                )}
              </section>

              <footer className="modal-foot">
                <button
                  type="button"
                  className="button button-muted"
                  onClick={() => {
                    onReset();
                    setDraft(DEFAULT_AGENT_SETTINGS);
                  }}
                >
                  重置默认
                </button>
                <div className="modal-foot-actions">
                  <button type="button" className="button button-muted" onClick={onClose}>
                    取消
                  </button>
                  <button type="button" className="button button-primary" onClick={handleSave}>
                    保存
                  </button>
                </div>
              </footer>
            </motion.div>
          )}
          </AnimatePresence>
        </div>
      </motion.div>
    </motion.div>
  )}
</AnimatePresence>
  );
}

function clampTemperature(value: number): number {
  if (Number.isNaN(value)) return DEFAULT_AGENT_SETTINGS.temperature;
  if (value < 0) return 0;
  if (value > 1) return 1;
  return Math.round(value * 100) / 100;
}

// ── 插件标签页 ──

function PluginsTab() {
  const [plugins, setPlugins] = useState<PluginInfo[]>([]);
  const [installing, setInstalling] = useState<string | null>(null);
  const [progress, setProgress] = useState<ZipProgress | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    invoke<PluginInfo[]>("get_plugins").then(setPlugins).catch(() => setPlugins([]));
  }, []);

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    listen<ZipProgress>("zip_progress", (event: { payload: ZipProgress }) => {
      setProgress(event.payload);
    }).then((fn) => { unlisten = fn; });
    return () => { unlisten?.(); };
  }, []);

  const refresh = useCallback(async () => {
    try { setPlugins(await invoke<PluginInfo[]>("get_plugins")); } catch { /* */ }
  }, []);

  const pluginStatus = (tool: string): PluginInfo["status"] =>
    plugins.find((p) => p.tool === tool)?.status ?? "notInstalled";

  const doInstall = async (tool: string, zipPath?: string) => {
    const zip = zipPath ?? await pickZip();
    if (!zip) return;
    setInstalling(tool);
    setError(null);
    setProgress({ progress: 0, message: "正在安装…" });
    try {
      await invoke<string>("install_plugin", { args: { zipPath: zip } });
      await refresh();
    } catch (err: any) {
      setError(err?.toString?.() ?? String(err));
    } finally {
      setInstalling(null);
      setProgress(null);
    }
  };

  const handleDrop = (tool: string, e: React.DragEvent) => {
    e.preventDefault();
    const file = e.dataTransfer.files[0];
    if (!file) return;
    const path = (file as any).path as string | undefined;
    if (!path) { setError("没有拿到文件路径。"); return; }
    if (!path.toLowerCase().endsWith(".zip")) { setError("请拖入 .zip 格式的插件包。"); return; }
    doInstall(tool, path);
  };

  const handleUninstall = async (tool: string) => {
    setError(null);
    try {
      await invoke("uninstall_plugin", { args: { tool } });
      await refresh();
    } catch (err: any) {
      setError(err?.toString?.() ?? String(err));
    }
  };

  return (
    <>
      <section className="modal-section">
        <h3>核心工具（已内置）</h3>
        <p className="modal-section-hint">这些工具随安装包一同分发，无需额外安装。</p>
        <div className="plugin-card-list">
          {CORE_TOOLS.map((tool) => (
            <div key={tool.tool} className="plugin-card core">
              <div className="plugin-card-header">
                <span className="plugin-dot core" />
                <span className="plugin-card-name">{tool.name}</span>
                <span className="plugin-card-tag core">已内置</span>
              </div>
              <div className="plugin-card-body">{tool.desc}</div>
            </div>
          ))}
        </div>
      </section>

      <section className="modal-section">
        <h3>可安装插件</h3>
        <p className="modal-section-hint">拖入 ZIP 插件包到对应卡片，或点击「安装」选择文件。</p>
        <div className="plugin-card-list">
          {Object.entries(PLUGIN_META).map(([key, meta]) => {
            const status = pluginStatus(key);
            const busy = installing === key;
            return (
              <div key={key} className={`plugin-card ${status}`}>
                <div className="plugin-card-header">
                  <span className={`plugin-dot ${status}`} />
                  <span className="plugin-card-name">{meta.name}</span>
                  <span className={`plugin-card-tag ${status}`}>
                    {busy ? "安装中…" : status === "installed" ? "已安装" : status === "corrupted" ? "已损坏" : "未安装"}
                  </span>
                </div>
                <div className="plugin-card-body">{meta.desc}</div>
                {busy ? (
                  <div className="plugin-progress-mini">
                    <div className="plugin-progress-track">
                      <div className="plugin-progress-fill" style={{ width: `${(progress?.progress ?? 0) * 100}%` }} />
                    </div>
                    <span className="plugin-progress-text">
                      {progress ? `${(progress.progress * 100).toFixed(0)}% ${progress.message}` : "准备中…"}
                    </span>
                  </div>
                ) : status === "installed" ? (
                  <div className="plugin-card-actions">
                    <button type="button" className="button button-muted" onClick={() => handleUninstall(key)}>卸载</button>
                  </div>
                ) : (
                  <div className="plugin-drop-zone" onDrop={(e) => handleDrop(key, e)} onDragOver={(e) => e.preventDefault()}>
                    <span className="plugin-drop-hint">拖入 ZIP 或点击选择文件</span>
                    <button type="button" className="button button-muted" onClick={() => doInstall(key)}>安装…</button>
                  </div>
                )}
              </div>
            );
          })}
        </div>
      </section>

      {error && <div className="plugin-error">{error}</div>}
    </>
  );
}

async function pickZip() {
  try {
    const picked = await openDialog({
      multiple: false, directory: false,
      title: "选择插件 ZIP 包",
      filters: [{ name: "ZIP", extensions: ["zip"] }],
    });
    return typeof picked === "string" ? picked : null;
  } catch { return null; }
}
