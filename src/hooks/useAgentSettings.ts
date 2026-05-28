import { useCallback, useEffect, useState } from "react";
import { DEFAULT_AGENT_SETTINGS, type AgentSettings } from "../types";

const STORAGE_KEY = "zuzubunny.agentSettings.v1";

function readFromStorage(): AgentSettings {
  if (typeof window === "undefined") {
    return DEFAULT_AGENT_SETTINGS;
  }
  try {
    const raw = window.localStorage.getItem(STORAGE_KEY);
    if (!raw) {
      return DEFAULT_AGENT_SETTINGS;
    }
    const parsed = JSON.parse(raw) as Partial<AgentSettings>;
    return {
      baseUrl: parsed.baseUrl ?? DEFAULT_AGENT_SETTINGS.baseUrl,
      apiKey: parsed.apiKey ?? DEFAULT_AGENT_SETTINGS.apiKey,
      model: parsed.model ?? DEFAULT_AGENT_SETTINGS.model,
      temperature:
        typeof parsed.temperature === "number"
          ? parsed.temperature
          : DEFAULT_AGENT_SETTINGS.temperature,
      mcpEnabled: parsed.mcpEnabled ?? DEFAULT_AGENT_SETTINGS.mcpEnabled,
      mcpPort: parsed.mcpPort ?? DEFAULT_AGENT_SETTINGS.mcpPort,
    };
  } catch {
    return DEFAULT_AGENT_SETTINGS;
  }
}

export function useAgentSettings() {
  const [settings, setSettings] = useState<AgentSettings>(readFromStorage);

  useEffect(() => {
    try {
      window.localStorage.setItem(STORAGE_KEY, JSON.stringify(settings));
    } catch {
      /* ignore quota / privacy errors */
    }
  }, [settings]);

  const update = useCallback((patch: Partial<AgentSettings>) => {
    setSettings((prev) => ({ ...prev, ...patch }));
  }, []);

  const reset = useCallback(() => {
    setSettings(DEFAULT_AGENT_SETTINGS);
  }, []);

  return { settings, update, reset };
}
