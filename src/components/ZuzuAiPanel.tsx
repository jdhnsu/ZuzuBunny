import { useEffect, useMemo, useRef, useState } from "react";
import { Channel, invoke } from "@tauri-apps/api/core";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { CodeBlock } from "./CodeBlock";
import { Icon } from "./Icon";
import {
  buildChatHistory,
  useAgentSessions,
} from "../hooks/useAgentSessions";
import type {
  AgentAttachment,
  AgentPlan,
  AgentRequestPayload,
  AgentSettings,
  ConversionOutput,
  ExecutionFailure,
  Message,
  ProgressUpdate,
  RepairResponse,
  Session,
} from "../types";

type ZuzuAiPanelProps = {
  settings: AgentSettings;
  onOpenSettings: () => void;
};

const SETTINGS_INCOMPLETE = "请先在设置里填好 LLM 的 Base URL 与模型名。";

export function ZuzuAiPanel({ settings, onOpenSettings }: ZuzuAiPanelProps) {
  const {
    sessions,
    currentSession,
    selectOrCreate,
    selectExisting,
    appendMessage,
    updateMessage,
    clearCurrent,
    removeSession,
  } = useAgentSessions();

  const [input, setInput] = useState("");
  const [targetFormat, setTargetFormat] = useState("");
  const [attachments, setAttachments] = useState<AgentAttachment[]>([]);
  const [sending, setSending] = useState(false);
  const [globalError, setGlobalError] = useState<string | null>(null);
  const [showHistory, setShowHistory] = useState(false);
  const scrollRef = useRef<HTMLDivElement | null>(null);

  const messages = currentSession?.messages ?? [];

  useEffect(() => {
    const node = scrollRef.current;
    if (!node) return;
    node.scrollTop = node.scrollHeight;
  }, [messages]);

  const settingsReady = Boolean(settings.baseUrl.trim() && settings.model.trim());

  async function handleAttach(directory: boolean) {
    try {
      const picked = await openDialog({
        multiple: !directory,
        directory,
        title: directory ? "选择要批量处理的文件夹" : "选择要处理的文件",
      });
      if (picked == null) return;
      const items: AgentAttachment[] = Array.isArray(picked)
        ? picked.map((path) => ({ path, name: basename(path), isDirectory: false }))
        : [{ path: picked, name: basename(picked), isDirectory: directory }];
      setAttachments((prev) => [...prev, ...items]);
    } catch (err) {
      setGlobalError(formatError(err));
    }
  }

  function removeAttachment(path: string) {
    setAttachments((prev) => prev.filter((item) => item.path !== path));
  }

  function startFreshChat() {
    clearCurrent();
    setAttachments([]);
    setTargetFormat("");
    setInput("");
    setShowHistory(false);
    setGlobalError(null);
  }

  async function handleSend() {
    const goal = input.trim();
    if (!goal && attachments.length === 0) {
      return;
    }
    if (!settingsReady) {
      setGlobalError(SETTINGS_INCOMPLETE);
      return;
    }

    const requestAttachments = [...attachments];
    const requestTarget = targetFormat.trim() || null;
    const request: AgentRequestPayload = {
      goal,
      attachments: requestAttachments.map((a) => a.path),
      targetFormat: requestTarget,
    };

    // 同一组（文件 × 目标格式）走同一会话；不同组开新会话。
    const session = selectOrCreate(request);

    const userId = crypto.randomUUID();
    const assistantId = `${userId}-a`;
    const userMessage: Message = {
      id: userId,
      kind: "plan",
      role: "user",
      text: goal,
      attachments: requestAttachments,
      targetFormat: requestTarget,
    };
    const assistantPending: Message = {
      id: assistantId,
      kind: "plan",
      role: "assistant",
      text: "正在规划……",
      plan: null,
      status: "pending",
      error: null,
    };
    appendMessage(session.signature, userMessage);
    appendMessage(session.signature, assistantPending);

    setInput("");
    setAttachments([]);
    setTargetFormat("");
    setSending(true);
    setGlobalError(null);

    try {
      // history = 同会话内之前的轮次。本轮的 user 消息**不**包含在 history 里，
      // 后端会把当前 request 拼成新的 user prompt。
      const history = buildChatHistory(session.priorMessages);
      const plan = await invoke<AgentPlan>("agent_plan", {
        args: { request, settings, history },
      });
      updateMessage(session.signature, assistantId, {
        text: plan.explanation || "已生成计划。",
        plan,
        status: "planned",
      });
    } catch (err) {
      const text = formatError(err);
      updateMessage(session.signature, assistantId, {
        text: "规划失败。",
        status: "error",
        error: text,
      });
    } finally {
      setSending(false);
    }
  }

  async function handleRunPlan(planMessage: Message) {
    if (!currentSession) return;
    if (planMessage.role !== "assistant" || !planMessage.plan) return;
    const plan = planMessage.plan;
    const signature = currentSession.signature;

    const executionId = crypto.randomUUID();
    const executionMessage: Message = {
      id: executionId,
      kind: "execution",
      role: "assistant",
      text: "准备运行……",
      refMessageId: planMessage.id,
      plan,
      status: "running",
      progressLabel: "准备运行……",
      executionOutput: null,
      error: null,
      failureContext: null,
    } as Message;
    appendMessage(signature, executionMessage);

    const channel = new Channel<ProgressUpdate>();
    channel.onmessage = (update) => {
      const label = progressLabel(update);
      if (!label) return;
      updateMessage(signature, executionId, { text: label });
    };

    try {
      const output = await invoke<ConversionOutput>("agent_execute", {
        args: { plan },
        onProgress: channel,
      });
      updateMessage(signature, executionId, {
        status: "success",
        text: `执行完成（耗时 ${formatDuration(output.durationMs)}）。`,
        executionOutput: output,
      });
    } catch (err) {
      const text = formatError(err);
      const failureContext = extractExecutionFailure(err, plan);
      updateMessage(signature, executionId, {
        status: "error",
        text: "执行失败。",
        error: text,
        failureContext,
      });
    }
  }

  async function handleRepair(executionMessage: Message) {
    if (!currentSession) return;
    if (executionMessage.kind !== "execution") return;
    if (executionMessage.status !== "error") return;
    const failure = executionMessage.failureContext;
    if (!failure) return;
    if (!settingsReady) {
      setGlobalError(SETTINGS_INCOMPLETE);
      return;
    }

    const signature = currentSession.signature;
    const userId = crypto.randomUUID();
    const assistantId = `${userId}-a`;

    const userRepair: Message = {
      id: userId,
      kind: "repair",
      role: "user",
      text: "让 AI 修一下这个错误。",
      failureContext: failure,
    };
    const assistantPending: Message = {
      id: assistantId,
      kind: "repair",
      role: "assistant",
      text: "正在分析失败现场……",
      plan: null,
      explanation: "",
      status: "pending",
      error: null,
    };
    // 找当前 session 在 append 之前的快照：currentSession.messages 还没包含这两条
    const priorMessages = currentSession.messages;
    appendMessage(signature, userRepair);
    appendMessage(signature, assistantPending);

    setSending(true);
    setGlobalError(null);

    try {
      const history = buildChatHistory(priorMessages);
      const response = await invoke<RepairResponse>("agent_repair", {
        args: {
          request: currentSession.request,
          failure,
          settings,
          history,
        },
      });
      const explanation = response.explanation || "AI 未给出修复说明。";
      updateMessage(signature, assistantId, {
        text: explanation,
        explanation,
        plan: response.repairedPlan ?? null,
        status: response.repairedPlan ? "planned" : "explained",
      });
    } catch (err) {
      const text = formatError(err);
      updateMessage(signature, assistantId, {
        text: "修复请求失败。",
        status: "error",
        error: text,
      });
    } finally {
      setSending(false);
    }
  }

  function handleReveal(output: ConversionOutput) {
    const path = output.outputPath;
    revealItemInDir(path).catch((err) => {
      // 老 bug：soffice 不按 LLM 给的 outputPath 落盘，导致 reveal 抛 "path doesn't exist"。
      // 把路径附在错误后面，用户至少能手动定位实际产物。
      setGlobalError(`${formatError(err)}\n尝试打开的路径：${path}`);
    });
  }

  const sessionList = useMemo(() => sessions.slice(0, 20), [sessions]);

  return (
    <section className="ai-panel" aria-label="Zuzu AI">
      <header className="ai-header">
        <div className="ai-title">
          <span className="ai-mark">
            <Icon name="spark" />
          </span>
          <div>
            <h2>Zuzu AI</h2>
            <p>用自然语言描述你的转换需求，AI 会规划好命令。</p>
          </div>
        </div>
        <div className="ai-header-actions">
          {sessions.length > 0 ? (
            <button
              className="button button-muted button-with-icon"
              type="button"
              onClick={() => setShowHistory((v) => !v)}
              title="历史会话"
            >
              <Icon name="folder" />
              历史 ({sessions.length})
            </button>
          ) : null}
          <button
            className="button button-muted button-with-icon"
            type="button"
            onClick={startFreshChat}
            title="新对话"
          >
            <Icon name="plus" />
            新对话
          </button>
          <button
            className="button button-muted button-with-icon"
            type="button"
            onClick={onOpenSettings}
          >
            <Icon name="settings" />
            设置
          </button>
        </div>
      </header>

      {showHistory ? (
        <SessionPicker
          sessions={sessionList}
          currentSignature={currentSession?.signature ?? null}
          onPick={(sig) => {
            selectExisting(sig);
            setShowHistory(false);
          }}
          onRemove={(sig) => removeSession(sig)}
        />
      ) : null}

      {currentSession ? (
        <div className="ai-session-strip" title={currentSession.signature}>
          <Icon name="folder" />
          <span>当前会话：{currentSession.label}</span>
          <span className="ai-session-meta">
            · {currentSession.messages.length} 条消息
          </span>
        </div>
      ) : null}

      {!settingsReady ? (
        <div className="ai-banner">
          {SETTINGS_INCOMPLETE} <button type="button" onClick={onOpenSettings}>打开设置</button>
        </div>
      ) : null}
      {globalError ? <div className="ai-banner ai-banner-error">{globalError}</div> : null}

      <div className="ai-scroll" ref={scrollRef}>
        {messages.length === 0 ? (
          <EmptyHint />
        ) : (
          messages.map((message) => (
            <MessageBubble
              key={message.id}
              message={message}
              sending={sending}
              onRun={() => handleRunPlan(message)}
              onRepair={() => handleRepair(message)}
              onReveal={handleReveal}
            />
          ))
        )}
      </div>

      <footer className="ai-composer">
        <div className="ai-command-palette">
          <textarea
            className="ai-textarea"
            placeholder="Ask Zuzu to automate something..."
            value={input}
            rows={2}
            onChange={(event) => setInput(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === "Enter" && (event.metaKey || event.ctrlKey)) {
                event.preventDefault();
                handleSend();
              }
            }}
          />
          <div className="ai-detected-row" aria-label="自动识别的上下文">
            <DetectedChips input={input} attachments={attachments} targetFormat={targetFormat} />
            {attachments.length > 0 ? (
              <div className="ai-chips">
                {attachments.map((attachment) => (
                  <span key={attachment.path} className="ai-chip">
                    <Icon name={attachment.isDirectory ? "openFolder" : "folder"} />
                    <span title={attachment.path}>{attachment.name}</span>
                    <button
                      type="button"
                      aria-label="移除"
                      onClick={() => removeAttachment(attachment.path)}
                    >
                      <Icon name="close" />
                    </button>
                  </span>
                ))}
              </div>
            ) : null}
          </div>
          <div className="ai-command-actions">
            <div className="ai-attach-buttons">
              <button
                type="button"
                className="ai-attach"
                onClick={() => handleAttach(false)}
                title="添加文件"
                aria-label="添加文件"
              >
                <Icon name="attach" />
              </button>
              <button
                type="button"
                className="ai-attach"
                onClick={() => handleAttach(true)}
                title="添加文件夹（批量处理）"
                aria-label="添加文件夹"
              >
                <Icon name="openFolder" />
              </button>
            </div>
            <input
              className="ai-target"
              placeholder="目标格式（可选）"
              value={targetFormat}
              onChange={(event) => setTargetFormat(event.target.value)}
            />
            <button
              type="button"
              className="button button-with-icon ai-send"
              onClick={handleSend}
              disabled={sending}
            >
              {sending ? "规划中" : "发送"}
              <Icon name="send" />
            </button>
          </div>
        </div>
        <p className="ai-hint">Ctrl/Cmd + Enter 发送 · 文件夹会按批量处理对待</p>
      </footer>
    </section>
  );
}

