import { useMemo, useRef, useState, useEffect } from "react";
import { Channel, invoke } from "@tauri-apps/api/core";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import type { DragDropEvent } from "@tauri-apps/api/webview";
import { AnimatePresence, LayoutGroup, motion } from "framer-motion";
import { Icon } from "./Icon";
import type {
  ConversionOutput,
  ConvertMode,
  ConvertStatus,
  ProgressUpdate,
  SelectedFile,
  ToolItem,
  BatchProgress,
  BatchItemResult,
  PreviewBatchResult,
  BatchConvertTask,
} from "../types";

type LogEntry = {
  id: string;
  elapsed: number;
  message: string;
  stage: ProgressUpdate["stage"];
};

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

const panelStaggerContainer = {
  hidden: {},
  visible: {
    transition: { staggerChildren: 0.06, delayChildren: 0.12 },
  },
};

const panelStaggerItem = {
  hidden: { opacity: 0, y: 12 },
  visible: {
    opacity: 1,
    y: 0,
    transition: { type: "spring" as const, stiffness: 450, damping: 30 },
  },
};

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
  const [convertMode, setConvertMode] = useState<ConvertMode>("single");
  const [selectedFormat, setSelectedFormat] = useState(tool.formats[0]);
  const [inputFormat, setInputFormat] = useState("auto");
  const [outputDir, setOutputDir] = useState<string | null>(null);
  const [progress, setProgress] = useState<ProgressUpdate | null>(null);
  const [logBuffer, setLogBuffer] = useState<LogEntry[]>([]);

  const [batchDir, setBatchDir] = useState<string | null>(null);
  const [sourceFormat, setSourceFormat] = useState(tool.formats[0]);
  const [previewResult, setPreviewResult] = useState<PreviewBatchResult | null>(null);
  const [showConfirmModal, setShowConfirmModal] = useState(false);
  const [batchProgress, setBatchProgress] = useState<BatchProgress | null>(null);
  const [batchResults, setBatchResults] = useState<BatchItemResult[] | null>(null);
  const [batchOutDir, setBatchOutDir] = useState<string | null>(null);

  const outputPath = useMemo(
    () => (selectedFile ? buildOutputPath(selectedFile.path, selectedFormat, outputDir) : ""),
    [selectedFile, selectedFormat, outputDir],
  );

  // ── Tauri 2 native drag-drop ──
  // Tauri 2 intercepts all OS-level drag-drop via onDragDropEvent.
  // HTML5 drag events (onDragOver / onDrop) do NOT fire in the webview
  // when dragDropEnabled is true (the default).  We must use the
  // native event + hit-test the drop-area element rect for targeting.
  const dropAreaElRef = useRef<HTMLElement | null>(null);
  const [isDragOverArea, setIsDragOverArea] = useState(false);

  /** Convert physical coordinates to CSS-pixel coordinates for hit-testing. */
  function physicalToCss(physical: { x: number; y: number }) {
    const dpr = window.devicePixelRatio || 1;
    return { x: physical.x / dpr, y: physical.y / dpr };
  }

  function hitTestDropArea(pos: { x: number; y: number }): boolean {
    const el = dropAreaElRef.current;
    if (!el) return false;
    const rect = el.getBoundingClientRect();
    return pos.x >= rect.left && pos.x <= rect.right && pos.y >= rect.top && pos.y <= rect.bottom;
  }

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    getCurrentWebview().onDragDropEvent((event: DragDropEvent) => {
      const { payload } = event;
      const cssPos = physicalToCss(payload.position);

      switch (payload.type) {
        case "enter":
          setIsDragOverArea(hitTestDropArea(cssPos));
          break;
        case "over":
          setIsDragOverArea(hitTestDropArea(cssPos));
          break;
        case "leave":
          setIsDragOverArea(false);
          break;
        case "drop": {
          setIsDragOverArea(false);
          if (hitTestDropArea(cssPos) && payload.paths.length > 0) {
            const path = payload.paths[0];
            if (convertMode === "single") {
              applySelectedFile({ path, name: basename(path) });
            } else {
              setBatchDir(path);
              setPreviewResult(null);
              onStatusChange("ready");
              onMessageChange(`已选择文件夹：${basename(path)}`);
            }
          }
          break;
        }
      }
    }).then((fn) => { unlisten = fn; });
    return () => { unlisten?.(); };
  }, [convertMode]);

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

  async function handleBrowseBatchDir() {
    try {
      const picked = await openDialog({
        multiple: false,
        directory: true,
        title: "选择包含源文件的文件夹",
      });
      if (typeof picked !== "string") {
        return;
      }
      setBatchDir(picked);
      setPreviewResult(null);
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
    setLogBuffer([]);

    const startTime = Date.now();
    const channel = new Channel<ProgressUpdate>();
    channel.onmessage = (update) => {
      setProgress(update);
      setLogBuffer((prev) => {
        const entry: LogEntry = {
          id: crypto.randomUUID(),
          elapsed: Date.now() - startTime,
          message: update.message ?? (update.stage === "starting" ? "初始化" : update.stage === "finishing" ? "收尾" : "处理中"),
          stage: update.stage,
        };
        const next = [...prev, entry];
        return next.length > 24 ? next.slice(-24) : next;
      });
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

  async function handlePreview() {
    if (!batchDir) {
      onStatusChange("error");
      onMessageChange("请先选择文件夹。");
      return;
    }

    onStatusChange("converting");
    onMessageChange("正在扫描...");

    try {
      const result = await invoke<PreviewBatchResult>("preview_batch", {
        args: {
          directory: batchDir,
          sourceFormat: sourceFormat.toLowerCase(),
          targetFormat: selectedFormat.toLowerCase(),
        },
      });

      setPreviewResult(result);
      onStatusChange("ready");
      setShowConfirmModal(true);
      onMessageChange(`找到 ${result.totalCount} 个 .${result.sourceFormat} 文件`);
    } catch (error) {
      onStatusChange("error");
      onMessageChange(formatError(error));
    }
  }

  async function handleBatchConvert(checkedPaths: Set<string>, outDir: string) {
    if (!previewResult) return;
    const selected = previewResult.files.filter((f) => checkedPaths.has(f.inputPath));
    if (selected.length === 0) {
      onStatusChange("error");
      onMessageChange("没有选中任何文件。");
      return;
    }

    setShowConfirmModal(false);
    onStatusChange("converting");
    onMessageChange("批量转换中...");
    setBatchProgress(null);
    setBatchResults(null);
    setBatchOutDir(outDir);

    const tasks: BatchConvertTask[] = selected.map((f, i) => ({
      index: i,
      inputPath: f.inputPath,
      outputPath: buildOutputPath(f.inputPath, previewResult.targetFormat, outDir),
    }));

    const channel = new Channel<BatchProgress>();
    channel.onmessage = (update) => {
      setBatchProgress(update);
    };

    try {
      const results = await invoke<BatchItemResult[]>("convert_batch", {
        args: {
          files: tasks,
          outDir,
          targetFormat: previewResult.targetFormat,
          options: {},
          max_concurrency: 4,
        },
        onProgress: channel,
      });

      setBatchProgress(null);
      setBatchResults(results);
      onStatusChange("success");
      onMessageChange(`完成：${results.filter((r) => r.success).length} 成功，${results.filter((r) => !r.success).length} 失败`);
    } catch (error) {
      onStatusChange("error");
      onMessageChange(formatError(error));
      setBatchProgress(null);
    }
  }

  async function handleReveal() {
    if (lastOutput?.outputPath) {
      try {
        await revealItemInDir(lastOutput.outputPath);
      } catch (error) {
        onStatusChange("error");
        onMessageChange(formatError(error));
      }
    }
  }

  async function handleRevealBatch() {
    if (batchOutDir) {
      try {
        await revealItemInDir(batchOutDir);
      } catch (error) {
        onStatusChange("error");
        onMessageChange(formatError(error));
      }
    }
  }

  const outputPathDisplay = outputPath || "选择文件后自动填充";

  return (
    <>
      <motion.section
        className="main-panel"
        aria-label={tool.title}
        variants={panelStaggerContainer}
        initial="hidden"
        animate="visible"
      >
        <motion.div variants={panelStaggerItem}>
          <PanelTitle tool={tool} />
        </motion.div>
        {convertMode === "single" ? (
          <>
            <motion.div variants={panelStaggerItem}>
              <DropArea
                selectedFile={selectedFile}
                status={status}
                isDragOver={isDragOverArea}
                setRef={(el) => { dropAreaElRef.current = el; }}
                onBrowse={handleBrowseFile}
              />
            </motion.div>
            <motion.div variants={panelStaggerItem}>
              <FormatStrip
                formats={tool.formats}
                selectedFormat={selectedFormat}
                onSelectFormat={setSelectedFormat}
              />
            </motion.div>
            <motion.div variants={panelStaggerItem}>
              <ConversionFields
                formats={tool.formats}
                inputFormat={inputFormat}
                selectedFormat={selectedFormat}
                outputPath={outputPathDisplay}
                onInputFormatChange={setInputFormat}
                onOutputFormatChange={setSelectedFormat}
                onBrowseOutputDir={handleBrowseOutputDir}
              />
            </motion.div>
            <motion.div variants={panelStaggerItem}>
              <footer className="actions actions-split">
              <button
                className="button button-muted button-with-icon"
                type="button"
                onClick={handleBrowseFile}
              >
                <Icon name="folder" />
                选择文件
              </button>
              <ModeToggleInline convertMode={convertMode} onModeChange={(mode) => {
                setConvertMode(mode);
                setShowConfirmModal(false);
                setPreviewResult(null);
                setBatchProgress(null);
                setBatchResults(null);
                if (mode === "single") {
                  setBatchDir(null);
                }
              }} />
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
            </motion.div>
          </>
        ) : (
          <>
            <motion.div variants={panelStaggerItem}>
              <DropArea
                selectedFile={batchDir ? { path: batchDir, name: basename(batchDir) } : null}
                status={status}
                isDragOver={isDragOverArea}
                setRef={(el) => { dropAreaElRef.current = el; }}
                onBrowse={handleBrowseBatchDir}
                isDirectory
              />
            </motion.div>
            <motion.div variants={panelStaggerItem}>
              <FormatStrip
                formats={tool.formats}
                selectedFormat={sourceFormat}
                onSelectFormat={setSourceFormat}
                label="源格式"
              />
            </motion.div>
            <motion.div variants={panelStaggerItem}>
              <FormatStrip
                formats={tool.formats}
                selectedFormat={selectedFormat}
                onSelectFormat={setSelectedFormat}
                label="目标格式"
              />
            </motion.div>
            <motion.div variants={panelStaggerItem}>
              <footer className="actions actions-split">
              <button
                className="button button-muted button-with-icon"
                type="button"
                onClick={handleBrowseBatchDir}
              >
                <Icon name="folder" />
                选择文件夹
              </button>
              <ModeToggleInline convertMode={convertMode} onModeChange={(mode) => {
                setConvertMode(mode);
                setShowConfirmModal(false);
                setPreviewResult(null);
                setBatchProgress(null);
                setBatchResults(null);
                if (mode === "single") {
                  setBatchDir(null);
                }
              }} />
              <button
                className="button button-primary button-with-icon"
                disabled={status === "converting" || !batchDir}
                onClick={handlePreview}
                type="button"
              >
                <Icon name="play" />
                预览
              </button>
            </footer>
            </motion.div>
          </>
        )}
      </motion.section>
      <motion.div
        initial={{ opacity: 0, y: 12 }}
        animate={{ opacity: 1, y: 0 }}
        transition={{ duration: 0.28, delay: 0.35, ease: "easeOut" }}
      >
        <StatusPanel
          tool={tool}
        status={status}
        message={message}
        output={lastOutput}
        progress={progress}
        sourceFormat={selectedFile ? fileExtension(selectedFile.name) : null}
        targetFormat={selectedFormat}
        logs={logBuffer}
          onReveal={handleReveal}
        />
      </motion.div>
      <AnimatePresence>
        {showConfirmModal && previewResult && (
          <ConfirmModal
            previewResult={previewResult}
            onConfirm={handleBatchConvert}
            onCancel={() => setShowConfirmModal(false)}
          />
        )}
        {batchProgress && (
          <BatchProgressOverlay
            progress={batchProgress}
            onReveal={handleRevealBatch}
          />
        )}
        {batchResults && (
          <BatchResultsOverlay
            results={batchResults}
            onReveal={handleRevealBatch}
            onClose={() => setBatchResults(null)}
          />
        )}
      </AnimatePresence>
    </>
  );
}

function ModeToggleInline({ convertMode, onModeChange }: { convertMode: ConvertMode; onModeChange: (mode: ConvertMode) => void }) {
  return (
    <div className="mode-segmented">
      <button
        className={convertMode === "single" ? "mode-segment active" : "mode-segment"}
        onClick={() => onModeChange("single")}
        type="button"
      >
        单个文件
      </button>
      <button
        className={convertMode === "batch" ? "mode-segment active" : "mode-segment"}
        onClick={() => onModeChange("batch")}
        type="button"
      >
        批量处理
      </button>
    </div>
  );
}

function PanelTitle({ tool }: { tool: ToolItem }) {
  return (
    <div className="panel-title">
      <motion.div
        className="panel-icon"
        key={tool.id}
        initial={{ scale: 0.6, opacity: 0 }}
        animate={{ scale: 1, opacity: 1 }}
        transition={{ type: "spring" as const, stiffness: 400, damping: 20 }}
      >
        <Icon name={tool.id} />
      </motion.div>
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
  isDragOver,
  setRef,
  onBrowse,
  isDirectory = false,
}: {
  selectedFile: SelectedFile | null;
  status: ConvertStatus;
  isDragOver: boolean;
  setRef: (el: HTMLElement | null) => void;
  onBrowse: () => void;
  isDirectory?: boolean;
}) {
  const cls = [
    "drop-area",
    status === "ready" || status === "success" ? "has-file" : "",
    isDragOver ? "dragover" : "",
    status === "success" ? "success" : "",
  ]
    .filter(Boolean)
    .join(" ");

  return (
    <motion.button
      ref={setRef}
      className={cls}
      onClick={onBrowse}
      type="button"
      animate={isDragOver ? "dragover" : "idle"}
      variants={{
        idle: { scale: 1 },
        dragover: { scale: 1.02, transition: { type: "spring" as const, stiffness: 450, damping: 25 } },
      }}
    >
      <motion.span
        className="drop-glyph"
        key={selectedFile ? selectedFile.path : "empty"}
        initial={{ scale: 0.5, opacity: 0 }}
        animate={{ scale: 1, opacity: 1 }}
        transition={{ type: "spring" as const, stiffness: 500, damping: 20 }}
      >
        <Icon name="folder" />
      </motion.span>
      <strong>{selectedFile ? selectedFile.name : isDirectory ? "拖入文件夹或点击选择" : "拖入文件或点击选择"}</strong>
      <span>{selectedFile ? selectedFile.path : isDirectory ? "支持从文件管理器拖入文件夹，或点击此区域浏览" : "支持从文件管理器拖入，或点击此区域浏览"}</span>
    </motion.button>
  );
}

function FormatStrip({
  formats,
  selectedFormat,
  onSelectFormat,
  label,
}: {
  formats: string[];
  selectedFormat: string;
  onSelectFormat: (format: string) => void;
  label?: string;
}) {
  return (
    <LayoutGroup>
      <div className="format-strip" aria-label={label ?? "格式选择"}>
        {formats.map((format, i) => {
          const isSelected = format === selectedFormat;
          return (
            <motion.button
              key={format}
              className={isSelected ? "format-chip selected" : "format-chip"}
              onClick={() => onSelectFormat(format)}
              type="button"
              style={{ animationDelay: `${i * 40}ms` }}
              whileHover={{ scale: 1.05 }}
              whileTap={{ scale: 0.95 }}
            >
              {isSelected && (
                <motion.div
                  layoutId="format-chip-pill"
                  className="format-chip-pill-bg"
                  transition={{ type: "spring", stiffness: 550, damping: 35 }}
                />
              )}
              <span className="format-chip-text">{format}</span>
            </motion.button>
          );
        })}
      </div>
    </LayoutGroup>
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
  logs,
  onReveal,
}: {
  tool: ToolItem;
  status: ConvertStatus;
  message: string;
  output: ConversionOutput | null;
  progress: ProgressUpdate | null;
  sourceFormat: string | null;
  targetFormat: string;
  logs: LogEntry[];
  onReveal: () => void;
}) {
  if (status === "converting" && progress) {
    return (
      <section className="status-panel pipeline-panel" aria-label="转换进度">
        <ProgressPipeline
          progress={progress}
          sourceFormat={sourceFormat}
          targetFormat={targetFormat}
          logs={logs}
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

function ProgressPipeline({
  progress,
  sourceFormat,
  targetFormat,
  logs,
}: {
  progress: ProgressUpdate;
  sourceFormat: string | null;
  targetFormat: string;
  logs: LogEntry[];
}) {
  const percent = progress.progress !== null ? Math.round(progress.progress * 100) : -1;
  const determinate = percent >= 0;
  const stageLabel = { starting: "Preparing", running: "Processing", finishing: "Finalizing" }[progress.stage];
  const taskTitle = sourceFormat && targetFormat
    ? `${sourceFormat.toUpperCase()} → ${targetFormat.toUpperCase()}`
    : "Conversion";

  return (
    <article className="pipeline-card">
      <header className="pipeline-head">
        <div className="pipeline-meta">
          <h4 className="pipeline-task">{taskTitle}</h4>
          <span className="pipeline-stage">
            <span className="pipeline-stage-dot" />
            {stageLabel}
          </span>
        </div>
        {determinate && (
          <div className="pipeline-percent" aria-live="polite">
            <span className="pipeline-percent-value">{percent}</span>
            <span className="pipeline-percent-suffix">%</span>
          </div>
        )}
        {!determinate && (
          <span className="pipeline-indeterminate">Running</span>
        )}
      </header>
      <div className="pipeline-track" role="progressbar" aria-valuemin={0} aria-valuemax={100} aria-valuenow={determinate ? percent : undefined}>
        <div
          className={determinate ? "pipeline-fill" : "pipeline-fill pipeline-fill-indeterminate"}
          style={determinate ? { width: `${Math.max(2, percent)}%` } : undefined}
        />
      </div>
      <PipelineLogs logs={logs} />
    </article>
  );
}

function PipelineLogs({ logs }: { logs: LogEntry[] }) {
  const visible = logs.slice(-10);

  return (
    <div className="pipeline-logs" aria-label="操作日志">
      {visible.map((entry) => (
        <div key={entry.id} className="pipeline-log-entry">
          <span className="pipeline-log-time">{formatLogTime(entry.elapsed)}</span>
          <span className="pipeline-log-msg">{entry.message}</span>
        </div>
      ))}
    </div>
  );
}

function ConfirmModal({
  previewResult,
  onConfirm,
  onCancel,
}: {
  previewResult: PreviewBatchResult;
  onConfirm: (checkedPaths: Set<string>, outDir: string) => void;
  onCancel: () => void;
}) {
  const [checked, setChecked] = useState<Set<string>>(
    () => new Set(previewResult.files.map((f) => f.inputPath)),
  );
  const [outDir, setOutDir] = useState(previewResult.outDir);

  const allChecked = checked.size === previewResult.files.length;
  const checkedCount = checked.size;

  function toggleAll() {
    if (allChecked) {
      setChecked(new Set());
    } else {
      setChecked(new Set(previewResult.files.map((f) => f.inputPath)));
    }
  }

  function toggleOne(path: string) {
    setChecked((prev) => {
      const next = new Set(prev);
      if (next.has(path)) {
        next.delete(path);
      } else {
        next.add(path);
      }
      return next;
    });
  }

  const checkedFiles = previewResult.files.filter((f) => checked.has(f.inputPath));
  const checkedSize = checkedFiles.reduce((sum, f) => sum + f.sizeBytes, 0);

  return (
    <motion.div
      className="modal-backdrop"
      initial={{ opacity: 0 }}
      animate={{ opacity: 1 }}
      exit={{ opacity: 0 }}
      transition={{ duration: 0.15 }}
      onMouseDown={(e) => e.target === e.currentTarget && onCancel()}
    >
      <motion.div
        className="modal"
        role="dialog"
        aria-modal="true"
        aria-label="批量转换确认"
        style={{ width: "min(600px, 100%)" }}
        initial={{ opacity: 0, scale: 0.95, y: 8 }}
        animate={{ opacity: 1, scale: 1, y: 0 }}
        exit={{ opacity: 0, scale: 0.95, y: 8 }}
        transition={{ duration: 0.2, ease: "easeOut" }}
      >
        <header className="modal-head">
          <h2>批量转换确认</h2>
          <button className="modal-close" type="button" aria-label="关闭" onClick={onCancel}>
            <Icon name="close" />
          </button>
        </header>
        <div className="modal-body">
          <p className="modal-section-hint">
            找到 <strong>{previewResult.totalCount}</strong> 个 .{previewResult.sourceFormat} 文件，
            将转为 <strong>.{previewResult.targetFormat}</strong>
          </p>
          <label style={{ display: "grid", gap: "4px", marginBottom: "10px", fontSize: "12px", color: "var(--text-muted)", fontWeight: 600 }}>
            <span>输出位置</span>
            <div className="path-input">
              <input
                value={outDir}
                onChange={(e) => setOutDir(e.target.value)}
                spellCheck={false}
              />
              <button aria-label="选择输出位置" type="button" onClick={async () => {
                try {
                  const picked = await openDialog({ multiple: false, directory: true, title: "选择输出文件夹" });
                  if (typeof picked === "string") setOutDir(picked);
                } catch { /* ignore */ }
              }}>
                <Icon name="openFolder" />
              </button>
            </div>
          </label>
          <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", padding: "4px 0 8px", borderBottom: "2px solid var(--border-default)" }}>
            <label style={{ display: "flex", alignItems: "center", gap: "6px", fontSize: "12px", color: "var(--text-muted)", cursor: "pointer", userSelect: "none" }}>
              <input
                type="checkbox"
                checked={allChecked}
                onChange={toggleAll}
                style={{ cursor: "pointer", accentColor: "var(--accent)" }}
              />
              全选 ({checkedCount}/{previewResult.totalCount})
            </label>
          </div>
          <div style={{ maxHeight: "220px", overflowY: "auto", marginBottom: "12px" }}>
            {previewResult.files.map((file) => (
              <label
                key={file.inputPath}
                style={{
                  display: "flex", alignItems: "center", gap: "8px",
                  padding: "4px 0", fontSize: "12px", color: "var(--text-muted)",
                  borderBottom: "1px solid var(--border-default)",
                  cursor: "pointer", userSelect: "none",
                }}
              >
                <input
                  type="checkbox"
                  checked={checked.has(file.inputPath)}
                  onChange={() => toggleOne(file.inputPath)}
                  style={{ flexShrink: 0, cursor: "pointer", accentColor: "var(--accent)" }}
                />
                <span style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap", flex: 1 }}>{file.name}</span>
                <span style={{ flexShrink: 0 }}>{formatBytes(file.sizeBytes)}</span>
              </label>
            ))}
          </div>
          <p style={{ fontSize: "13px", fontWeight: 600, color: "var(--text-primary)", margin: "0 0 8px" }}>
            已选：{checkedCount} 个文件，{formatBytes(checkedSize)}
          </p>
          {previewResult.skippedUnsupported > 0 && (
            <p style={{ fontSize: "12px", color: "var(--danger-strong)", background: "var(--danger-soft)", padding: "6px 10px", borderRadius: "var(--radius-sm)", margin: "0 0 8px" }}>
              注意：有 {previewResult.skippedUnsupported} 个 .{previewResult.sourceFormat} 文件因格式不支持被跳过
            </p>
          )}
        </div>
        <footer className="modal-foot">
          <button className="button button-muted" type="button" onClick={onCancel}>
            取消
          </button>
          <button
            className="button button-primary"
            type="button"
            disabled={checkedCount === 0}
            onClick={() => onConfirm(checked, outDir)}
          >
            确认开始转换 ({checkedCount})
          </button>
        </footer>
      </motion.div>
    </motion.div>
  );
}

function BatchProgressOverlay({
  progress,
  onReveal,
}: {
  progress: BatchProgress;
  onReveal: () => void;
}) {
  const percent = Math.round(progress.overallProgress * 100);
  const done = progress.stage === "done";

  return (
    <motion.div
      className="modal-backdrop"
      initial={{ opacity: 0 }}
      animate={{ opacity: 1 }}
      exit={{ opacity: 0 }}
      transition={{ duration: 0.15 }}
    >
      <motion.div
        className="modal"
        role="dialog"
        aria-modal="true"
        aria-label="批量转换进度"
        initial={{ opacity: 0, scale: 0.95, y: 8 }}
        animate={{ opacity: 1, scale: 1, y: 0 }}
        exit={{ opacity: 0, scale: 0.95, y: 8 }}
        transition={{ duration: 0.2, ease: "easeOut" }}
      >
        <header className="modal-head">
          <h2>{done ? "批量转换完成" : "批量转换中"}</h2>
        </header>
        <div className="modal-body">
          <div style={{ display: "flex", justifyContent: "space-between", marginBottom: "8px", fontSize: "14px", fontWeight: 600 }}>
            <span>文件 {progress.completed}/{progress.total}</span>
            <span>{percent}%</span>
          </div>
          <div className="pipeline-track" role="progressbar" aria-valuemin={0} aria-valuemax={100} aria-valuenow={percent}>
            <div className="pipeline-fill" style={{ width: `${Math.max(2, percent)}%` }} />
          </div>
          {progress.currentFile && (
            <div style={{ marginTop: "16px" }}>
              <p style={{ fontSize: "12px", color: "var(--text-muted)", margin: "0 0 6px" }}>当前：{progress.currentFile}</p>
              {progress.currentProgress !== null && (
                <div className="pipeline-track" role="progressbar" aria-valuemin={0} aria-valuemax={100} aria-valuenow={Math.round(progress.currentProgress * 100)}>
                  <div className="pipeline-fill" style={{ width: `${Math.max(2, Math.round(progress.currentProgress * 100))}%` }} />
                </div>
              )}
            </div>
          )}
          <div style={{ display: "flex", gap: "16px", marginTop: "14px", fontSize: "13px", color: "var(--text-secondary)" }}>
            <span>成功 {progress.completed - progress.failed}</span>
            <span style={{ color: "var(--danger-strong)" }}>失败 {progress.failed}</span>
            <span>等待 {progress.total - progress.completed}</span>
          </div>
          {done && (
            <div style={{ marginTop: "16px" }}>
              <button className="button button-muted button-with-icon" type="button" onClick={onReveal}>
                <Icon name="openFolder" />
                打开输出文件夹
              </button>
            </div>
          )}
        </div>
      </motion.div>
    </motion.div>
  );
}

function BatchResultsOverlay({
  results,
  onReveal,
  onClose,
}: {
  results: BatchItemResult[];
  onReveal: () => void;
  onClose: () => void;
}) {
  const successCount = results.filter((r) => r.success).length;
  const failCount = results.filter((r) => !r.success).length;

  return (
    <motion.div
      className="modal-backdrop"
      initial={{ opacity: 0 }}
      animate={{ opacity: 1 }}
      exit={{ opacity: 0 }}
      transition={{ duration: 0.15 }}
      onMouseDown={(e) => e.target === e.currentTarget && onClose()}
    >
      <motion.div
        className="modal"
        role="dialog"
        aria-modal="true"
        aria-label="批量转换结果"
        initial={{ opacity: 0, scale: 0.95, y: 8 }}
        animate={{ opacity: 1, scale: 1, y: 0 }}
        exit={{ opacity: 0, scale: 0.95, y: 8 }}
        transition={{ duration: 0.2, ease: "easeOut" }}
      >
        <header className="modal-head">
          <h2>转换结果</h2>
          <button className="modal-close" type="button" aria-label="关闭" onClick={onClose}>
            <Icon name="close" />
          </button>
        </header>
        <div className="modal-body">
          <p style={{ fontSize: "13px", color: "var(--text-muted)", margin: "0 0 10px" }}>
            成功 {successCount} · 失败 {failCount}
          </p>
          <div style={{ maxHeight: "300px", overflowY: "auto" }}>
            {results.map((result) => (
              <div key={result.index} style={{ display: "flex", alignItems: "center", gap: "10px", padding: "5px 0", borderBottom: "1px solid var(--border-default)", fontSize: "12px" }}>
                <span style={{ flexShrink: 0 }}>{result.success ? "✅" : "❌"}</span>
                <span style={{ flex: 1, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{basename(result.inputPath)}</span>
                <span style={{ flexShrink: 0, color: "var(--text-muted)" }}>{formatDuration(result.durationMs)}</span>
                {result.error && <span style={{ flexShrink: 0, color: "var(--danger-strong)", cursor: "help" }} title={result.error}>详情</span>}
              </div>
            ))}
          </div>
        </div>
        <footer className="modal-foot">
          <button className="button button-muted" type="button" onClick={onClose}>
            关闭
          </button>
          <button className="button button-muted button-with-icon" type="button" onClick={onReveal}>
            <Icon name="openFolder" />
            打开输出文件夹
          </button>
        </footer>
      </motion.div>
    </motion.div>
  );
}

function formatLogTime(ms: number): string {
  const s = Math.floor(ms / 1000);
  const m = Math.floor(s / 60);
  const sec = s % 60;
  return `${String(m).padStart(2, "0")}:${String(sec).padStart(2, "0")}`;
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

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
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