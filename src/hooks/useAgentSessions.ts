import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  type AgentChatMessage,
  type AgentRequestPayload,
  type Message,
  type Session,
  SESSION_COUNT_LIMIT,
  SESSION_TURN_LIMIT,
} from "../types";

const STORAGE_KEY = "zuzubunny.agentSessions.v1";

/**
 * 规范化单个路径，让 `C:/foo.mp4` 和 `C:\foo.mp4`、`c:/foo.mp4` 落到同一 token。
 *
 * Web 端没有真正的 `path.canonicalize()`，但因为我们的输入路径都来自
 * Tauri 的对话框/拖放（已经是绝对路径），用大小写折叠 + 分隔符归一化已经够稳。
 */
function normalizePathForKey(path: string): string {
  return path.trim().replace(/\\/g, "/").replace(/\/+$/, "").toLowerCase();
}

/**
 * 由「文件路径集合 + 目标格式」算出会话签名。同一组文件、同一格式 → 同签名 → 同会话。
 * 文件顺序无关，因此先 normalize 再排序。
 */
export function computeSessionSignature(
  paths: string[],
  targetFormat: string | null,
): string {
  const normalized = Array.from(new Set(paths.map(normalizePathForKey))).sort();
  const target = (targetFormat ?? "").trim().toLowerCase();
  return `${target}::${normalized.join("|")}`;
}

/** 单会话内消息总数上限：K 轮 user/assistant 各算一条。execution 单独计数，不挤占轮次预算。 */
const MAX_NON_EXECUTION_MESSAGES = SESSION_TURN_LIMIT * 2;

/**
 * 触发 12 轮上限时，把最旧的 user/assistant 对裁掉，但保留所有 execution 消息（它们和 plan 一一绑定）。
 */
function trimSessionMessages(messages: Message[]): Message[] {
  const nonExecution = messages.filter((m) => m.kind !== "execution");
  if (nonExecution.length <= MAX_NON_EXECUTION_MESSAGES) return messages;
  const overflow = nonExecution.length - MAX_NON_EXECUTION_MESSAGES;
  const dropIds = new Set(nonExecution.slice(0, overflow).map((m) => m.id));
  return messages.filter((m) => !dropIds.has(m.id) && !(m.refMessageId && dropIds.has(m.refMessageId)));
}

/** LRU 淘汰：会话数超 N 时，把 lastUsedAt 最早的踢掉。 */
function evictLru(sessions: Record<string, Session>): Record<string, Session> {
  const entries = Object.entries(sessions);
  if (entries.length <= SESSION_COUNT_LIMIT) return sessions;
  entries.sort((a, b) => b[1].lastUsedAt - a[1].lastUsedAt);
  return Object.fromEntries(entries.slice(0, SESSION_COUNT_LIMIT));
}

function loadFromStorage(): Record<string, Session> {
  if (typeof window === "undefined") return {};
  try {
    const raw = window.localStorage.getItem(STORAGE_KEY);
    if (!raw) return {};
    const parsed = JSON.parse(raw) as Record<string, Session>;
    if (!parsed || typeof parsed !== "object") return {};
    return parsed;
  } catch {
    return {};
  }
}

function saveToStorage(sessions: Record<string, Session>) {
  if (typeof window === "undefined") return;
  try {
    window.localStorage.setItem(STORAGE_KEY, JSON.stringify(sessions));
  } catch {
    /* 隐私模式 / 配额满，忽略 */
  }
}

/**
 * 把一个会话的消息流转成 LLM 多轮历史。
 *
 * 规则：
 * - kind=plan, role=user → user 消息（"用户的需求 ..."）；
 * - kind=plan, role=assistant + 有 plan → assistant 消息（plan 的 JSON）；
 * - kind=repair, role=assistant + 已 explained → assistant 消息（{explanation, repairedPlan?}）；
 * - kind=execution → 不直接进 history，但它的失败现场会嵌进下一条 user(repair) 消息里。
 *
 * 不带入失败消息的纯文本：失败现场用结构化 ExecutionFailure 单独发，避免重复。
 */
export function buildChatHistory(messages: Message[]): AgentChatMessage[] {
  const history: AgentChatMessage[] = [];
  for (const m of messages) {
    if (m.kind === "plan" && m.role === "user") {
      history.push({
        role: "user",
        content: serializeUserPlan(m),
      });
    } else if (m.kind === "plan" && m.role === "assistant" && m.plan) {
      history.push({
        role: "assistant",
        content: JSON.stringify(m.plan),
      });
    } else if (m.kind === "repair" && m.role === "user" && m.failureContext) {
      history.push({
        role: "user",
        content: serializeUserRepair(m),
      });
    } else if (m.kind === "repair" && m.role === "assistant") {
      history.push({
        role: "assistant",
        content: JSON.stringify({
          explanation: m.explanation ?? "",
          repairedPlan: m.plan ?? null,
        }),
      });
    }
  }
  return history;
}

function serializeUserPlan(m: Message): string {
  const target = m.targetFormat ? `\n目标格式：${m.targetFormat}` : "";
  const attachments = m.attachments?.length
    ? `\n输入：${m.attachments.map((a) => a.path).join(", ")}`
    : "";
  return `用户需求：${m.text}${target}${attachments}`;
}