function DetectedChips({
  input,
  attachments,
  targetFormat,
}: {
  input: string;
  attachments: AgentAttachment[];
  targetFormat: string;
}) {
  const chips = detectComposerContext(input, attachments, targetFormat);

  return (
    <div className="ai-detected-chips">
      {chips.map((chip) => (
        <span key={chip.label} className={`ai-detected-chip ${chip.active ? "active" : ""}`}>
          <Icon name={chip.icon} />
          {chip.label}
        </span>
      ))}
    </div>
  );
}

function EmptyHint() {
  return (
    <div className="ai-empty">
      <span className="ai-empty-glyph" aria-hidden>
        <Icon name="spark" />
      </span>
      <h3>告诉 Zuzu 你想做什么</h3>
      <ul>
        <li>「把这个 mkv 转成 mp4，体积控制在 100MB 内」</li>
        <li>「批量把这个文件夹里的 png 压缩成 webp」</li>
        <li>「把这份 docx 文档导出为 markdown」</li>
      </ul>
    </div>
  );
}

function SessionPicker({
  sessions,
  currentSignature,
  onPick,
  onRemove,
}: {
  sessions: Session[];
  currentSignature: string | null;
  onPick: (signature: string) => void;
  onRemove: (signature: string) => void;
}) {
  if (sessions.length === 0) return null;
  return (
    <div className="ai-session-picker">
      <header>历史会话</header>
      <ul>
        {sessions.map((s) => (
          <li
            key={s.signature}
            className={s.signature === currentSignature ? "active" : undefined}
          >
            <button
              type="button"
              className="ai-session-item"
              onClick={() => onPick(s.signature)}
              title={s.signature}
            >
              <Icon name="folder" />
              <span className="ai-session-label">{s.label}</span>
              <span className="ai-session-count">{s.messages.length}</span>
            </button>
            <button
              type="button"
              className="ai-session-remove"
              onClick={() => onRemove(s.signature)}
              aria-label="删除会话"
              title="删除"
            >
              <Icon name="close" />
            </button>
          </li>
        ))}
      </ul>
    </div>
  );
}

