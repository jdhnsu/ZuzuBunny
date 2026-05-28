# ZuzuBunny

基于 Tauri 2 + React 19 + TypeScript 的桌面媒体格式转换器，支持 AI 自然语言驱动和 MCP Server 集成。

---

## 功能概览

- **全格式覆盖** — 视频、图片、文档、压缩包，四大类别全格式转换
- **硬件加速** — 自动检测 NVIDIA / AMD / Intel / Apple GPU，智能选择最佳编码器
- **Zuzu Agent** — 自然语言输入，LLM 自动规划转换命令并执行
- **MCP Server** — 作为本地 MCP 服务，供 Cursor / Windsurf 等 AI 编辑器调用
- **插件系统** — Pandoc / Calibre / LibreOffice 按需安装，ZIP 导入即用
- **中文界面** — 原生中文 UI，当前仅支持 Windows

---

## 格式支持

### 视频 (FFmpeg)

| 支持格式 | 引擎 |
|---------|------|
| MP4, MKV, MOV, AVI, WEBM, FLV, WMV, M4V, MPG, MPEG, TS, GIF | FFmpeg |

硬件编码器支持 H.264 / HEVC / AV1 / VP9，根据 GPU 自动选择最优编码器。

### 图片 (Resvg / Vips / ImageMagick)

| 引擎 | 输入格式 | 输出格式 |
|-----|---------|---------|
| **Resvg** | SVG | PNG, JPG, WEBP, BMP, TIFF, GIF |
| **Vips** | SVG, EPS, PSD, HEIC, AVIF | PNG, JPG, WEBP, GIF, BMP, TIFF |
| **ImageMagick** | PNG, JPG, WEBP, GIF, BMP, TIFF, ICO, PDF, SVG | 同输入 |

优先级: Resvg > Vips > ImageMagick

### 文档 (Pandoc / Calibre / LibreOffice)

| 引擎 | 输入格式 | 输出格式 | 安装方式 |
|-----|---------|---------|---------|
| **Pandoc** | MD, HTML, DOCX, ODT, RTF, EPUB, LaTeX, RST, IPYNB | 同输入 + PDF, PPTX | 插件安装 |
| **Calibre** | PDF, EPUB, MOBI, AZW3, FB2 | DOCX, HTMLZ, RTF, TXT 等 | 插件安装 |
| **LibreOffice** | DOC, DOCX, ODT, XLS, XLSX, ODS, CSV, PPT, PPTX, ODP, PDF | 同输入 | 插件安装 |

优先级: Pandoc > Calibre > LibreOffice > Pandoc (fallback)

### 压缩包 (纯 Rust 实现)

| 格式 | 库 |
|-----|---|
| ZIP | `zip` crate |
| 7Z | `sevenz-rust` crate |
| TAR | `tar` crate |

压缩功能：接受任意文件/目录，生成对应格式压缩包。无需外部 7za.exe。

---

## 硬件检测机制

### 检测流程

```
ffmpeg -hide_banner -encoders
        ↓
解析可用编码器列表 (cached per ffmpeg binary)
        ↓
与硬件编码器候选表匹配
        ↓
返回 HardwareCapabilities { vendors, encoders, cpu_threads }
```

### GPU 厂商识别

| 厂商 | 编码器前缀 | 硬件加速枚举 |
|-----|-----------|-------------|
| NVIDIA | `h264_nvenc`, `hevc_nvenc`, `av1_nvenc` | `nvidia` / `nvenc` / `cuda` |
| AMD | `h264_amf`, `hevc_amf`, `av1_amf` | `amd` / `amf` |
| Intel | `h264_qsv`, `hevc_qsv`, `av1_qsv`, `vp9_qsv` | `intel` / `qsv` |
| Apple | `h264_videotoolbox`, `hevc_videotoolbox` | `apple` / `videotoolbox` / `vt` |
| Software | `libx264`, `libx265`, `libsvtav1`, `libvpx-vp9` | `none` |

### 编码器选择策略

```
HwAccel::Auto → 优先尝试硬件编码器 → 失败则 fallback 到软件编码器
HwAccel::None → 仅使用软件编码器
HwAccel::Nvidia → 仅使用 NVIDIA，不可用则返回 None
HwAccel::Amd   → 仅使用 AMD，不可用则返回 None
HwAccel::Intel → 仅使用 Intel，不可用则返回 None
HwAccel::Apple → 仅使用 Apple VideoToolbox，不可用则返回 None
```

