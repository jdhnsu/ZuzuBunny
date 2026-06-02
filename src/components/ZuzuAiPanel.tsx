import { useCallback, useEffect, useRef, useState } from "react";
import { Channel, invoke } from "@tauri-apps/api/core";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { AnimatePresence, motion } from "framer-motion";
import { CodeBlock } from "./CodeBlock";
import { Icon } from "./Icon";
import type {
  AgentAttachment,
  AgentSettings,
  AgentStreamEvent,
  AgentChatResult,
  AgentSessionSummary,
  ToolCategory,
} from "../types";

// ── 常量 ──────────────────────────────────────────────────────────

const SETTINGS_INCOMPLETE = "请先在设置里填好 LLM 的 Base URL 与模型名。";
const SESSIONS_STORAGE_KEY = "zuzubunny.agentSessions.v3";
const ACTIVE_SESSION_KEY = "zuzubunny.activeSessionId";
const MAX_MESSAGES_PER_SESSION = 100;

// ── 类型 ──────────────────────────────────────────────────────────

type ZuzuAiPanelProps = {
  settings: AgentSettings;
  onOpenSettings: () => void;
};

type WorkflowTemplate = {
  id: string;
  icon: ToolCategory;
  title: string;
  hint: string;
  prompt: string;
  target?: string;
};

type StreamMessage = {
  id: string;
  role: "user" | "assistant";
  text: string;
  thought?: string;
  toolCall?: { tool: string; input: unknown };
  toolResult?: { success: boolean; output: string; error?: string };
  summary?: string;
  outputs?: string[];
  error?: string;
  status: "pending" | "thinking" | "running" | "done" | "error";
  timestamp: number;
};

/** localStorage 中每个 session 的持久化数据 */
type SessionData = {
  id: string;
  title: string;
  messages: StreamMessage[];
  createdAt: number;
  lastUsedAt: number;
};

type StoredSessions = Record<string, SessionData>;

// ── 快捷工作流 ────────────────────────────────────────────────────

const WORKFLOWS: WorkflowTemplate[] = [
  { id: "video-compress", icon: "video", title: "压缩视频", hint: "控制体积导出 MP4", prompt: "把这个视频转成 mp4，体积控制在 100MB 内", target: "mp4" },
  { id: "image-batch", icon: "image", title: "批量转图片", hint: "文件夹 PNG → WebP", prompt: "批量把这个文件夹里的 png 压缩成 webp", target: "webp" },
  { id: "doc-export", icon: "document", title: "文档导出", hint: "DOCX → Markdown", prompt: "把这份 docx 文档导出为 markdown", target: "md" },
  { id: "archive-pack", icon: "archive", title: "打包压缩", hint: "打包为 zip 归档", prompt: "把这些文件打包成一个 zip", target: "zip" },
];

// ── ID 生成 ───────────────────────────────────────────────────────

let streamMsgId = 0;
function nextId() { return `sm-${++streamMsgId}-${Date.now()}`; }

// ── localStorage 工具 ─────────────────────────────────────────────

function loadSessions(): StoredSessions {
  try {
    const raw = localStorage.getItem(SESSIONS_STORAGE_KEY);
    return raw ? JSON.parse(raw) : {};
  } catch {
    return {};
  }
}

function saveSessions(data: StoredSessions) {
  try {
    // 限制每个 session 的消息数
    const trimmed: StoredSessions = {};
    for (const [id, s] of Object.entries(data)) {
      trimmed[id] = { ...s, messages: s.messages.slice(-MAX_MESSAGES_PER_SESSION) };
    }
    localStorage.setItem(SESSIONS_STORAGE_KEY, JSON.stringify(trimmed));
  } catch { /* ignore */ }
}

function getActiveId(): string | null {
  return localStorage.getItem(ACTIVE_SESSION_KEY);
}

function setActiveId(id: string) {
  localStorage.setItem(ACTIVE_SESSION_KEY, id);
}

// ── 主组件 ────────────────────────────────────────────────────────

