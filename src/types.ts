export type ConvertMode = "single" | "batch";

export type PreviewBatchResult = {
  outDir: string;
  sourceFormat: string;
  targetFormat: string;
  files: BatchFileInfo[];
  totalCount: number;
  skippedUnsupported: number;
};

export type BatchFileInfo = {
  name: string;
  inputPath: string;
  outputPath: string;
  sizeBytes: number;
};

export type BatchConvertTask = {
  index: number;
  inputPath: string;
  outputPath: string;
};

export type BatchProgress = {
  stage: "converting" | "done";
  total: number;
  completed: number;
  failed: number;
  currentFile: string | null;
  currentProgress: number | null;
  overallProgress: number;
  message: string | null;
};

export type BatchItemResult = {
  index: number;
  inputPath: string;
  outputPath: string;
  success: boolean;
  durationMs: number;
  error: string | null;
};

export type ToolCategory = "video" | "image" | "document" | "archive";

export type ToolItem = {
  id: ToolCategory;
  title: string;
  formats: string[];
  description: string;
  /** 该工具类别依赖的插件工具名（可选）。未列出则表示核心资源已捆绑。 */
  pluginTools?: string[];
};

export type ConvertStatus = "idle" | "ready" | "converting" | "success" | "error";

export type SelectedFile = {
  path: string;
  name: string;
};

export type ConversionOutput = {
  outputPath: string;
  durationMs: number;
  statusCode: number;
  stdout: string;
  stderr: string;
};

export type ProgressStage = "starting" | "running" | "finishing";

export type ProgressUpdate = {
  stage: ProgressStage;
  progress: number | null;
  message: string | null;
};

export type AppView = "home" | ToolCategory;

export type AgentSettings = {
  baseUrl: string;
  apiKey: string;
  model: string;
  temperature: number;
  mcpEnabled: boolean;
  mcpPort: number;
};

export const DEFAULT_AGENT_SETTINGS: AgentSettings = {
  baseUrl: "https://api.openai.com/v1",
  apiKey: "",
  model: "gpt-4o-mini",
  temperature: 0.15,
  mcpEnabled: false,
  mcpPort: 3015,
};

export type AgentAttachment = {
  path: string;
  name: string;
  isDirectory: boolean;
};

export type AgentPlan = {
  selectedTool: string;
  executableArgs: string[];
  hardwareAcceleration: {
    enabled: boolean;
    type: string;
  };
  riskAssessment: {
    level: "low" | "medium" | "high" | string;
    reason: string;
  };
  explanation: string;
  /** 后端有这个字段，前端"打开所在文件夹"会用到。 */
  outputPath: string;
};

/** 后端 ExecutionFailure 的对应类型。前端在调用 agent_repair 时构造它。 */
export type ExecutionFailure = {
  tool: string;
  args: string[];
  exitCode: number | null;
  stdoutTail: string;
  stderrTail: string;
  attemptedOutputPath: string;
  errorKind: string;
};

// ── 插件管理类型 ──

export type PluginStatus = "notInstalled" | "installed" | "upgrading" | "corrupted";

export type PluginInfo = {
  tool: string;
  status: PluginStatus;
  version?: string;
};

export type ZipProgress = {
  progress: number;
  message: string;
};

/** 后端 RepairResponse 的对应类型。 */
export type RepairResponse = {
  explanation: string;
  repairedPlan: AgentPlan | null;
};

/** 与后端 ChatMessage（client.rs）字面对齐。Role 小写。 */
export type AgentChatMessage = {
  role: "system" | "user" | "assistant";
  content: string;
};

/** 在原 AgentRequest 之外，前端发起 plan/repair 时还会带原始诉求。 */
export type AgentRequestPayload = {
  goal: string;
  attachments: string[];
  targetFormat: string | null;
};

/**
 * 单条消息。一个会话由若干条 Message 组成，按 `kind` × `role` 决定渲染形态：
 * - kind=plan: 用户的初始请求 / 助手返回的 plan
 * - kind=execution: 某个 plan 被实际运行后的结果（进度 / 输出 / 失败现场）
 * - kind=repair: 用户在失败后点"修复"触发的请求 / 助手返回的修复响应
 */