### CPU 检测

通过 `std::thread::available_parallelism()` 获取逻辑线程数，用于 FFmpeg 多线程编码参数设置。

---

## Zuzu Agent 设计

### 架构

```
用户自然语言请求
    ↓
Prober (探测文件元数据 + 硬件能力)
    ↓
Prompt Builder (组装 system prompt + user prompt)
    ↓
OpenAI-Compatible Client (发送到 LLM)
    ↓
AgentPlan (结构化 JSON 响应)
    ↓
Validator (安全白名单校验)
    ↓
Runner (通过转换工具执行)
```

### 三阶段流程

#### 1. 规划 (Plan)

- `Prober::probe()` 收集输入文件元数据（路径、大小、格式）和硬件能力
- `build_system_prompt()` 生成包含工具白名单、硬件信息、JSON Schema 的系统提示
- `build_user_prompt()` 生成包含用户目标、文件元数据、目标格式的用户提示
- LLM 返回结构化 `AgentPlan` JSON

#### 2. 执行 (Execute)

- `validate_args()` 检查危险 Shell 令牌 (`|`, `&`, `;`, `>`, `$(` 等)
- `RunnerRegistry::dispatch()` 路由到对应 Runner：
  - `ArchiveRunner` → 7z (内置 Rust 归档器)
  - `ExeRunner` → ffmpeg / magick / pandoc / ebook-convert / soffice

#### 3. 修复 (Repair)

执行失败时，将失败上下文（工具、参数、退出码、stderr/stdout 尾部）发回 LLM，LLM 可：
- 返回 `explanation` — 仅说明原因
- 返回 `repairedPlan` — 修正参数或更换工具

### AgentPlan 结构

```rust
pub struct AgentPlan {
    pub selected_tool: String,           // "ffmpeg" / "magick" / "7z" / "pandoc"
    pub executable_args: Vec<String>,    // CLI 参数 (不含可执行文件名)
    pub hardware_acceleration: HardwareAccelerationDecision,
    pub risk_assessment: RiskAssessment,
    pub explanation: String,             // 中文解释
    pub output_path: String,             // 最终输出路径
}
```

### 安全模型