export function ZuzuAiPanel({ settings, onOpenSettings }: ZuzuAiPanelProps) {
  const [input, setInput] = useState("");
  const [targetFormat, setTargetFormat] = useState("");
  const [attachments, setAttachments] = useState<AgentAttachment[]>([]);
  const [sending, setSending] = useState(false);
  const [globalError, setGlobalError] = useState<string | null>(null);
  const [sideCollapsed, setSideCollapsed] = useState(false);
  const [winWidth, setWinWidth] = useState(window.innerWidth);

  // Session 管理状态
  const [sessions, setSessions] = useState<StoredSessions>(() => loadSessions());
  const [activeId, setActiveIdState] = useState<string | null>(() => {
    const id = getActiveId();
    if (id && loadSessions()[id]) return id;
    return null;
  });
  const [backendSessions, setBackendSessions] = useState<AgentSessionSummary[]>([]);

  const messages = activeId ? sessions[activeId]?.messages ?? [] : [];

  const scrollRef = useRef<HTMLDivElement | null>(null);
  const inputRef = useRef<HTMLTextAreaElement | null>(null);
  const activeRef = useRef(activeId);
  activeRef.current = activeId;

  // ── 初始化 ──────────────────────────────────────────────────────

  useEffect(() => {
    const onResize = () => setWinWidth(window.innerWidth);
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  }, []);

  // 启动时刷新后端 session 列表
  useEffect(() => {
    refreshBackendSessions();
  }, []);

  // 滚动到最新消息
  useEffect(() => {
    const node = scrollRef.current;
    if (node) node.scrollTop = node.scrollHeight;
  }, [messages]);

  // 持久化 sessions
  useEffect(() => {
    saveSessions(sessions);
  }, [sessions]);

  // ── Backend Session 同步 ────────────────────────────────────────

  async function refreshBackendSessions() {
    try {
      const list = await invoke<AgentSessionSummary[]>("agent_list_sessions");
      setBackendSessions(list);
    } catch { /* ignore */ }
  }

  // ── 切换 Session ────────────────────────────────────────────────

  function switchSession(id: string) {
    setActiveIdState(id);
    setActiveId(id);
    setAttachments([]);
    setTargetFormat("");
    setInput("");
    setGlobalError(null);
  }

  // ── 新建 Session ────────────────────────────────────────────────

  async function createNewSession() {
    try {
      const session = await invoke<{ id: string }>("agent_create_session");
      const id = session.id;
      const data: SessionData = {
        id,
        title: "新会话",
        messages: [],
        createdAt: Date.now(),
        lastUsedAt: Date.now(),
      };
      setSessions((prev) => ({ ...prev, [id]: data }));
      switchSession(id);
      refreshBackendSessions();
    } catch (err) {
      setGlobalError(`创建会话失败: ${formatErr(err)}`);
    }
  }

  // ── 删除 Session ────────────────────────────────────────────────

  async function deleteSession(id: string, e?: React.MouseEvent) {
    e?.stopPropagation();
    try {
      // 删除后端 session（清理 workspace 文件）
      await invoke("agent_delete_session", { sessionId: id });
    } catch { /* 后端可能已清理 */ }

    setSessions((prev) => {
      const next = { ...prev };
      delete next[id];
      return next;
    });

    if (activeId === id) {
      const remaining = Object.keys(sessions).filter((k) => k !== id);
      if (remaining.length > 0) {
        switchSession(remaining[0]);
      } else {
        setActiveIdState(null);
        localStorage.removeItem(ACTIVE_SESSION_KEY);
      }
    }

    refreshBackendSessions();
  }

  // ── 更新会话标题 ────────────────────────────────────────────────

  function updateSessionTitle(id: string, title: string) {
    setSessions((prev) => {
      const s = prev[id];
      if (!s) return prev;
      return { ...prev, [id]: { ...s, title, lastUsedAt: Date.now() } };
    });
  }

  const expandedSideWidth = winWidth <= 900 ? 180 : winWidth <= 1100 ? 210 : 244;
  const settingsReady = Boolean(settings.baseUrl.trim() && settings.model.trim());

  // ── UI 辅助 ─────────────────────────────────────────────────────

  function growTextarea(el: HTMLTextAreaElement) {
    el.style.height = "auto";
    el.style.height = `${Math.min(el.scrollHeight, 168)}px`;
  }

  function applyWorkflow(template: WorkflowTemplate) {
    setInput(template.prompt);
    setTargetFormat(template.target ?? "");
    setGlobalError(null);
    const el = inputRef.current;
    if (el) { el.focus(); requestAnimationFrame(() => growTextarea(el)); }
  }

  async function handleAttach(directory: boolean) {
    try {
      const picked = await openDialog({
        multiple: !directory, directory,
        title: directory ? "选择要批量处理的文件夹" : "选择要处理的文件",
      });
      if (picked == null) return;
      const items: AgentAttachment[] = Array.isArray(picked)
        ? picked.map((path) => ({ path, name: basename(path), isDirectory: false }))
        : [{ path: picked, name: basename(picked), isDirectory: directory }];
      setAttachments((prev) => [...prev, ...items]);
    } catch (err) { setGlobalError(formatErr(err)); }
  }

  function removeAttachment(path: string) {
    setAttachments((prev) => prev.filter((item) => item.path !== path));
  }

  // ── 发送消息 → Agent Loop ───────────────────────────────────────

  async function handleSend() {
    const goal = input.trim();
    if (!goal && attachments.length === 0) return;
    if (!settingsReady) { setGlobalError(SETTINGS_INCOMPLETE); return; }

    let sid = activeRef.current;
    if (!sid) {
      // 自动创建 session
      try {
        const session = await invoke<{ id: string }>("agent_create_session");
        sid = session.id;
        const data: SessionData = { id: sid, title: goal.slice(0, 30) || "新会话", messages: [], createdAt: Date.now(), lastUsedAt: Date.now() };
        setSessions((prev) => ({ ...prev, [sid!]: data }));
        setActiveIdState(sid);
        setActiveId(sid);
        refreshBackendSessions();
      } catch (err) {
        setGlobalError(`创建会话失败: ${formatErr(err)}`);
        return;
      }
    }

    const userText = goal
      ? targetFormat ? `${goal}（目标格式: ${targetFormat}）` : goal
      : `处理附件文件`;

    // 更新标题
    if (sessions[sid]?.title === "新会话" && goal) {
      updateSessionTitle(sid, goal.slice(0, 30));
    }

    const userMsg: StreamMessage = { id: nextId(), role: "user", text: userText, status: "done", timestamp: Date.now() };
    appendMessage(sid, userMsg);

    setSending(true);
    setInput("");
    setAttachments([]);
    setTargetFormat("");
    setGlobalError(null);
    if (inputRef.current) inputRef.current.style.height = "auto";

    const assistantId = nextId();
    const assistantMsg: StreamMessage = { id: assistantId, role: "assistant", text: "正在思考…", status: "thinking", timestamp: Date.now() };
    appendMessage(sid, assistantMsg);

    let currentTool = "";
    const filePaths = attachments.map((a) => a.path);
    const channel = new Channel<AgentStreamEvent>();

    channel.onmessage = (event) => {
      updateMessage(sid, assistantId, (current) => {
        let next = { ...current };
        switch (event.kind) {
          case "thinking":
            next.text = event.data as string; next.status = "thinking"; break;
          case "action": {
            const d = event.data as { thought: string; tool: string; input: unknown };
            next.thought = d.thought;
            next.toolCall = { tool: d.tool, input: d.input };
            next.text = `🤔 ${d.thought}\n→ 调用: \`${d.tool}\``;
            break;
          }
          case "toolStart":
            currentTool = (event.data as { tool: string }).tool;
            next.text = `🔧 执行 ${currentTool}…`; next.status = "running"; break;
          case "toolProgress":
            next.text = `🔧 ${currentTool}: ${(event.data as { message: string }).message}`; break;
          case "toolEnd": {
            const d = event.data as { success: boolean; output: string; error: string | null };
            next.toolResult = { success: d.success, output: d.output, error: d.error ?? undefined };
            next.text = d.success ? `✅ ${currentTool} 执行成功` : `❌ ${currentTool} 失败: ${d.error ?? ""}`;
            next.status = d.success ? "done" : "error"; break;
          }
          case "summary":
            next.summary = event.data as string; next.text = event.data as string; next.status = "done"; break;
          case "error":
            next.error = (event.data as { message: string }).message;
            next.text = `⚠ ${next.error}`; break;
          case "done": break;
        }
        return next;
      });
    };

    try {
      const result = await invoke<AgentChatResult>("agent_chat", {
        sessionId: sid,
        message: userText,
        attachments: filePaths,
        targetFormat: targetFormat || null,
        settings,
        onEvent: channel,
      });
      updateMessage(sid, assistantId, (c) => ({
        ...c,
        text: result.summary || c.text,
        summary: result.summary,
        outputs: result.outputs,
        status: result.allSuccess ? "done" : "error",
      }));
    } catch (err) {
      const errText = formatErr(err);
      updateMessage(sid, assistantId, (c) => ({
        ...c,
        text: `任务失败: ${errText}`,
        error: errText,
        status: "error",
      }));
    } finally {
      setSending(false);
    }
  }

  // ── 消息增删改 ──────────────────────────────────────────────────

  function appendMessage(sid: string, msg: StreamMessage) {
    setSessions((prev) => {
      const s = prev[sid];
      if (!s) return prev;
      return { ...prev, [sid]: { ...s, messages: [...s.messages, msg], lastUsedAt: Date.now() } };
    });
  }

  function updateMessage(sid: string, msgId: string, updater: (m: StreamMessage) => StreamMessage) {
    setSessions((prev) => {
      const s = prev[sid];
      if (!s) return prev;
      const msgs = s.messages.map((m) => (m.id === msgId ? updater(m) : m));
      return { ...prev, [sid]: { ...s, messages: msgs, lastUsedAt: Date.now() } };
    });
  }

  async function handleReveal(path: string) {
    try {
      await revealItemInDir(path);
    } catch {
      // 文件可能已被清理，回退到打开父目录
      const parent = path.replace(/[/\\][^/\\]*$/, "");
      try {
        await revealItemInDir(parent);
      } catch (err2) {
        setGlobalError(`${formatErr(err2)}\n文件夹：${parent}`);
      }
    }
  }

  // ── 排序会话列表 ────────────────────────────────────────────────

  const sortedSessions = Object.values(sessions).sort((a, b) => b.lastUsedAt - a.lastUsedAt).slice(0, 30);
  const activeSession = activeId ? sessions[activeId] : null;
  const hasContext = attachments.length > 0 || input.trim().length > 0 || targetFormat.trim().length > 0;

  // ── 渲染 ────────────────────────────────────────────────────────

  return (
    <section className="ai-workspace" aria-label="Zuzu AI">
      {/* ── 侧栏 ──────────────────────────────── */}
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
            <span className="ai-side-logo"><Icon name="spark" /></span>
            <AnimatePresence>
              {!sideCollapsed && (
                <motion.div className="ai-side-brand-text" initial={{ opacity: 0, width: 0 }}
                  animate={{ opacity: 1, width: "auto" }} exit={{ opacity: 0, width: 0 }}
                  transition={{ duration: 0.2 }}>
                  <strong>Zuzu AI</strong>
                  <span>自动化转换工作台</span>
                </motion.div>
              )}
            </AnimatePresence>
          </div>
          <button type="button" className={`ai-side-collapse${sideCollapsed ? " is-collapsed" : ""}`}
            onClick={() => setSideCollapsed((v) => !v)} aria-label={sideCollapsed ? "展开侧栏" : "折叠侧栏"}>
            <Icon name="chevronLeft" />
          </button>
        </div>

        <AnimatePresence>
          {!sideCollapsed && (
            <motion.div key="sidebar-sections" initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }}
              transition={{ duration: 0.2 }} style={{ display: "flex", flexDirection: "column", gap: "14px", minHeight: 0, flex: 1 }}>

              <button type="button" className="ai-side-new" onClick={createNewSession}>
                <Icon name="plus" /> 新建会话
              </button>

              {/* ── 会话历史列表 ────────────────── */}
              <div className="ai-side-section ai-side-history">
                <p className="ai-side-label">
                  历史会话
                  {sortedSessions.length > 0 ? <span className="ai-side-count">{sortedSessions.length}</span> : null}
                </p>
                <ul className="ai-side-list ai-side-scroll">
                  {sortedSessions.length === 0 ? (
                    <li className="ai-side-empty">暂无会话，点击上方新建。</li>
                  ) : (
                    sortedSessions.map((s) => (
                      <li key={s.id} className={`ai-side-row ${s.id === activeId ? "active" : ""}`}>
                        <button type="button" className="ai-side-item" onClick={() => switchSession(s.id)}
                          title={s.title}>
                          <span className="ai-side-item-icon"><Icon name="folder" /></span>
                          <span className="ai-side-item-text">{s.title}</span>
                          <span className="ai-side-item-badge">{s.messages.length}</span>
                        </button>
                        <button type="button" className="ai-side-remove"
                          onClick={(e) => deleteSession(s.id, e)} aria-label="删除会话" title="删除会话">
                          <Icon name="close" />
                        </button>
                      </li>
                    ))
                  )}
                </ul>
              </div>

              {/* ── 快捷工作流 ──────────────────── */}
              <nav className="ai-side-section">
                <p className="ai-side-label">快捷工作流</p>
                <ul className="ai-side-list">
                  {WORKFLOWS.map((wf) => (
                    <li key={wf.id}>
                      <button type="button" className="ai-side-item" onClick={() => applyWorkflow(wf)}>
                        <span className="ai-side-item-icon"><Icon name={wf.icon} /></span>
                        <span className="ai-side-item-text">{wf.title}</span>
                      </button>
                    </li>
                  ))}
                </ul>
              </nav>
            </motion.div>
          )}
        </AnimatePresence>
      </motion.aside>

      {/* ── 主区域 ────────────────────────────── */}
      <div className="ai-main">
        <header className="ai-main-bar">
          <div className="ai-main-bar-title">
            <Icon name="folder" />
            <span className="ai-main-bar-label" title={activeId ?? ""}>
              {activeSession ? activeSession.title : "工作台"}
            </span>
            <span className="ai-main-bar-meta">
              {messages.length > 0 ? `${messages.length} 条消息` : "用自然语言描述需求，AI 自动执行"}
            </span>
          </div>
          <button type="button" className="ai-status"
            onClick={settingsReady ? undefined : onOpenSettings}
            title={settingsReady ? "LLM 已就绪" : "点击完成 LLM 设置"}>
            <span className={`ai-status-dot ${settingsReady ? "ok" : "warn"}`} />
            {settingsReady ? "就绪" : "待配置"}
          </button>
        </header>

        {!settingsReady ? <div className="ai-banner">{SETTINGS_INCOMPLETE}</div> : null}
        {globalError ? <div className="ai-banner ai-banner-error">{globalError}</div> : null}

        <div className="ai-stream" ref={scrollRef}>
          {messages.length === 0 ? (
            <Dashboard onPick={applyWorkflow} />
          ) : (
            <AnimatePresence initial={false}>
              {messages.map((msg) => (
                <motion.div key={msg.id} initial={{ opacity: 0, y: 8 }} animate={{ opacity: 1, y: 0 }}
                  transition={{ duration: 0.2, ease: "easeOut" }}>
                  <StreamBubble message={msg} sending={sending} onReveal={handleReveal} />
                </motion.div>
              ))}
            </AnimatePresence>
          )}
        </div>

        {/* ── 输入区 ──────────────────────────── */}
        <footer className="ai-dock">
          <div className="ai-palette">
            <div className="ai-palette-input">
              <span className="ai-palette-caret" aria-hidden>›</span>
              <textarea ref={inputRef} className="ai-textarea"
                placeholder="描述要自动化的转换，例如「把这个 mkv 压成 mp4」…"
                value={input} rows={1}
                onChange={(e) => { setInput(e.target.value); growTextarea(e.target); }}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
                    e.preventDefault(); handleSend();
                  }
                }} />
            </div>
            {attachments.length > 0 ? (
              <div className="ai-palette-context">
                {attachments.map((a) => (
                  <span key={a.path} className="ai-chip">
                    <Icon name={a.isDirectory ? "openFolder" : "folder"} />
                    <span title={a.path}>{a.name}</span>
                    <button type="button" aria-label="移除" onClick={() => removeAttachment(a.path)}>
                      <Icon name="close" />
                    </button>
                  </span>
                ))}
              </div>
            ) : null}
            <div className="ai-palette-bar">
              <div className="ai-palette-tools">
                <button type="button" className="ai-icon-btn" onClick={() => handleAttach(false)} title="添加文件"><Icon name="attach" /></button>
                <button type="button" className="ai-icon-btn" onClick={() => handleAttach(true)} title="添加文件夹"><Icon name="openFolder" /></button>
                <input className="ai-target" placeholder="目标格式（可选）" value={targetFormat}
                  onChange={(e) => setTargetFormat(e.target.value)} />
              </div>
              <button type="button" className="ai-send" onClick={handleSend} disabled={sending || !activeId}>
                {sending ? "执行中" : "发送"} <Icon name="send" />
              </button>
            </div>
          </div>
          <p className="ai-dock-hint">Ctrl + Enter 发送 · Agent 自动选择工具并修复错误</p>
        </footer>
      </div>
    </section>
  );
}