export type MessageKind = "plan" | "execution" | "repair";
export type MessageRole = "user" | "assistant";

export type AiMessageStatus =
  | "pending" // 等 LLM 回复
  | "planned" // 已拿到 plan，未运行
  | "running" // 正在执行
  | "success" // 执行成功
  | "error" // 执行失败 / 规划失败
  | "explained"; // repair 只给了 explanation，没给 repairedPlan

export type Message = {
  id: string;
  kind: MessageKind;
  role: MessageRole;
  text: string;

  // kind = plan (user)
  attachments?: AgentAttachment[];
  targetFormat?: string | null;

  // kind = plan | repair (assistant): the AgentPlan to run
  plan?: AgentPlan | null;
  // kind = repair (assistant): 修复说明
  explanation?: string;

  // 进度/状态：plan(assistant) | execution | repair(assistant)
  status?: AiMessageStatus;
  error?: string | null;

  // kind = execution: 指向 plan/repair 的 assistant 消息
  refMessageId?: string;
  executionOutput?: ConversionOutput | null;
  failureContext?: ExecutionFailure | null;
};

/**
 * 一个会话：相同（规范化后的）输入文件集合 + 目标格式 共用一段对话历史。
 * 同一文件丢回来时直接复用之前的 plan/repair 上下文，让 LLM 知道之前发生过什么。
 */
export type Session = {
  /** 由 `computeSessionSignature` 算出的稳定键。 */
  signature: string;
  /** 创建时间（ms）。 */
  createdAt: number;
  /** 最近一次活跃时间，用作 LRU 淘汰键。 */
  lastUsedAt: number;
  /** 该会话最初触发时用户选中的文件（用于在 UI 上显示会话名）。 */
  label: string;
  /** 触发本会话的原始诉求与文件清单——后续 repair 时还要复用它做探针。 */
  request: AgentRequestPayload;
  /** 全量消息流。 */
  messages: Message[];
};

/** 单会话最多保留 K 个"轮次"。一轮 = 一组 user/assistant。超出后从最旧开始砍。 */
export const SESSION_TURN_LIMIT = 12;
/** 最多保留 N 个会话；超出走 LRU 淘汰 lastUsedAt 最旧的。 */
export const SESSION_COUNT_LIMIT = 50;

// ── 新 Agent Loop 类型（与 Rust agent::types 对齐） ──────────────

/** agent_list_sessions 返回的会话摘要（与 Rust AgentSessionSummary 对齐 camelCase） */
export type AgentSessionSummary = {
  id: string;
  title: string;
  fileCount: number;
  messageCount: number;
  createdAt: string;
  updatedAt: string;
};

/** 从 Rust `agent_chat` 返回的会话摘要 */
export type AgentSession = {
  id: string;
  messages: { role: "system" | "user" | "assistant" | "tool"; content: string }[];
  workspacePath: string;
  attachedFiles: {
    id: string;
    path: string;
    summary: string | null;
    sizeBytes: number;
  }[];
  createdAt: string;
  updatedAt: string;
};

/** 流式事件，与 Rust `AgentStreamEvent` 对齐 */
export type AgentStreamEvent =
  | { kind: "thinking"; data: string }
  | { kind: "action"; data: { thought: string; tool: string; input: unknown } }
  | { kind: "toolStart"; data: { tool: string } }
  | { kind: "toolProgress"; data: { percent: number; message: string } }
  | { kind: "toolEnd"; data: { success: boolean; output: string; error: string | null } }
  | { kind: "summary"; data: string }
  | { kind: "error"; data: { message: string } }
  | { kind: "done"; data: { sessionId: string } };

/** agent_chat 最终返回 */
export type AgentChatResult = {
  sessionId: string;
  summary: string;
  totalSteps: number;
  allSuccess: boolean;
  outputs: string[];
};
