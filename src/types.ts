export type ToolCategory = "video" | "image" | "document" | "archive";

export type ToolItem = {
  id: ToolCategory;
  title: string;
  formats: string[];
  description: string;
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
};

export const DEFAULT_AGENT_SETTINGS: AgentSettings = {
  baseUrl: "https://api.openai.com/v1",
  apiKey: "",
  model: "gpt-4o-mini",
  temperature: 0.15,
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
};

export type AiMessageStatus = "pending" | "planned" | "running" | "success" | "error";

export type AiMessage =
  | {
      id: string;
      role: "user";
      text: string;
      attachments: AgentAttachment[];
      targetFormat: string | null;
    }
  | {
      id: string;
      role: "assistant";
      text: string;
      plan: AgentPlan | null;
      status: AiMessageStatus;
      error: string | null;
      executionOutput: ConversionOutput | null;
    };
