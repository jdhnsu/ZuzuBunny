import { useEffect, useMemo, useRef, useState } from "react";
import { Channel, invoke } from "@tauri-apps/api/core";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { AnimatePresence, motion } from "framer-motion";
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
  ToolCategory,
} from "../types";

type ZuzuAiPanelProps = {
  settings: AgentSettings;
  onOpenSettings: () => void;
};

const SETTINGS_INCOMPLETE = "请先在设置里填好 LLM 的 Base URL 与模型名。";

type WorkflowTemplate = {
  id: string;
  icon: ToolCategory;
  title: string;
  hint: string;
  prompt: string;
  target?: string;
};

// 任务面板 / 侧栏共用的「快捷工作流」。点一下就把诉求灌进命令行。
const WORKFLOWS: WorkflowTemplate[] = [
  {
    id: "video-compress",
    icon: "video",
    title: "压缩视频",
    hint: "控制体积导出 MP4",
    prompt: "把这个视频转成 mp4，体积控制在 100MB 内",
    target: "mp4",
  },
  {
    id: "image-batch",
    icon: "image",
    title: "批量转图片",
    hint: "文件夹 PNG → WebP",
    prompt: "批量把这个文件夹里的 png 压缩成 webp",
    target: "webp",
  },
  {
    id: "doc-export",
    icon: "document",
    title: "文档导出",
    hint: "DOCX → Markdown",
    prompt: "把这份 docx 文档导出为 markdown",
    target: "md",
  },
  {
    id: "archive-pack",
    icon: "archive",
    title: "打包压缩",
    hint: "打包为 zip 归档",
    prompt: "把这些文件打包成一个 zip",
    target: "zip",
  },
];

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
  const [sideCollapsed, setSideCollapsed] = useState(false);
  const [winWidth, setWinWidth] = useState(window.innerWidth);
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const inputRef = useRef<HTMLTextAreaElement | null>(null);

  useEffect(() => {
    const onResize = () => setWinWidth(window.innerWidth);
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  }, []);

  const expandedSideWidth = winWidth <= 900 ? 180 : winWidth <= 1100 ? 210 : 244;

  const messages = currentSession?.messages ?? [];

  useEffect(() => {
    const node = scrollRef.current;
    if (!node) return;
    node.scrollTop = node.scrollHeight;
  }, [messages]);

  const settingsReady = Boolean(settings.baseUrl.trim() && settings.model.trim());

  function growTextarea(el: HTMLTextAreaElement) {
    el.style.height = "auto";
    el.style.height = `${Math.min(el.scrollHeight, 168)}px`;
  }

  function applyWorkflow(template: WorkflowTemplate) {
    setInput(template.prompt);
    setTargetFormat(template.target ?? "");
    setGlobalError(null);
    const el = inputRef.current;
    if (el) {
      el.focus();
      requestAnimationFrame(() => growTextarea(el));
    }
  }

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
    setGlobalError(null);
    inputRef.current?.focus();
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
    if (inputRef.current) inputRef.current.style.height = "auto";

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
  const hasContext = attachments.length > 0 || input.trim().length > 0 || targetFormat.trim().length > 0;

  return (
    <section className="ai-workspace" aria-label="Zuzu AI">
      <motion.aside
        className="ai-side"
        animate={{
          width: sideCollapsed ? 58 : expandedSideWidth,
          paddingLeft: sideCollapsed ? 8 : 10,
          paddingRight: sideCollapsed ? 8 : 10,
        }}
        transition={{ type: "spring", stiffness: 420, damping: 34 }}
      >
        <div className="ai-side-topbar">
          <div className="ai-side-brand">
            <span className="ai-side-logo">
              <Icon name="spark" />
            </span>
            <AnimatePresence>
              {!sideCollapsed && (
                <motion.div
                  className="ai-side-brand-text"
                  initial={{ opacity: 0, width: 0 }}
                  animate={{ opacity: 1, width: "auto" }}
                  exit={{ opacity: 0, width: 0 }}
                  transition={{ duration: 0.2, ease: "easeInOut" }}
                >
                  <strong>Zuzu AI</strong>
                  <span>自动化转换工作台</span>
                </motion.div>
              )}
            </AnimatePresence>
          </div>

          <button
            type="button"
            className={`ai-side-collapse${sideCollapsed ? " is-collapsed" : ""}`}
            onClick={() => setSideCollapsed((value) => !value)}
            aria-label={sideCollapsed ? "展开侧栏" : "折叠侧栏"}
            title={sideCollapsed ? "展开侧栏" : "折叠侧栏"}
          >
            <Icon name="chevronLeft" />
          </button>
        </div>

        <AnimatePresence>
          {!sideCollapsed && (
            <motion.div
              key="sidebar-sections"
              initial={{ opacity: 0 }}
              animate={{ opacity: 1 }}
              exit={{ opacity: 0 }}
              transition={{ duration: 0.2 }}
              style={{ display: "flex", flexDirection: "column", gap: "14px", minHeight: 0, flex: 1 }}
            >
              <button type="button" className="ai-side-new" onClick={startFreshChat}>
                <Icon name="plus" />
                新建任务
              </button>

              <nav className="ai-side-section">
                <p className="ai-side-label">快捷工作流</p>
                <ul className="ai-side-list">
                  {WORKFLOWS.map((wf) => (
                    <li key={wf.id}>
                      <button type="button" className="ai-side-item" onClick={() => applyWorkflow(wf)}>
                        <span className="ai-side-item-icon">
                          <Icon name={wf.icon} />
                        </span>
                        <span className="ai-side-item-text">{wf.title}</span>
                      </button>
                    </li>
                  ))}
                </ul>
              </nav>

              <div className="ai-side-section ai-side-history">
                <p className="ai-side-label">
                  历史会话
                  {sessions.length > 0 ? <span className="ai-side-count">{sessions.length}</span> : null}
                </p>
                <ul className="ai-side-list ai-side-scroll">
                  {sessionList.length === 0 ? (
                    <li className="ai-side-empty">暂无历史，描述需求即可开始。</li>
                  ) : (
                    sessionList.map((s) => (
                      <li
                        key={s.signature}
                        className={`ai-side-row ${s.signature === currentSession?.signature ? "active" : ""}`}
                      >
                        <button
                          type="button"
                          className="ai-side-item"
                          onClick={() => selectExisting(s.signature)}
                          title={s.signature}
                        >
                          <span className="ai-side-item-icon">
                            <Icon name="folder" />
                          </span>
                          <span className="ai-side-item-text">{s.label}</span>
                          <span className="ai-side-item-badge">{s.messages.length}</span>
                        </button>
                        <button
                          type="button"
                          className="ai-side-remove"
                          onClick={() => removeSession(s.signature)}
                          aria-label="删除会话"
                          title="删除"
                        >
                          <Icon name="close" />
                        </button>
                      </li>
                    ))
                  )}
                </ul>
              </div>
            </motion.div>
          )}
        </AnimatePresence>

      </motion.aside>

      <div className="ai-main">
        <header className="ai-main-bar">
          <div className="ai-main-bar-title">
            {currentSession ? (
              <>
                <Icon name="folder" />
                <span className="ai-main-bar-label" title={currentSession.signature}>
                  {currentSession.label}
                </span>
                <span className="ai-main-bar-meta">{currentSession.messages.length} 步</span>
              </>
            ) : (
              <>
                <span className="ai-main-bar-label">工作台</span>
                <span className="ai-main-bar-meta">用自然语言描述需求，AI 规划并执行转换</span>
              </>
            )}
          </div>
          <button
            type="button"
            className="ai-status"
            onClick={settingsReady ? undefined : onOpenSettings}
            title={settingsReady ? "LLM 已就绪" : "点击完成 LLM 设置"}
          >
            <span className={`ai-status-dot ${settingsReady ? "ok" : "warn"}`} />
            {settingsReady ? "就绪" : "待配置"}
          </button>
        </header>

        {!settingsReady ? (
          <div className="ai-banner">
            {SETTINGS_INCOMPLETE}
          </div>
        ) : null}
        {globalError ? <div className="ai-banner ai-banner-error">{globalError}</div> : null}

        <div className="ai-stream" ref={scrollRef}>
          {messages.length === 0 ? (
            <Dashboard onPick={applyWorkflow} />
          ) : (
            <AnimatePresence initial={false}>
              {messages.map((message) => (
                <motion.div
                  key={message.id}
                  initial={{ opacity: 0, y: 8 }}
                  animate={{ opacity: 1, y: 0 }}
                  transition={{ duration: 0.2, ease: "easeOut" }}
                >
                  <MessageBubble
                    message={message}
                    sending={sending}
                    onRun={() => handleRunPlan(message)}
                    onRepair={() => handleRepair(message)}
                    onReveal={handleReveal}
                  />
                </motion.div>
              ))}
            </AnimatePresence>
          )}
        </div>

        <footer className="ai-dock">
          <div className="ai-palette">
            <div className="ai-palette-input">
              <span className="ai-palette-caret" aria-hidden>
                ›
              </span>
              <textarea
                ref={inputRef}
                className="ai-textarea"
                placeholder="描述要自动化的转换，例如「把这个 mkv 压成 mp4」…"
                value={input}
                rows={1}
                onChange={(event) => {
                  setInput(event.target.value);
                  growTextarea(event.target);
                }}
                onKeyDown={(event) => {
                  if (event.key === "Enter" && (event.metaKey || event.ctrlKey)) {
                    event.preventDefault();
                    handleSend();
                  }
                }}
              />
            </div>

            {hasContext ? (
              <div className="ai-palette-context">
                <DetectedChips input={input} attachments={attachments} targetFormat={targetFormat} />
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

            <div className="ai-palette-bar">
              <div className="ai-palette-tools">
                <button
                  type="button"
                  className="ai-icon-btn"
                  onClick={() => handleAttach(false)}
                  title="添加文件"
                  aria-label="添加文件"
                >
                  <Icon name="attach" />
                </button>
                <button
                  type="button"
                  className="ai-icon-btn"
                  onClick={() => handleAttach(true)}
                  title="添加文件夹（批量处理）"
                  aria-label="添加文件夹"
                >
                  <Icon name="openFolder" />
                </button>
                <input
                  className="ai-target"
                  placeholder="目标格式（可选）"
                  value={targetFormat}
                  onChange={(event) => setTargetFormat(event.target.value)}
                />
              </div>
              <button type="button" className="ai-send" onClick={handleSend} disabled={sending}>
                {sending ? "规划中" : "运行"}
                <Icon name="send" />
              </button>
            </div>
          </div>
          <p className="ai-dock-hint">Ctrl / Cmd + Enter 运行 · 文件夹按批量处理对待</p>
        </footer>
      </div>
    </section>
  );
}

function Dashboard({ onPick }: { onPick: (template: WorkflowTemplate) => void }) {
  return (
    <motion.div
      className="ai-dash"
      initial={{ opacity: 0, y: 6 }}
      animate={{ opacity: 1, y: 0 }}
      transition={{ duration: 0.3, ease: "easeOut" }}
    >
      <div className="ai-dash-head">
        <h1>要自动化什么？</h1>
        <p>选择一个工作流，或直接在下方命令行描述你的需求。</p>
      </div>
      <div className="ai-dash-grid">
        {WORKFLOWS.map((wf, i) => (
          <motion.button
            type="button"
            key={wf.id}
            className="ai-dash-card"
            onClick={() => onPick(wf)}
            initial={{ opacity: 0, y: 8 }}
            animate={{ opacity: 1, y: 0 }}
            transition={{ delay: 0.04 * i, duration: 0.25, ease: "easeOut" }}
          >
            <span className="ai-dash-card-top">
              <span className="ai-dash-card-icon">
                <Icon name={wf.icon} />
              </span>
              <span className="ai-dash-card-title">{wf.title}</span>
            </span>
            <span className="ai-dash-card-hint">{wf.hint}</span>
            <span className="ai-dash-card-cmd">{wf.prompt}</span>
          </motion.button>
        ))}
      </div>
    </motion.div>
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
  const chips = detectComposerContext(input, attachments, targetFormat).filter((c) => c.active);
  if (chips.length === 0) return null;

  return (
    <>
      {chips.map((chip) => (
        <span key={chip.label} className="ai-detect active">
          <Icon name={chip.icon} />
          {chip.label}
        </span>
      ))}
    </>
  );
}

function roleLabel(message: Message): string {
  if (message.role === "user") {
    return message.kind === "repair" ? "修复请求" : "请求";
  }
  if (message.kind === "execution") return "执行";
  if (message.kind === "repair") return "修复";
  return "规划";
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
  const isUser = message.role === "user";
  const markIcon = isUser ? "send" : "spark";

  if (isUser) {
    return (
      <article className="ai-entry ai-entry-user">
        <div className="ai-entry-gutter">
          <span className="ai-entry-mark">
            <Icon name={markIcon} />
          </span>
        </div>
        <div className="ai-entry-body">
          <span className="ai-entry-role">{roleLabel(message)}</span>
          {message.text ? <p>{message.text}</p> : null}
          {message.targetFormat ? (
            <span className="ai-entry-meta">目标格式 · {message.targetFormat}</span>
          ) : null}
          {message.attachments && message.attachments.length > 0 ? (
            <ul className="ai-entry-attachments">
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

  // assistant — execution
  if (message.kind === "execution") {
    const detailsOpen = message.status === "running" || message.status === "pending";

    return (
      <article className="ai-entry ai-entry-ai">
        <div className="ai-entry-gutter">
          <span className="ai-entry-mark">
            <Icon name="spark" />
          </span>
        </div>
        <div className="ai-entry-body">
          <span className="ai-entry-role">{roleLabel(message)}</span>
          <p>{message.text}</p>
          {message.status === "running" ? (
            <div className="plan-progress" role="progressbar" aria-busy="true" aria-label="正在转换">
              <div className="plan-progress-track">
                <div className="plan-progress-fill" />
              </div>
            </div>
          ) : null}
          {message.executionOutput || message.error || message.failureContext ? (
            <details className="ai-entry-fold" open={detailsOpen}>
              <summary>
                <span>{message.status === "error" ? "查看失败详情" : "查看执行详情"}</span>
                <span className="ai-entry-fold-hint">
                  {message.executionOutput
                    ? `${basename(message.executionOutput.outputPath) || "输出结果"}`
                    : message.failureContext
                      ? "包含失败上下文"
                      : ""}
                </span>
              </summary>
              <div className="ai-entry-fold-body">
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
                {message.error ? <pre className="ai-entry-error">{message.error}</pre> : null}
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

  // assistant — plan / repair
  return (
    <article className="ai-entry ai-entry-ai">
      <div className="ai-entry-gutter">
        <span className="ai-entry-mark">
          <Icon name="spark" />
        </span>
      </div>
      <div className="ai-entry-body">
        <span className="ai-entry-role">{roleLabel(message)}</span>
        <p>{message.text}</p>
        {message.plan ? (
          <PlanCard
            plan={message.plan}
            status={message.status ?? "planned"}
            onRun={onRun}
            disabled={sending}
          />
        ) : null}
        {message.error ? <pre className="ai-entry-error">{message.error}</pre> : null}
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
