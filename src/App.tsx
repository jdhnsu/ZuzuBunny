import { useEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { AnimatePresence, motion } from "framer-motion";
import { AppRail } from "./components/AppRail";
import { ConverterPanel } from "./components/ConverterPanel";
import { PageHeader } from "./components/PageHeader";
import { SettingsModal } from "./components/SettingsModal";
import { ZuzuAiPanel } from "./components/ZuzuAiPanel";
import { tools } from "./data/tools";
import { useAgentSettings } from "./hooks/useAgentSettings";
import type {
  AppView,
  ToolCategory,
  ConvertStatus,
  ConversionOutput,
  SelectedFile,
} from "./types";
import "./App.css";

const THEME_KEY = "zuzubunny:theme";

const VIEW_ORDER: AppView[] = ["home", "video", "image", "document", "archive"];

const pageVariants = {
  enter: (dir: number) => ({
    x: dir === 0 ? 0 : dir > 0 ? 32 : -32,
    opacity: 0,
  }),
  center: { x: 0, opacity: 1 },
  exit: (dir: number) => ({
    x: dir === 0 ? 0 : dir > 0 ? -32 : 32,
    opacity: 0,
  }),
};

function saveTheme(theme: "light" | "dark") {
  try { localStorage.setItem(THEME_KEY, theme); } catch { /* noop */ }
}

function App() {
  const [view, setView] = useState<AppView>("home");
  const [selectedTool, setSelectedTool] = useState<ToolCategory>("video");
  const [selectedFile, setSelectedFile] = useState<SelectedFile | null>(null);
  const [status, setStatus] = useState<ConvertStatus>("idle");
  const [message, setMessage] = useState("拖入文件或点击拖放区选择文件。");
  const [lastOutput, setLastOutput] = useState<ConversionOutput | null>(null);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [theme, setTheme] = useState<"light" | "dark">("light");
  const { settings, update, reset } = useAgentSettings();
  const prevViewRef = useRef<AppView>("home");

  useEffect(() => {
    invoke<string>("get_initial_theme").then((t) => {
      if (t === "dark" || t === "light") {
        setTheme(t);
        saveTheme(t);
      }
    }).catch(() => {});
  }, []);

  useEffect(() => {
    document.documentElement.dataset.theme = theme;
    invoke("set_theme", { theme }).catch(() => {});
  }, [theme]);

  useEffect(() => {
    if (settings) {
      invoke("save_mcp_config", {
        config: {
          enabled: settings.mcpEnabled,
          port: settings.mcpPort,
        }
      }).catch((err) => {
        console.error("Failed to sync MCP settings to backend:", err);
      });
    }
  }, [settings.mcpEnabled, settings.mcpPort]);

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    listen<string>("theme-changed", (event) => {
      const t = event.payload as "light" | "dark";
      setTheme(t);
      saveTheme(t);
    }).then((fn) => { unlisten = fn; });
    return () => { unlisten?.(); };
  }, []);

  function toggleTheme() {
    setTheme((prev) => {
      const next = prev === "light" ? "dark" : "light";
      saveTheme(next);
      return next;
    });
  }

  const tool = useMemo(
    () => tools.find((item) => item.id === selectedTool) ?? tools[0],
    [selectedTool],
  );

  function handleSelectView(nextView: AppView) {
    prevViewRef.current = view;
    setView(nextView);
    if (nextView !== "home") {
      setSelectedTool(nextView);
      setSelectedFile(null);
      setStatus("idle");
      setMessage("拖入文件或点击拖放区选择文件。");
      setLastOutput(null);
    }
  }

  function openSettingsAi() {
    setSettingsOpen(true);
  }

  const currIdx = VIEW_ORDER.indexOf(view);
  const prevIdx =
    prevViewRef.current === view
      ? currIdx
      : VIEW_ORDER.indexOf(prevViewRef.current);
  const direction = currIdx > prevIdx ? 1 : currIdx < prevIdx ? -1 : 0;

  return (
    <main className="app-shell">
      <AppRail
        tools={tools}
        view={view}
        onSelectView={handleSelectView}
        onOpenSettings={openSettingsAi}
      />
      <section className="workspace">
        <AnimatePresence mode="wait" custom={direction}>
          {view === "home" ? (
            <motion.div
              key="home"
              custom={direction}
              variants={pageVariants}
              initial="enter"
              animate="center"
              exit="exit"
              transition={{ duration: 0.25, ease: [0.25, 0.1, 0.25, 1] }}
              style={{ display: "flex", flexDirection: "column", minHeight: 0 }}
            >
              <ZuzuAiPanel
                settings={settings}
                onOpenSettings={openSettingsAi}
              />
            </motion.div>
          ) : (
            <motion.div
              key={view}
              custom={direction}
              variants={pageVariants}
              initial="enter"
              animate="center"
              exit="exit"
              transition={{ duration: 0.25, ease: [0.25, 0.1, 0.25, 1] }}
              style={{ display: "flex", flexDirection: "column", minHeight: 0 }}
            >
              <PageHeader />
              <ConverterPanel
                tool={tool}
                selectedFile={selectedFile}
                status={status}
                message={message}
                lastOutput={lastOutput}
                onFileSelected={setSelectedFile}
                onStatusChange={setStatus}
                onMessageChange={setMessage}
                onOutput={setLastOutput}
              />
            </motion.div>
          )}
        </AnimatePresence>
      </section>
      <SettingsModal
        open={settingsOpen}
        settings={settings}
        theme={theme}
        onToggleTheme={toggleTheme}
        onClose={() => setSettingsOpen(false)}
        onSave={(next) => {
          update(next);
          invoke("save_mcp_config", {
            config: {
              enabled: next.mcpEnabled,
              port: next.mcpPort,
            }
          }).catch((err) => {
            console.error("Failed to save MCP config:", err);
          });
          setSettingsOpen(false);
        }}
        onReset={reset}
      />
    </main>
  );
}

export default App;
