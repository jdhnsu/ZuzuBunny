import { useMemo, useState } from "react";
import { Channel, invoke } from "@tauri-apps/api/core";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { Icon } from "./Icon";
import type {
  ConversionOutput,
  ConvertStatus,
  ProgressUpdate,
  SelectedFile,
  ToolItem,
} from "../types";

type ConverterPanelProps = {
  tool: ToolItem;
  selectedFile: SelectedFile | null;
  status: ConvertStatus;
  message: string;
  lastOutput: ConversionOutput | null;
  onFileSelected: (file: SelectedFile | null) => void;
  onStatusChange: (status: ConvertStatus) => void;
  onMessageChange: (message: string) => void;
  onOutput: (output: ConversionOutput | null) => void;
};

type ConvertFileResponse = ConversionOutput;

export function ConverterPanel({
  tool,
  selectedFile,
  status,
  message,
  lastOutput,
  onFileSelected,
  onStatusChange,
  onMessageChange,
  onOutput,
}: ConverterPanelProps) {
  const [selectedFormat, setSelectedFormat] = useState(tool.formats[0]);
  const [inputFormat, setInputFormat] = useState("auto");
  const [outputDir, setOutputDir] = useState<string | null>(null);
  const [progress, setProgress] = useState<ProgressUpdate | null>(null);

  const outputPath = useMemo(
    () => (selectedFile ? buildOutputPath(selectedFile.path, selectedFormat, outputDir) : ""),
    [selectedFile, selectedFormat, outputDir],
  );

  function handleDrop(event: React.DragEvent<HTMLButtonElement>) {
    event.preventDefault();
    const file = event.dataTransfer.files.item(0);
    const path = getTauriFilePath(file);

    if (!file || !path) {
      onStatusChange("error");
      onMessageChange("没有拿到文件路径。请在 Tauri 窗口中拖入本地文件。");
      return;
    }

    applySelectedFile({ path, name: file.name });
  }

  function applySelectedFile(file: SelectedFile) {
    onFileSelected(file);
    onOutput(null);
    onStatusChange("ready");
    onMessageChange(`已选择：${file.name}`);
  }

  async function handleBrowseFile() {
    try {
      const picked = await openDialog({
        multiple: false,
        directory: false,
        title: "选择要转换的文件",
      });
      if (typeof picked !== "string") {
        return;
      }
      applySelectedFile({ path: picked, name: basename(picked) });
    } catch (error) {
      onStatusChange("error");
      onMessageChange(formatError(error));
    }
  }

  async function handleBrowseOutputDir() {
    try {
      const picked = await openDialog({
        multiple: false,
        directory: true,
        title: "选择输出文件夹",
      });
      if (typeof picked !== "string") {
        return;
      }
      setOutputDir(picked);
    } catch (error) {
      onStatusChange("error");
      onMessageChange(formatError(error));
    }
  }

  async function handleConvert() {
    if (!selectedFile) {
      onStatusChange("error");
      onMessageChange("请先选择或拖入一个本地文件。");
      return;
    }

    if (!outputPath) {
      onStatusChange("error");
      onMessageChange("无法确定输出路径。");
      return;
    }

    onStatusChange("converting");
    onMessageChange("正在转换");
    onOutput(null);
    setProgress({ stage: "starting", progress: 0, message: "准备中" });

    const channel = new Channel<ProgressUpdate>();
    channel.onmessage = (update) => {
      setProgress(update);
    };

    try {
      const output = await invoke<ConvertFileResponse>("convert_file", {
        args: {
          inputPath: selectedFile.path,
          outputPath,
          targetFormat: selectedFormat.toLowerCase(),
          options: {},
        },
        onProgress: channel,
      });

      onOutput(output);
      onStatusChange("success");
      onMessageChange(`转换完成：${basename(output.outputPath)}`);
      setProgress({ stage: "finishing", progress: 1, message: "完成" });
    } catch (error) {
      onStatusChange("error");
      onMessageChange(formatError(error));
      setProgress(null);
    }
  }

  async function handleReveal() {
    if (!lastOutput?.outputPath) {
      return;
    }
    try {
      await revealItemInDir(lastOutput.outputPath);
    } catch (error) {
      onStatusChange("error");
      onMessageChange(formatError(error));
    }
  }

  const outputPathDisplay = outputPath || "选择文件后自动填充";

  return (
    <>
      <section className="main-panel" aria-label={tool.title}>
        <PanelTitle tool={tool} />
        <DropArea
          selectedFile={selectedFile}
          status={status}
          onDrop={handleDrop}
          onBrowse={handleBrowseFile}
        />
        <FormatStrip
          formats={tool.formats}
          selectedFormat={selectedFormat}
          onSelectFormat={setSelectedFormat}
        />
        <ConversionFields
          formats={tool.formats}
          inputFormat={inputFormat}
          selectedFormat={selectedFormat}
          outputPath={outputPathDisplay}
          onInputFormatChange={setInputFormat}
          onOutputFormatChange={setSelectedFormat}
          onBrowseOutputDir={handleBrowseOutputDir}
        />
        <footer className="actions">
          <button
            className="button button-muted button-with-icon"
            type="button"
            onClick={handleBrowseFile}
          >
            <Icon name="folder" />
            选择文件
          </button>
          <button
            className="button button-primary button-with-icon"
            disabled={status === "converting" || !selectedFile}
            onClick={handleConvert}
            type="button"
          >
            {status === "converting" ? "转换中" : "开始转换"}
            <Icon name="play" />
          </button>
        </footer>
      </section>
      <StatusPanel
        tool={tool}
        status={status}
        message={message}
        output={lastOutput}
        progress={progress}
        sourceFormat={selectedFile ? fileExtension(selectedFile.name) : null}
        targetFormat={selectedFormat}
        onReveal={handleReveal}
      />
    </>
  );
}

