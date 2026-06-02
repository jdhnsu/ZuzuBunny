//! 新 Agent Loop 的前端 Hook。
//! 用法：
//!   const { send, events, sessionId, createSession } = useAgentChat(settings);
//!   await createSession();                                 // 创建后端 session
//!   await send("把 PNG 转成 WebP", ["/path/file.png"]);     // 发送消息，流式接收

import { Channel, invoke } from "@tauri-apps/api/core";
import { useCallback, useRef, useState } from "react";
import type {
  AgentChatResult,
  AgentStreamEvent,
  AgentSession,
  AgentSettings,
} from "../types";

export type AgentChatState = {
  /** 当前后端 session_id，null 表示尚未创建 */
  sessionId: string | null;
  /** 流式事件列表 */
  events: AgentStreamEvent[];
  /** 是否正在发送 */
  sending: boolean;
  /** 最终结果 */
  lastResult: AgentChatResult | null;
  /** 错误信息 */
  error: string | null;
};

export function useAgentChat(settings: AgentSettings) {
  const [state, setState] = useState<AgentChatState>({
    sessionId: null,
    events: [],
    sending: false,
    lastResult: null,
    error: null,
  });

  const stateRef = useRef(state);
  stateRef.current = state;

  /** 创建后端 session，返回 session_id。前端应持久化此 ID（如存 localStorage）。 */
  const createSession = useCallback(async () => {
    setState((prev) => ({ ...prev, error: null }));
    try {
      const session = await invoke<AgentSession>("agent_create_session");
      setState((prev) => ({
        ...prev,
        sessionId: session.id,
        events: [],
        lastResult: null,
      }));
      return session.id;
    } catch (err) {
      setState((prev) => ({
        ...prev,
        error: `创建会话失败: ${formatErr(err)}`,
      }));
      return null;
    }
  }, []);

  /** 切换/恢复已有 session */
  const restoreSession = useCallback(
    async (sessionId: string) => {
      setState((prev) => ({ ...prev, error: null }));
      try {
        // 仅验证 session 存在
        await invoke<AgentSession>("agent_get_session", {
          sessionId,
        });
        setState((prev) => ({
          ...prev,
          sessionId,
          events: [],
          lastResult: null,
        }));
      } catch {
        setState((prev) => ({
          ...prev,
          error: `会话 ${sessionId} 不存在或已过期`,
        }));
      }
    },
    [],
  );

  /** 发送消息到当前 session，通过 callback 接收流式事件 */
  const send = useCallback(
    async (
      message: string,
      attachments: string[] = [],
      targetFormat?: string,
      onEvent?: (event: AgentStreamEvent) => void,
    ): Promise<AgentChatResult | null> => {
      const sid = stateRef.current.sessionId;
      if (!sid) {
        setState((prev) => ({
          ...prev,
          error: "请先创建会话",
        }));
        return null;
      }

      setState((prev) => ({
        ...prev,
        sending: true,
        error: null,
        events: [],
        lastResult: null,
      }));

      const channel = new Channel<AgentStreamEvent>();
      channel.onmessage = (event) => {
        setState((prev) => ({
          ...prev,
          events: [...prev.events, event],
        }));
        onEvent?.(event);
      };

      try {
        const result = await invoke<AgentChatResult>("agent_chat", {
          sessionId: sid,
          message,
          attachments,
          targetFormat: targetFormat || null,
          settings,
          onEvent: channel,
        });
        setState((prev) => ({
          ...prev,
          sending: false,
          lastResult: result,
        }));
        return result;
      } catch (err) {
        const msg = formatErr(err);
        setState((prev) => ({
          ...prev,
          sending: false,
          error: msg,
        }));
        return null;
      }
    },
    [settings],
  );

  return {
    ...state,
    createSession,
    restoreSession,
    send,
  };
}

function formatErr(err: unknown): string {
  if (typeof err === "string") return err;
  if (err && typeof err === "object") {
    const e = err as Record<string, unknown>;
    if (typeof e.message === "string") return e.message;
    if (typeof e.kind === "string") {
      const detail = e.detail;
      if (typeof detail === "string") return `${e.kind}: ${detail}`;
      return String(e.kind);
    }
  }
  return String(err);
}