function MessageBubble({
  message,
  sending,
  onRun,
  onRepair,
  onReveal,
}: {
  message: Message;
  sending: boolean;
  onRun: () => void;
  onRepair: () => void;
  onReveal: (output: ConversionOutput) => void;
}) {
  if (message.role === "user") {
    return (
      <article className="ai-message ai-message-user">
        <div className="ai-message-body">
          {message.kind === "repair" ? (
            <p className="ai-message-meta ai-message-repair-tag">
              <Icon name="spark" /> 让 AI 修复上一次失败
            </p>
          ) : null}
          {message.text ? <p>{message.text}</p> : null}
          {message.targetFormat ? (
            <p className="ai-message-meta">目标格式：{message.targetFormat}</p>
          ) : null}
          {message.attachments && message.attachments.length > 0 ? (
            <ul className="ai-message-attachments">
              {message.attachments.map((a) => (
                <li key={a.path}>
                  <Icon name={a.isDirectory ? "openFolder" : "folder"} />
                  <span title={a.path}>{a.name}</span>
                </li>
              ))}
            </ul>
          ) : null}
        </div>
      </article>
    );
  }

  // assistant
  if (message.kind === "execution") {
    const detailsOpen = message.status === "running" || message.status === "pending";

    return (
      <article className="ai-message ai-message-assistant">
        <span className="ai-message-mark" aria-hidden>
          <Icon name="spark" />
        </span>
        <div className="ai-message-body">
          <p>{message.text}</p>
          {message.status === "running" ? (
            <div
              className="plan-progress"
              role="progressbar"
              aria-busy="true"
              aria-label="正在转换"
            >
              <div className="plan-progress-track">
                <div className="plan-progress-fill" />
              </div>
            </div>
          ) : null}
          {message.executionOutput || message.error || message.failureContext ? (
            <details className="ai-message-fold" open={detailsOpen}>
              <summary>
                <span>
                  {message.status === "error" ? "查看失败详情" : "查看执行详情"}
                </span>
                <span className="ai-message-fold-hint">
                  {message.executionOutput
                    ? `${basename(message.executionOutput.outputPath) || "输出结果"}`
                    : message.failureContext
                      ? "包含失败上下文"
                      : ""}
                </span>
              </summary>
              <div className="ai-message-fold-body">
                {message.executionOutput ? (
                  <div className="plan-output">
                    <div>
                      <strong>输出：</strong>
                      <span title={message.executionOutput.outputPath}>
                        {message.executionOutput.outputPath
                          ? basename(message.executionOutput.outputPath)
                          : "（未提供输出路径）"}
                      </span>
                      <span className="plan-output-duration">
                        · {formatDuration(message.executionOutput.durationMs)}
                      </span>
                    </div>
                    {message.executionOutput.outputPath ? (
                      <button
                        className="button button-muted button-with-icon"
                        type="button"
                        onClick={() => onReveal(message.executionOutput!)}
                      >
                        <Icon name="openFolder" />
                        打开所在文件夹
                      </button>
                    ) : null}
                  </div>
                ) : null}
                {message.error ? (
                  <pre className="ai-message-error">{message.error}</pre>
                ) : null}
                {message.status === "error" && message.failureContext ? (
                  <div className="ai-repair-row">
                    <button
                      type="button"
                      className="button button-primary button-with-icon"
                      onClick={onRepair}
                      disabled={sending}
                    >
                      <Icon name="spark" />
                      让 AI 修一下
                    </button>
                    <span className="ai-repair-hint">
                      把 stderr/stdout 截断后交给 LLM 给修复建议（可能附一个新 plan）。
                    </span>
                  </div>
                ) : null}
              </div>
            </details>
          ) : null}
        </div>
      </article>
    );
  }

  // plan / repair (assistant)
  return (
    <article className="ai-message ai-message-assistant">
      <span className="ai-message-mark" aria-hidden>
        <Icon name="spark" />
      </span>
      <div className="ai-message-body">
        {message.kind === "repair" ? (
          <p className="ai-message-meta ai-message-repair-tag">
            <Icon name="spark" /> 修复响应
          </p>
        ) : null}
        <p>{message.text}</p>
        {message.plan ? (
          <PlanCard
            plan={message.plan}
            status={message.status ?? "planned"}
            onRun={onRun}
            disabled={sending}
          />
        ) : null}
        {message.error ? (
          <pre className="ai-message-error">{message.error}</pre>
        ) : null}
      </div>
    </article>
  );
}