function PanelTitle({ tool }: { tool: ToolItem }) {
  return (
    <div className="panel-title">
      <div className="panel-icon">
        <Icon name={tool.id} />
      </div>
      <div>
        <h2>{tool.title}</h2>
        <p>{tool.description}</p>
      </div>
    </div>
  );
}

function DropArea({
  selectedFile,
  status,
  onDrop,
  onBrowse,
}: {
  selectedFile: SelectedFile | null;
  status: ConvertStatus;
  onDrop: (event: React.DragEvent<HTMLButtonElement>) => void;
  onBrowse: () => void;
}) {
  return (
    <button
      className={status === "ready" || status === "success" ? "drop-area has-file" : "drop-area"}
      onClick={onBrowse}
      onDragOver={(event) => event.preventDefault()}
      onDrop={onDrop}
      type="button"
    >
      <span className="drop-glyph">
        <Icon name="folder" />
      </span>
      <strong>{selectedFile ? selectedFile.name : "拖入文件或点击选择"}</strong>
      <span>{selectedFile ? selectedFile.path : "支持从文件管理器拖入，或点击此区域浏览"}</span>
    </button>
  );
}

function FormatStrip({
  formats,
  selectedFormat,
  onSelectFormat,
}: {
  formats: string[];
  selectedFormat: string;
  onSelectFormat: (format: string) => void;
}) {
  return (
    <div className="format-strip" aria-label="格式选择">
      {formats.map((format) => (
        <button
          key={format}
          className={format === selectedFormat ? "format-chip selected" : "format-chip"}
          onClick={() => onSelectFormat(format)}
          type="button"
        >
          {format}
        </button>
      ))}
    </div>
  );
}

