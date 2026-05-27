import { useMemo, useState } from "react";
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

function App() {
  const [view, setView] = useState<AppView>("home");
  const [selectedTool, setSelectedTool] = useState<ToolCategory>("video");
  const [selectedFile, setSelectedFile] = useState<SelectedFile | null>(null);
  const [status, setStatus] = useState<ConvertStatus>("idle");
  const [message, setMessage] = useState("拖入文件或点击拖放区选择文件。");
  const [lastOutput, setLastOutput] = useState<ConversionOutput | null>(null);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const { settings, update, reset } = useAgentSettings();

  const tool = useMemo(
    () => tools.find((item) => item.id === selectedTool) ?? tools[0],
    [selectedTool],
  );

  function handleSelectView(nextView: AppView) {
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

  return (
    <main className="app-shell">
      <AppRail
        tools={tools}
        view={view}
        onSelectView={handleSelectView}
        onOpenSettings={openSettingsAi}
      />
      <section className="workspace">
        {view === "home" ? (
          <ZuzuAiPanel
            settings={settings}
            onOpenSettings={openSettingsAi}
          />
        ) : (
          <>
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
          </>
        )}
      </section>
      <SettingsModal
        open={settingsOpen}
        settings={settings}
        onClose={() => setSettingsOpen(false)}
        onSave={(next) => {
          update(next);
          setSettingsOpen(false);
        }}
        onReset={reset}
      />
    </main>
  );
}

export default App;