function PlanCard({
  plan,
  status,
  onRun,
  disabled,
}: {
  plan: AgentPlan;
  status: string;
  onRun: () => void;
  disabled?: boolean;
}) {
  const command = [plan.selectedTool, ...plan.executableArgs.map(quoteIfNeeded)].join(" ");
  const language = inferLanguage(plan.selectedTool);
  const riskLevel = plan.riskAssessment?.level ?? "low";

  return (
    <div className="plan-card">
      <div className="plan-meta">
        <span className={`plan-pill plan-pill-tool`}>{plan.selectedTool}</span>
        {plan.hardwareAcceleration?.enabled ? (
          <span className="plan-pill plan-pill-accel">
            {plan.hardwareAcceleration.type || "硬件加速"}
          </span>
        ) : (
          <span className="plan-pill plan-pill-cpu">CPU</span>
        )}
        <span className={`plan-pill plan-pill-risk plan-pill-risk-${riskLevel}`}>
          风险 {riskLabel(riskLevel)}
        </span>
      </div>
      <CodeBlock
        language={language}
        code={command}
        runnable
        running={status === "running"}
        done={status === "success"}
        onRun={disabled ? () => {} : onRun}
      />
    </div>
  );
}

function detectComposerContext(
  input: string,
  attachments: AgentAttachment[],
  targetFormat: string,
) {
  const text = `${input} ${targetFormat}`.toLowerCase();
  const names = attachments.map((item) => item.name.toLowerCase());
  const hasFolder = attachments.some((item) => item.isDirectory) || /文件夹|目录|folder|批量/.test(text);
  const hasImage =
    names.some((name) => /\.(png|jpe?g|webp|gif|bmp|tiff?|heic|svg)$/i.test(name)) ||
    /图片|图像|照片|image|photo|png|jpe?g|webp|gif|heic|svg/.test(text);
  const hasVideo =
    names.some((name) => /\.(mp4|mov|mkv|avi|webm|flv|m4v)$/i.test(name)) ||
    /视频|video|mp4|mov|mkv|avi|webm|ffmpeg|压到|码率/.test(text);
  const hasShell = /shell|命令|终端|执行|ffmpeg|magick|pandoc|7z|powershell|cmd|\$ |--/.test(text);

  return [
    { label: "文件夹", icon: "openFolder" as const, active: hasFolder },
    { label: "图片", icon: "image" as const, active: hasImage },
    { label: "视频", icon: "video" as const, active: hasVideo },
    { label: "shell", icon: "terminal" as const, active: hasShell },
  ];
}