function ConversionFields({
  formats,
  inputFormat,
  selectedFormat,
  outputPath,
  onInputFormatChange,
  onOutputFormatChange,
  onBrowseOutputDir,
}: {
  formats: string[];
  inputFormat: string;
  selectedFormat: string;
  outputPath: string;
  onInputFormatChange: (format: string) => void;
  onOutputFormatChange: (format: string) => void;
  onBrowseOutputDir: () => void;
}) {
  return (
    <fieldset className="settings-row">
      <legend>转换设置</legend>
      <label className="field">
        <span>输入格式</span>
        <select value={inputFormat} onChange={(event) => onInputFormatChange(event.target.value)}>
          <option value="auto">自动检测</option>
          {formats.map((format) => (
            <option key={format} value={format.toLowerCase()}>
              {format}
            </option>
          ))}
        </select>
      </label>
      <label className="field">
        <span>输出格式</span>
        <select value={selectedFormat} onChange={(event) => onOutputFormatChange(event.target.value)}>
          {formats.map((format) => (
            <option key={format} value={format}>
              {format}
            </option>
          ))}
        </select>
      </label>
      <label className="field folder-field">
        <span>输出位置</span>
        <div className="path-input">
          <input value={outputPath} readOnly />
          <button aria-label="选择输出位置" type="button" onClick={onBrowseOutputDir}>
            <Icon name="openFolder" />
          </button>
        </div>
      </label>
    </fieldset>
  );
}

function StatusPanel({
  tool,
  status,
  message,
  output,
  progress,
  sourceFormat,
  targetFormat,
  onReveal,
}: {
  tool: ToolItem;
  status: ConvertStatus;
  message: string;
  output: ConversionOutput | null;
  progress: ProgressUpdate | null;
  sourceFormat: string | null;
  targetFormat: string;
  onReveal: () => void;
}) {
  if (status === "converting" && progress) {
    return (
      <section className="status-panel progress-panel" aria-label="转换进度">
        <ProgressCard
          progress={progress}
          sourceFormat={sourceFormat}
          targetFormat={targetFormat}
        />
      </section>
    );
  }

  const title = {
    idle: tool.id === "video" ? "FFmpeg 引擎就绪" : "转换引擎就绪",
    ready: "文件已就绪",
    converting: "正在转换",
    success: "转换完成",
    error: "需要处理",
  }[status];

  const detail = output
    ? `${message} · 耗时 ${formatDuration(output.durationMs)}`
    : message;

  return (
    <section className="status-panel" aria-label="系统状态">
      <div className={`status-item ${status}`}>
        <span className={`status-icon ${status}`}>
          <Icon name={status === "error" ? "settings" : "check"} />
        </span>
        <div className="status-body">
          <h3>{title}</h3>
          <p>{detail}</p>
        </div>
        {status === "success" && output ? (
          <button
            className="button button-muted button-with-icon"
            type="button"
            onClick={onReveal}
          >
            <Icon name="openFolder" />
            打开所在文件夹
          </button>
        ) : null}
      </div>
    </section>
  );
}

function ProgressCard({
  progress,
  sourceFormat,
  targetFormat,
}: {
  progress: ProgressUpdate;
  sourceFormat: string | null;
  targetFormat: string;
}) {
  const percent = progress.progress !== null ? Math.round(progress.progress * 100) : null;
  const determinate = percent !== null;
  const activity = progress.message ?? (progress.stage === "finishing" ? "收尾中" : "处理中");
  const fromLabel = sourceFormat ? sourceFormat.toUpperCase() : "—";
  const toLabel = targetFormat.toUpperCase();

  return (
    <article className="progress-card">
      <header className="progress-card-head">
        <div className="progress-card-title">
          <span className="progress-spinner" aria-hidden />
          <div>
            <h3>正在转换</h3>
            <p>
              <span className="progress-format">{fromLabel}</span>
              <span className="progress-arrow" aria-hidden>
                →
              </span>
              <span className="progress-format">{toLabel}</span>
            </p>
          </div>
        </div>
        <div className="progress-card-percent" aria-live="polite">
          {determinate ? (
            <>
              <span className="progress-percent-value">{percent}</span>
              <small>%</small>
            </>
          ) : (
            <span className="progress-percent-indeterminate">运行中</span>
          )}
        </div>
      </header>
      <div
        className="progress-bar-shell"
        role="progressbar"
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={determinate ? percent ?? undefined : undefined}
      >
        <div
          className={determinate ? "progress-fill" : "progress-fill progress-fill-indeterminate"}
          style={determinate ? { width: `${percent}%` } : undefined}
        />
      </div>
      <footer className="progress-card-foot">
        <span className="progress-activity" title={activity}>
          {activity}
        </span>
        <ProgressStages stage={progress.stage} />
      </footer>
    </article>
  );
}