function serializeUserRepair(m: Message): string {
  const f = m.failureContext!;
  return [
    "上一轮 plan 执行失败，请修复：",
    `tool=${f.tool}`,
    `exitCode=${f.exitCode ?? "(unknown)"}`,
    `errorKind=${f.errorKind}`,
    "stderr_tail:",
    f.stderrTail || "(empty)",
  ].join("\n");
}

export type SelectedSession = {
  signature: string;
  /** 进入此次操作前已有的消息（用来给 LLM 当 history）。**不**包含当前调用新追加的消息。 */
  priorMessages: Message[];
  isNew: boolean;
};

export type UseAgentSessionsApi = {
  sessions: Session[];
  currentSession: Session | null;
  selectOrCreate: (request: AgentRequestPayload) => SelectedSession;
  selectExisting: (signature: string) => Session | null;
  appendMessage: (signature: string, message: Message) => void;
  updateMessage: (
    signature: string,
    messageId: string,
    patch: Partial<Message>,
  ) => void;
  clearCurrent: () => void;
  removeSession: (signature: string) => void;
};

export function useAgentSessions(): UseAgentSessionsApi {
  const [store, setStore] = useState<Record<string, Session>>(loadFromStorage);
  const [currentSignature, setCurrentSignature] = useState<string | null>(null);

  // 持久化：每次 store 变化就回写。debounce 不必要，量级很小。
  const skipFirstSave = useRef(true);
  useEffect(() => {
    if (skipFirstSave.current) {
      skipFirstSave.current = false;
      return;
    }
    saveToStorage(store);
  }, [store]);

  const sessions = useMemo(
    () =>
      Object.values(store).sort((a, b) => b.lastUsedAt - a.lastUsedAt),
    [store],
  );

  const currentSession = currentSignature ? store[currentSignature] ?? null : null;

  const selectOrCreate = useCallback(
    (request: AgentRequestPayload): SelectedSession => {
      const signature = computeSessionSignature(
        request.attachments,
        request.targetFormat,
      );
      const now = Date.now();
      // `setStore` 的 updater 在 React 18 下是同步调用的；这里借它一次性
      // 完成"读旧 / 写新"，避免 closure 拿到 stale `store`。
      let snapshot: SelectedSession = {
        signature,
        priorMessages: [],
        isNew: true,
      };
      setStore((prev) => {
        const existing = prev[signature];
        if (existing) {
          snapshot = {
            signature,
            priorMessages: existing.messages,
            isNew: false,
          };
          return evictLru({
            ...prev,
            // 同会话内用户可能改了目标格式 / 文字描述：保留 request 的最新版本，
            // 让后端再 probe 时拿到新输入。
            [signature]: { ...existing, lastUsedAt: now, request },
          });
        }
        const label = request.attachments[0]
          ? basename(request.attachments[0])
          : request.goal.slice(0, 24) || "新会话";
        snapshot = { signature, priorMessages: [], isNew: true };
        return evictLru({
          ...prev,
          [signature]: {
            signature,
            createdAt: now,
            lastUsedAt: now,
            label,
            request,
            messages: [],
          },
        });
      });
      setCurrentSignature(signature);
      return snapshot;
    },
    [],
  );

  const selectExisting = useCallback(
    (signature: string): Session | null => {
      const found = store[signature] ?? null;
      if (found) setCurrentSignature(signature);
      return found;
    },
    [store],
  );

  const appendMessage = useCallback(
    (signature: string, message: Message) => {
      setStore((prev) => {
        const target = prev[signature];
        if (!target) return prev;
        const merged = trimSessionMessages([...target.messages, message]);
        return {
          ...prev,
          [signature]: {
            ...target,
            messages: merged,
            lastUsedAt: Date.now(),
          },
        };
      });
    },
    [],
  );

  const updateMessage = useCallback(
    (signature: string, messageId: string, patch: Partial<Message>) => {
      setStore((prev) => {
        const target = prev[signature];
        if (!target) return prev;
        const messages = target.messages.map((msg) =>
          msg.id === messageId ? ({ ...msg, ...patch } as Message) : msg,
        );
        return {
          ...prev,
          [signature]: {
            ...target,
            messages,
            lastUsedAt: Date.now(),
          },
        };
      });
    },
    [],
  );

  const clearCurrent = useCallback(() => {
    setCurrentSignature(null);
  }, []);

  const removeSession = useCallback(
    (signature: string) => {
      setStore((prev) => {
        if (!prev[signature]) return prev;
        const next = { ...prev };
        delete next[signature];
        return next;
      });
      setCurrentSignature((cur) => (cur === signature ? null : cur));
    },
    [],
  );

  return {
    sessions,
    currentSession,
    selectOrCreate,
    selectExisting,
    appendMessage,
    updateMessage,
    clearCurrent,
    removeSession,
  };
}

function basename(path: string): string {
  const separatorIndex = Math.max(path.lastIndexOf("\\"), path.lastIndexOf("/"));
  return path.slice(separatorIndex + 1);
}