function inferLanguage(tool: string): string {
  switch (tool) {
    case "ffmpeg":
    case "magick":
    case "pandoc":
    case "7z":
      return "bash";
    default:
      return "bash";
  }
}

function riskLabel(level: string): string {
  switch (level) {
    case "high":
      return "高";
    case "medium":
      return "中";
    case "low":
    default:
      return "低";
  }
}

function quoteIfNeeded(arg: string): string {
  if (!/\s/.test(arg)) return arg;
  if (arg.includes('"')) {
    return `'${arg}'`;
  }
  return `"${arg}"`;
}

function basename(path: string): string {
  const separatorIndex = Math.max(path.lastIndexOf("\\"), path.lastIndexOf("/"));
  return path.slice(separatorIndex + 1);
}

function formatDuration(ms: number): string {
  if (ms < 1000) return `${ms} ms`;
  const seconds = ms / 1000;
  if (seconds < 60) return `${seconds.toFixed(seconds < 10 ? 2 : 1)} s`;
  const m = Math.floor(seconds / 60);
  const s = Math.round(seconds % 60);
  return `${m}:${s.toString().padStart(2, "0")}`;
}

function progressLabel(update: ProgressUpdate): string | null {
  if (update.message) return update.message;
  if (update.stage === "starting") return "准备中";
  if (update.stage === "finishing") return "完成";
  return null;
}