- **Shell 令牌黑名单**: `|`, `&`, `&&`, `||`, `;`, `>`, `>>`, `<`, `<<`, `` ` ``, `$(`, `${`
- **工具白名单**: `ffmpeg`, `magick`, `7z` (核心) + `pandoc`, `ebook-convert`, `soffice` (插件)
- **路径安全**: 所有工具路径通过 `tool_path()` 校验，确保不逃逸出 `resources_root`

### 会话管理

- 相同文件 + 相同格式 = 同一会话
- 单会话最多 12 轮对话
- 全局最多 50 个会话，LRU 淘汰

---

## MCP Server 设计

### 架构

基于 **Axum** 的嵌入式 HTTP/SSE 服务器，运行在 Tauri 应用内部。

```
AI 编辑器 (Cursor / Windsurf)
    ↓ SSE 连接
MCP Server (127.0.0.1:3015)
    ↓ JSON-RPC 2.0
convert_media 工具
    ↓
ConverterContext → FFmpeg / ImageMagick / 7z
```

### 端点

| 方法 | 路径 | 说明 |
|-----|------|------|
| GET | `/mcp` | SSE 端点 (握手) |
| GET | `/mcp/sse` | SSE 端点 (别名) |
| POST | `/mcp/message` | JSON-RPC 消息处理 |
| GET | `/mcp/doc` | HTML 文档页面 |

### SSE 会话流程

1. 客户端连接 `/mcp` 建立 SSE
2. 服务端生成 UUID session ID
3. 发送 `endpoint` 事件: `/mcp/message?session_id={uuid}`
4. 客户端发送 JSON-RPC 请求到消息端点
5. 服务端通过 SSE `message` 事件流式返回
6. SSE 连接断开时自动清理会话 (RAII `SessionGuard`)

### JSON-RPC 方法

| 方法 | 说明 |
|-----|------|
| `initialize` | 返回服务器信息和能力 |
| `notifications/initialized` | 空操作 |
| `ping` | 返回 pong |
| `tools/list` | 返回可用工具列表 |
| `tools/call` | 执行工具 |

### convert_media 工具

```json
{
    "name": "convert_media",
    "description": "转换媒体文件格式",
    "inputSchema": {
        "type": "object",
        "properties": {
            "input":  "输入文件绝对路径",
            "format": "目标格式扩展名",
            "output": "可选，输出路径",
            "options": "可选，转换参数"
        },
        "required": ["input", "format"]
    }
}
```

### 配置

配置文件: `%APPDATA%/zuzubunny/mcp_config.json`

```json
{
    "enabled": true,
    "port": 3015
}
```

应用启动时若 `enabled=true` 则自动启动 MCP Server。

---

## 开发

### 前置要求

- [Node.js](https://nodejs.org/) + [pnpm](https://pnpm.io/)
- [Rust](https://rustup.rs/)
- [Tauri Prerequisites](https://v2.tauri.app/start/prerequisites/)

### 常用命令

```bash
# 前端开发 (仅 Vite)
pnpm dev

# 完整 Tauri 开发 (推荐)
pnpm tauri dev

# TypeScript 检查 + 前端构建
pnpm build

# 生产打包
pnpm tauri build

# Rust 单元测试
cd src-tauri && cargo test

# Rust 集成测试 (需要 resources/ 下有实际工具)
cd src-tauri && cargo test --test converter_backend -- --nocapture
```

### 目录结构

```
ZuzuBunny/
├── src/                          # React 前端
│   ├── components/
│   │   ├── ConverterPanel.tsx    # 手动转换面板
│   │   ├── ZuzuAiPanel.tsx       # AI Agent 面板
│   │   └── SettingsModal.tsx     # 设置 (AI / 插件 / MCP)
│   ├── data/tools.ts             # 格式支持数据
│   └── types.ts                  # 共享类型定义
├── src-tauri/
│   ├── src/
│   │   ├── converter/            # 转换器模块
│   │   │   ├── video.rs          # FFmpeg 视频转换
│   │   │   ├── image/            # Resvg/Vips/ImageMagick
│   │   │   ├── document/         # Pandoc/Calibre/LibreOffice
│   │   │   └── archive.rs        # 纯 Rust 压缩
│   │   ├── agent/                # Zuzu Agent (AI 规划执行)
│   │   │   ├── mod.rs            # 三阶段流程
│   │   │   ├── client.rs         # OpenAI 兼容客户端
│   │   │   ├── prompt.rs         # Prompt 工程
│   │   │   ├── prober.rs         # 硬件 + 文件探测
│   │   │   └── runner/           # 执行器
│   │   ├── mcp/                  # MCP Server
│   │   │   ├── mod.rs            # 配置管理
│   │   │   ├── router.rs         # HTTP/SSE 路由
│   │   │   ├── server.rs         # JSON-RPC 处理
│   │   │   └── tools.rs          # convert_media 工具
│   │   └── system/hardware.rs    # 硬件检测模块
│   └── resources/                # 捆绑的 CLI 工具
│       ├── ffmpeg/
│       ├── ImageMagick/
│       └── 7-Zip/
└── package.json
```

---

## 技术栈

| 层 | 技术 |
|---|-----|
| 桌面框架 | Tauri 2 |
| 前端 | React 19 + TypeScript + Vite |
| 后端 | Rust (Tokio 异步运行时) |
| 视频转换 | FFmpeg (硬件加速) |
| 图片转换 | Resvg / Vips / ImageMagick |
| 文档转换 | Pandoc / Calibre / LibreOffice (插件) |
| 压缩 | zip / sevenz-rust / tar (纯 Rust) |
| MCP Server | Axum + SSE + JSON-RPC 2.0 |
| AI Agent | OpenAI-Compatible API (支持 Ollama / vLLM / DeepSeek / DashScope) |

---

## 开源致谢

ZuzuBunny 的核心转换能力依赖以下优秀的开源项目，感谢所有贡献者。

### 核心转换引擎

| 工具 | 用途 | 许可证 | 项目地址 |
|-----|------|-------|---------|
| **FFmpeg** | 视频/音频转换、硬件加速编码 | LGPL/GPL | [ffmpeg.org](https://ffmpeg.org/) |
| **ImageMagick** | 图片格式转换、批量处理 | Apache 2.0 | [imagemagick.org](https://imagemagick.org/) |
| **Resvg** | SVG 渲染，高质量矢量图转位图 | MPL 2.0 | [github.com/nicolo-ribaudo/resvg](https://github.com/nicolo-ribaudo/resvg) |
| **libvips** | 高性能图片处理，低内存占用 | LGPL 2.1+ | [github.com/libvips/libvips](https://github.com/libvips/libvips) |
| **Pandoc** | 通用文档格式转换 (MD/DOCX/EPUB/LaTeX 等) | GPL 2.0 | [pandoc.org](https://pandoc.org/) |
| **Calibre** | 电子书格式转换 (EPUB/MOBI/AZW3 等) | GPL 3.0 | [calibre-ebook.com](https://calibre-ebook.com/) |
| **LibreOffice** | 办公文档格式转换 (DOC/XLS/PPT 等) | MPL 2.0 | [libreoffice.org](https://www.libreoffice.org/) |

### Rust 依赖库

| Crate | 用途 | 许可证 | 项目地址 |
|-------|------|-------|---------|
| **zip** | ZIP 压缩包创建 | MIT | [github.com/zip-rs/zip](https://github.com/zip-rs/zip) |
| **sevenz-rust** | 7Z 压缩包创建 | MIT | [github.com/nicolo-ribaudo/sevenz-rust](https://github.com/nicolo-ribaudo/sevenz-rust) |
| **tar** | TAR 归档创建 | MIT/Apache 2.0 | [github.com/alexcrichton/tar-rs](https://github.com/alexcrichton/tar-rs) |
| **axum** | MCP Server HTTP 框架 | MIT | [github.com/tokio-rs/axum](https://github.com/tokio-rs/axum) |
| **tower-http** | CORS 中间件 | MIT | [github.com/tower-rs/tower-http](https://github.com/tower-rs/tower-http) |
| **tokio** | 异步运行时 | MIT | [github.com/tokio-rs/tokio](https://github.com/tokio-rs/tokio) |
| **reqwest** | HTTP 客户端 (LLM API 调用) | MIT/Apache 2.0 | [github.com/seanmonstar/reqwest](https://github.com/seanmonstar/reqwest) |
| **serde** | JSON 序列化/反序列化 | MIT/Apache 2.0 | [github.com/serde-rs/serde](https://github.com/serde-rs/serde) |
| **dirs** | 跨平台目录路径 | MIT | [github.com/ArtPulse/dirs-rs](https://github.com/ArtPulse/dirs-rs) |
| **uuid** | UUID 生成 (MCP 会话) | MIT | [github.com/nicolo-ribaudo/rust-uuid](https://github.com/nicolo-ribaudo/rust-uuid) |

### 框架与前端

| 项目 | 用途 | 许可证 | 项目地址 |
|-----|------|-------|---------|
| **Tauri** | 桌面应用框架 | MIT/Apache 2.0 | [tauri.app](https://tauri.app/) |
| **React** | UI 框架 | MIT | [react.dev](https://react.dev/) |
| **Vite** | 前端构建工具 | MIT | [vitejs.dev](https://vitejs.dev/) |
| **TypeScript** | 类型安全 JavaScript | Apache 2.0 | [typescriptlang.org](https://www.typescriptlang.org/) |

### 特别感谢

- **FFmpeg 团队** — 提供了业界最强大的音视频处理能力，硬件加速支持覆盖 NVIDIA NVENC、AMD AMF、Intel QSV、Apple VideoToolbox
- **ImageMagick 团队** — 40+ 年历史的图片处理基石，支持 200+ 种图片格式
- **Pandoc 团队** — 通用文档转换的瑞士军刀，LaTeX 到 DOCX 到 EPUB 一键转换
- **Calibre 团队** — 电子书生态的守护者，让 EPUB/MOBI/AZW3 互通无阻
- **LibreOffice 团队** — 开源办公套件的中流砥柱，替代商业软件的可靠选择
- **Tauri 团队** — 让 Rust + Web 技术栈构建桌面应用变得简单优雅

---

## 许可证

MIT