// ── 空状态 ────────────────────────────────────────────────────────

function Dashboard({ onPick }: { onPick: (t: WorkflowTemplate) => void }) {
  return (
    <motion.div className="ai-dash" initial={{ opacity: 0, y: 6 }} animate={{ opacity: 1, y: 0 }} transition={{ duration: 0.3 }}>
      <div className="ai-dash-head"><h1>要自动化什么？</h1><p>选择一个工作流，或直接在下方命令行描述你的需求。</p></div>
      <div className="ai-dash-grid">
        {WORKFLOWS.map((wf, i) => (
          <motion.button type="button" key={wf.id} className="ai-dash-card" onClick={() => onPick(wf)}
            initial={{ opacity: 0, y: 8 }} animate={{ opacity: 1, y: 0 }}
            transition={{ delay: 0.04 * i, duration: 0.25 }}>
            <span className="ai-dash-card-top">
              <span className="ai-dash-card-icon"><Icon name={wf.icon} /></span>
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

// ── 消息气泡 ──────────────────────────────────────────────────────

function StreamBubble({ message, sending, onReveal }: {
  message: StreamMessage; sending: boolean; onReveal: (path: string) => void;
}) {
  if (message.role === "user") {
    return (
      <article className="ai-entry ai-entry-user">
        <div className="ai-entry-gutter"><span className="ai-entry-mark"><Icon name="send" /></span></div>
        <div className="ai-entry-body"><span className="ai-entry-role">请求</span><p>{message.text}</p></div>
      </article>
    );
  }

  const statusIcon = message.status === "thinking" ? "⏳"
    : message.status === "running" ? "🔧"
    : message.status === "error" && !message.toolResult?.success ? "❌" : "✅";

  return (
    <article className="ai-entry ai-entry-ai">
      <div className="ai-entry-gutter"><span className="ai-entry-mark"><Icon name="spark" /></span></div>
      <div className="ai-entry-body">
        <span className="ai-entry-role">
          {message.toolCall ? `Agent · ${message.toolCall.tool}`
            : message.status === "thinking" ? "Agent · 思考中" : "Agent"}
        </span>
        {message.thought ? (
          <details className="ai-entry-fold" open>
            <summary>💭 思考过程</summary>
            <div className="ai-entry-fold-body"><p className="ai-thought">{message.thought}</p></div>
          </details>
        ) : null}
        <p>{statusIcon} {message.text}</p>
        {message.toolCall ? (
          <details className="ai-entry-fold">
            <summary>🔍 工具调用: {message.toolCall.tool}</summary>
            <div className="ai-entry-fold-body">
              <CodeBlock language="json" code={JSON.stringify(message.toolCall.input, null, 2)} runnable={false} />
            </div>
          </details>
        ) : null}
        {message.toolResult ? (
          <details className="ai-entry-fold" open={!message.toolResult.success}>
            <summary>{message.toolResult.success ? "📋 执行输出" : "⚠ 错误详情"}</summary>
            <div className="ai-entry-fold-body">
              {message.toolResult.error ? <pre className="ai-entry-error">{message.toolResult.error}</pre> : null}
              {message.toolResult.output ? <pre className="ai-entry-output">{truncate(message.toolResult.output, 2000)}</pre> : null}
            </div>
          </details>
        ) : null}
        {message.outputs && message.outputs.length > 0 ? (
          <div className="plan-output">
            {message.outputs.map((p) => (
              <div key={p} className="plan-output-row">
                <span className="plan-output-label">输出：</span>
                <span className="plan-output-path" title={p}>{basename(p) || p}</span>
                <button className="plan-output-reveal" type="button" onClick={() => onReveal(p)}>
                  <Icon name="openFolder" />
                </button>
              </div>
            ))}
          </div>
        ) : null}
        {(message.status === "thinking" || message.status === "running") ? (
          <div className="plan-progress" role="progressbar" aria-busy="true">
            <div className="plan-progress-track"><div className="plan-progress-fill" /></div>
          </div>
        ) : null}
      </div>
    </article>
  );
}

// ── 工具函数 ──────────────────────────────────────────────────────

function basename(path: string): string {
  const i = Math.max(path.lastIndexOf("\\"), path.lastIndexOf("/"));
  return path.slice(i + 1);
}

function truncate(s: string, limit: number): string {
  return s.length <= limit ? s : s.slice(0, limit) + "…（已截断）";
}

function formatErr(err: unknown): string {
  if (typeof err === "string") return err;
  if (err && typeof err === "object") {
    const e = err as Record<string, unknown>;
    if (typeof e.message === "string") return e.message;
    if (typeof e.kind === "string") {
      const d = e.detail;
      if (typeof d === "string") return `${e.kind}: ${d}`;
      return String(e.kind);
    }
  }
  return String(err);
}
