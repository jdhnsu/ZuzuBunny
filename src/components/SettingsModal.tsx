import { useEffect, useState } from "react";
import { Icon } from "./Icon";
import { DEFAULT_AGENT_SETTINGS, type AgentSettings } from "../types";

type SettingsModalProps = {
  open: boolean;
  settings: AgentSettings;
  onClose: () => void;
  onSave: (settings: AgentSettings) => void;
  onReset: () => void;
};

const PRESETS: { label: string; baseUrl: string; model: string }[] = [
  { label: "OpenAI", baseUrl: "https://api.openai.com/v1", model: "gpt-4o-mini" },
  { label: "Ollama (本地)", baseUrl: "http://localhost:11434/v1", model: "qwen2.5:7b-instruct" },
  { label: "DeepSeek", baseUrl: "https://api.deepseek.com/v1", model: "deepseek-chat" },
];

export function SettingsModal({
  open,
  settings,
  onClose,
  onSave,
  onReset,
}: SettingsModalProps) {
  const [draft, setDraft] = useState<AgentSettings>(settings);
  const [showKey, setShowKey] = useState(false);

  useEffect(() => {
    if (open) {
      setDraft(settings);
      setShowKey(false);
    }
  }, [open, settings]);

  if (!open) return null;

  function update<K extends keyof AgentSettings>(key: K, value: AgentSettings[K]) {
    setDraft((prev) => ({ ...prev, [key]: value }));
  }

  function handleSave() {
    onSave({
      baseUrl: draft.baseUrl.trim(),
      apiKey: draft.apiKey.trim(),
      model: draft.model.trim(),
      temperature: clampTemperature(draft.temperature),
    });
  }

  function applyPreset(baseUrl: string, model: string) {
    setDraft((prev) => ({ ...prev, baseUrl, model }));
  }

  return (
    <div
      className="modal-backdrop"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) onClose();
      }}
    >
      <div className="modal" role="dialog" aria-modal="true" aria-label="设置">
        <header className="modal-head">
          <h2>设置</h2>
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
        </div>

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
      </div>
    </div>
  );
}

function clampTemperature(value: number): number {
  if (Number.isNaN(value)) return DEFAULT_AGENT_SETTINGS.temperature;
  if (value < 0) return 0;
  if (value > 1) return 1;
  return value;
}