function ProgressStages({ stage }: { stage: ProgressUpdate["stage"] }) {
  const stages: { id: ProgressUpdate["stage"]; label: string }[] = [
    { id: "starting", label: "准备" },
    { id: "running", label: "处理" },
    { id: "finishing", label: "完成" },
  ];
  const activeIndex = stages.findIndex((s) => s.id === stage);

  return (
    <ol className="progress-stages" aria-label="阶段">
      {stages.map((s, i) => {
        const state =
          i < activeIndex ? "done" : i === activeIndex ? "active" : "pending";
        return (
          <li key={s.id} className={`progress-stage progress-stage-${state}`}>
            <span className="progress-stage-dot" aria-hidden />
            <span className="progress-stage-label">{s.label}</span>
          </li>
        );
      })}
    </ol>
  );
}

function getTauriFilePath(file: File | null): string | null {
  if (!file) {
    return null;
  }

  return (
    (file as File & { path?: string }).path ??
    (file as File & { webkitRelativePath?: string }).webkitRelativePath ??
    null
  );
}

function buildOutputPath(inputPath: string, format: string, outputDir: string | null): string {
  const normalizedFormat = format.toLowerCase();
  const separator = inputPath.includes("\\") ? "\\" : "/";
  const lastSlash = Math.max(inputPath.lastIndexOf("\\"), inputPath.lastIndexOf("/"));
  const dotIndex = inputPath.lastIndexOf(".");
  const fileNameStart = lastSlash + 1;
  const extensionStart = dotIndex > lastSlash ? dotIndex : inputPath.length;
  const stem = inputPath.slice(fileNameStart, extensionStart);
  const dir = outputDir ?? inputPath.slice(0, lastSlash);

  if (!dir) {
    return `${stem}.${normalizedFormat}`;
  }

  const dirSeparator = dir.endsWith("\\") || dir.endsWith("/") ? "" : separator;
  return `${dir}${dirSeparator}${stem}.${normalizedFormat}`;
}

function basename(path: string): string {
  const separatorIndex = Math.max(path.lastIndexOf("\\"), path.lastIndexOf("/"));
  return path.slice(separatorIndex + 1);
}

function fileExtension(name: string): string | null {
  const dot = name.lastIndexOf(".");
  if (dot <= 0 || dot === name.length - 1) {
    return null;
  }
  return name.slice(dot + 1);
}

function formatDuration(ms: number): string {
  if (ms < 1000) return `${ms} ms`;
  const seconds = ms / 1000;
  if (seconds < 60) return `${seconds.toFixed(seconds < 10 ? 2 : 1)} s`;
  const m = Math.floor(seconds / 60);
  const s = Math.round(seconds % 60);
  return `${m}:${s.toString().padStart(2, "0")}`;
}

function formatError(error: unknown): string {
  if (typeof error === "string") {
    return error;
  }

  if (error && typeof error === "object") {
    const maybe = error as { kind?: string; detail?: unknown; message?: string };
    if (typeof maybe.message === "string") {
      return maybe.message;
    }
    if (maybe.kind) {
      const detail = describeErrorDetail(maybe.detail);
      return detail ? `${maybe.kind}: ${detail}` : maybe.kind;
    }
    const serialized = JSON.stringify(error);
    return serialized === "{}" ? "转换失败，请检查文件格式和工具状态。" : serialized;
  }

  return "转换失败，请检查文件格式和工具状态。";
}

function describeErrorDetail(detail: unknown): string {
  if (!detail) return "";
  if (typeof detail === "string") return detail;
  if (typeof detail !== "object") return String(detail);

  const obj = detail as Record<string, unknown>;
  if (typeof obj.path === "string") return obj.path;
  if (typeof obj.message === "string") return obj.message;
  if (typeof obj.stderr === "string" && obj.stderr.trim()) return obj.stderr;
  if (typeof obj.inputFormat === "string" && typeof obj.outputFormat === "string") {
    return `${obj.inputFormat} → ${obj.outputFormat}`;
  }
  return JSON.stringify(detail);
}