function formatError(error: unknown): string {
  if (typeof error === "string") return error;
  if (error && typeof error === "object") {
    const maybe = error as { kind?: string; detail?: unknown; message?: string };
    if (typeof maybe.message === "string") return maybe.message;
    if (maybe.kind) {
      const detail = maybe.detail;
      if (detail && typeof detail === "object") {
        const obj = detail as Record<string, unknown>;
        if (typeof obj.message === "string") return `${maybe.kind}: ${obj.message}`;
        if (typeof obj.token === "string") return `${maybe.kind}: ${obj.token}`;
        if (typeof obj.tool === "string") return `${maybe.kind}: ${obj.tool}`;
        if (typeof obj.raw === "string") return `${maybe.kind}: ${obj.raw}`;
        const source = (obj as Record<string, unknown>).source;
        if (source && typeof source === "object") {
          const s = source as { kind?: string; detail?: Record<string, unknown> };
          if (s.kind) {
            const sd = s.detail;
            if (sd && typeof sd === "object") {
              if (typeof sd.stderr === "string" && sd.stderr.trim()) {
                return `${maybe.kind}/${s.kind}: ${tailString(sd.stderr, 600)}`;
              }
              if (typeof sd.message === "string") return `${maybe.kind}/${s.kind}: ${sd.message}`;
            }
            return `${maybe.kind}/${s.kind}`;
          }
        }
      }
      if (typeof detail === "string") return `${maybe.kind}: ${detail}`;
      return maybe.kind;
    }
    return JSON.stringify(error);
  }
  return String(error);
}

function tailString(s: string, limit: number): string {
  if (s.length <= limit) return s;
  return "…[已截断前面的内容]\n" + s.slice(s.length - limit);
}

/**
 * 从 `agent_execute` 抛出的 AgentError 里挖出结构化失败现场。
 *
 * AgentError 的 JSON 形态是 `{ kind: "conversion", detail: { source: ConversionError } }`，
 * 而 ConversionError::ProcessFailed 又是 `{ kind: "processFailed", detail: { stdout, stderr, statusCode, executable } }`。
 */
function extractExecutionFailure(err: unknown, plan: AgentPlan): ExecutionFailure {
  let exitCode: number | null = null;
  let stdoutFull = "";
  let stderrFull = "";
  let errorKind = "unknown";

  if (err && typeof err === "object") {
    const e = err as Record<string, unknown>;
    if (typeof e.kind === "string") errorKind = e.kind;
    const detail = e.detail as Record<string, unknown> | undefined;
    if (detail) {
      const src = detail.source as Record<string, unknown> | undefined;
      if (src) {
        const srcKind = typeof src.kind === "string" ? src.kind : "";
        if (srcKind) errorKind = `${errorKind}/${srcKind}`;
        const srcDetail = src.detail as Record<string, unknown> | undefined;
        if (srcDetail) {
          if (typeof srcDetail.statusCode === "number") exitCode = srcDetail.statusCode;
          if (typeof srcDetail.stdout === "string") stdoutFull = srcDetail.stdout;
          if (typeof srcDetail.stderr === "string") stderrFull = srcDetail.stderr;
        }
      } else {
        if (typeof detail.statusCode === "number") exitCode = detail.statusCode;
        if (typeof detail.stdout === "string") stdoutFull = detail.stdout;
        if (typeof detail.stderr === "string") stderrFull = detail.stderr;
      }
    }
  }

  return {
    tool: plan.selectedTool,
    args: plan.executableArgs,
    exitCode,
    // stdout 1KB / stderr 4KB —— 跟后端 STDOUT_TAIL_LIMIT / STDERR_TAIL_LIMIT 对齐。
    stdoutTail: tailString(stdoutFull, 1024),
    stderrTail: tailString(stderrFull, 4096),
    attemptedOutputPath: plan.outputPath ?? "",
    errorKind,
  };
}
