use axum::{
    routing::{get, post},
    Router,
    response::sse::{Event, KeepAlive, Sse},
    response::Html,
    extract::{State, Query},
    Json,
};
use serde::Deserialize;
use std::sync::Arc;
use tokio::sync::Mutex;
use std::collections::HashMap;
use tokio::sync::mpsc;
use futures_util::stream::Stream;
use std::convert::Infallible;
use uuid::Uuid;
use crate::manager::PluginManager;

#[derive(Clone)]
struct AppState {
    app_handle: tauri::AppHandle,
    plugin_manager: Arc<PluginManager>,
    sessions: Arc<Mutex<HashMap<String, mpsc::UnboundedSender<super::server::JsonRpcResponse>>>>,
}

pub fn build_router(app_handle: tauri::AppHandle, plugin_manager: Arc<PluginManager>) -> Router {
    let state = AppState {
        app_handle,
        plugin_manager,
        sessions: Arc::new(Mutex::new(HashMap::new())),
    };

    use tower_http::cors::{CorsLayer, Any};
    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any);

    Router::new()
        .route("/mcp", get(mcp_sse_handler))
        .route("/mcp/sse", get(mcp_sse_handler))
        .route("/mcp/message", post(mcp_message_handler))
        .route("/mcp/doc", get(mcp_doc_handler))
        .with_state(state)
        .layer(cors)
}

struct SessionGuard {
    session_id: String,
    sessions: Arc<Mutex<HashMap<String, mpsc::UnboundedSender<super::server::JsonRpcResponse>>>>,
}

impl Drop for SessionGuard {
    fn drop(&mut self) {
        let session_id = self.session_id.clone();
        let sessions = self.sessions.clone();
        tokio::spawn(async move {
            let mut sessions = sessions.lock().await;
            sessions.remove(&session_id);
        });
    }
}

async fn mcp_sse_handler(
    State(state): State<AppState>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let session_id = Uuid::new_v4().to_string();
    let (tx, mut rx) = mpsc::unbounded_channel::<super::server::JsonRpcResponse>();

    {
        let mut sessions = state.sessions.lock().await;
        sessions.insert(session_id.clone(), tx);
    }

    let keep_alive = KeepAlive::default()
        .interval(std::time::Duration::from_secs(15))
        .text("keep-alive");

    let endpoint_data = format!("/mcp/message?session_id={}", session_id);
    let first_event = Event::default().event("endpoint").data(endpoint_data);

    let guard = SessionGuard {
        session_id: session_id.clone(),
        sessions: state.sessions.clone(),
    };

    let stream = async_stream::try_stream! {
        let _guard = guard;
        yield first_event;
        
        while let Some(msg) = rx.recv().await {
            if let Ok(json_str) = serde_json::to_string(&msg) {
                yield Event::default().event("message").data(json_str);
            }
        }
    };

    Sse::new(stream).keep_alive(keep_alive)
}

#[derive(Debug, Deserialize)]
struct MessageQuery {
    session_id: String,
}

async fn mcp_message_handler(
    State(state): State<AppState>,
    Query(query): Query<MessageQuery>,
    Json(payload): Json<super::server::JsonRpcRequest>,
) -> axum::response::Response {
    let session_id = query.session_id;

    let tx = {
        let sessions = state.sessions.lock().await;
        sessions.get(&session_id).cloned()
    };

    let tx = match tx {
        Some(t) => t,
        None => {
            return axum::response::IntoResponse::into_response((
                axum::http::StatusCode::NOT_FOUND,
                "Session not found",
            ));
        }
    };

    let app_handle = state.app_handle.clone();
    let plugin_manager = state.plugin_manager.clone();

    tokio::spawn(async move {
        if let Some(response) = super::server::handle_request(payload, &app_handle, &plugin_manager).await {
            let _ = tx.send(response);
        }
    });

    axum::response::IntoResponse::into_response(axum::http::StatusCode::OK)
}

async fn mcp_doc_handler() -> Html<String> {
    let html_content = r#"<!DOCTYPE html>
<html lang="zh-CN">
<head>
    <meta charset="UTF-8">
    <meta name="viewport" content="width=device-width, initial-scale=1.0">
    <title>ZuzuBunny MCP 服务使用指南</title>
    <link href="https://fonts.googleapis.com/css2?family=Outfit:wght@300;400;600;700&family=Inter:wght@400;500;600&display=swap" rel="stylesheet">
    <style>
        :root {
            --bg-color: #0b0f19;
            --card-bg: rgba(22, 29, 49, 0.6);
            --border-color: rgba(255, 255, 255, 0.08);
            --primary-color: #7c4dff;
            --primary-glow: rgba(124, 77, 255, 0.4);
            --text-color: #f3f4f6;
            --text-muted: #9ca3af;
            --code-bg: #07090e;
        }

        * {
            box-sizing: border-box;
            margin: 0;
            padding: 0;
        }

        body {
            font-family: 'Inter', sans-serif;
            background-color: var(--bg-color);
            color: var(--text-color);
            line-height: 1.6;
            overflow-x: hidden;
            background-image: 
                radial-gradient(circle at 10% 20%, rgba(124, 77, 255, 0.15) 0%, transparent 40%),
                radial-gradient(circle at 90% 80%, rgba(0, 229, 255, 0.1) 0%, transparent 40%);
            background-attachment: fixed;
        }

        .container {
            max-width: 900px;
            margin: 0 auto;
            padding: 40px 20px;
        }

        header {
            text-align: center;
            margin-bottom: 50px;
            animation: fadeIn 1s ease-out;
        }

        h1 {
            font-family: 'Outfit', sans-serif;
            font-size: 2.8rem;
            font-weight: 700;
            background: linear-gradient(135deg, #fff 0%, #b08cff 100%);
            -webkit-background-clip: text;
            -webkit-text-fill-color: transparent;
            margin-bottom: 12px;
            letter-spacing: -0.5px;
        }

        .status {
            display: inline-flex;
            align-items: center;
            gap: 8px;
            background: rgba(16, 185, 129, 0.1);
            border: 1px solid rgba(16, 185, 129, 0.2);
            color: #34d399;
            padding: 6px 14px;
            border-radius: 20px;
            font-size: 0.85rem;
            font-weight: 500;
        }

        .status-dot {
            width: 8px;
            height: 8px;
            background-color: #10b981;
            border-radius: 50%;
            box-shadow: 0 0 10px #10b981;
            animation: pulse 2s infinite;
        }

        .intro {
            font-size: 1.1rem;
            color: var(--text-muted);
            max-width: 600px;
            margin: 15px auto 0 auto;
        }

        .card {
            background: var(--card-bg);
            border: 1px solid var(--border-color);
            border-radius: 16px;
            padding: 30px;
            margin-bottom: 30px;
            backdrop-filter: blur(12px);
            box-shadow: 0 8px 32px 0 rgba(0, 0, 0, 0.3);
            transition: transform 0.3s ease, border-color 0.3s ease;
        }

        .card:hover {
            border-color: rgba(124, 77, 255, 0.3);
        }

        h2 {
            font-family: 'Outfit', sans-serif;
            font-size: 1.5rem;
            font-weight: 600;
            margin-bottom: 20px;
            color: #fff;
            display: flex;
            align-items: center;
            gap: 10px;
        }

        h2::before {
            content: '';
            display: inline-block;
            width: 4px;
            height: 20px;
            background: var(--primary-color);
            border-radius: 2px;
        }

        p {
            margin-bottom: 15px;
            color: #d1d5db;
        }

        .code-container {
            position: relative;
            background: var(--code-bg);
            border: 1px solid rgba(255, 255, 255, 0.05);
            border-radius: 10px;
            padding: 18px;
            margin: 15px 0;
            font-family: 'Courier New', Courier, monospace;
            font-size: 0.9rem;
            overflow-x: auto;
        }

        pre {
            white-space: pre-wrap;
            word-wrap: break-word;
        }

        code {
            color: #ff79c6;
        }

        .config-val {
            color: #50fa7b;
        }

        .config-key {
            color: #8be9fd;
        }

        .btn-copy {
            position: absolute;
            top: 10px;
            right: 10px;
            background: rgba(255, 255, 255, 0.05);
            border: 1px solid rgba(255, 255, 255, 0.08);
            color: var(--text-muted);
            padding: 4px 10px;
            border-radius: 6px;
            cursor: pointer;
            font-size: 0.75rem;
            transition: all 0.2s;
        }

        .btn-copy:hover {
            background: var(--primary-color);
            color: white;
            border-color: var(--primary-color);
        }

        ol {
            margin-left: 20px;
            margin-bottom: 15px;
            color: #d1d5db;
        }

        li {
            margin-bottom: 8px;
        }

        .step-highlight {
            font-weight: 600;
            color: #fff;
        }

        footer {
            text-align: center;
            margin-top: 60px;
            color: var(--text-muted);
            font-size: 0.85rem;
        }

        @keyframes fadeIn {
            from { opacity: 0; transform: translateY(-20px); }
            to { opacity: 1; transform: translateY(0); }
        }

        @keyframes pulse {
            0% { transform: scale(0.95); box-shadow: 0 0 0 0 rgba(16, 185, 129, 0.7); }
            70% { transform: scale(1); box-shadow: 0 0 0 10px rgba(16, 185, 129, 0); }
            100% { transform: scale(0.95); box-shadow: 0 0 0 0 rgba(16, 185, 129, 0); }
        }
    </style>
</head>
<body>
    <div class="container">
        <header>
            <h1>ZuzuBunny MCP Server</h1>
            <div class="status">
                <span class="status-dot"></span>
                <span>服务已运行在本地环境</span>
            </div>
            <p class="intro">通过 Model Context Protocol (MCP)，将 ZuzuBunny 强大的本地视频、图片、文档与归档格式转换能力，接入您喜爱的 AI 编码工具。</p>
        </header>

        <main>
            <div class="card">
                <h2>支持的工具清单</h2>
                <p>ZuzuBunny MCP 注册了以下工具供 AI 使用：</p>
                <ul>
                    <li><span class="step-highlight">convert_media</span>: 转换媒体文件（图片、视频、办公文档、电子书、归档文件）格式，支持 options 选项，且若不提供输出路径，会自动在输入文件同目录下输出。</li>
                </ul>
            </div>

            <div class="card">
                <h2>1. 在 Cursor 中接入</h2>
                <p>Cursor 已经原生支持了 MCP SSE 连接方式，您可以按照以下步骤配置：</p>
                <ol>
                    <li>打开 Cursor，进入 <span class="step-highlight">Settings</span> (设置面板) -> <span class="step-highlight">Models</span> -> <span class="step-highlight">MCP</span>。</li>
                    <li>点击 <span class="step-highlight">+ Add New MCP Server</span> 按钮。</li>
                    <li>在弹出的对话框中进行如下配置：
                        <ul>
                            <li><span class="step-highlight">Name</span>: <code>ZuzuBunny</code></li>
                            <li><span class="step-highlight">Type</span>: 选择 <code>SSE</code></li>
                            <li><span class="step-highlight">URL</span>: 填入当前服务地址 <code>http://localhost:3015/mcp</code> (请根据设置的端口调整)</li>
                        </ul>
                    </li>
                    <li>点击 Save 保存。若显示绿色圆点，则表示成功接入！</li>
                </ol>
            </div>

            <div class="card">
                <h2>2. 在 OpenCode Codex / Windsurf 中接入</h2>
                <p>大多数现代 AI 编辑器都支持添加 SSE 通信协议的 MCP 服务。只需将服务的握手地址配置为您在设置中指定的端口即可：</p>
                <div class="code-container">
                    <button class="btn-copy" onclick="copyText('sse-url')">复制</button>
                    <pre><span class="config-key">SSE Endpoint URL:</span> <span id="sse-url" class="config-val">http://localhost:3015/mcp</span></pre>
                </div>
            </div>

            <div class="card">
                <h2>使用示例</h2>
                <p>接入成功后，您可以在 AI 聊天框中直接发送如：</p>
                <div class="code-container" style="color: #f8f8f2;">
                    "帮我把 D:/logo.png 转换成 webp 格式"
                </div>
                <p>AI 将会自动审计本地依赖、调用 <code>convert_media</code> 工具，完成本地的高速内存/进程级密闭转换并回显通知您。</p>
            </div>
        </main>

        <footer>
            <p>ZuzuBunny Format Converter App &copy; 2026. Built with Rust & Tauri.</p>
        </footer>
    </div>

    <script>
        function copyText(id) {
            const text = document.getElementById(id).innerText;
            navigator.clipboard.writeText(text).then(() => {
                const btn = event.target;
                const oldText = btn.innerText;
                btn.innerText = '已复制!';
                btn.style.background = '#10b981';
                setTimeout(() => {
                    btn.innerText = oldText;
                    btn.style.background = 'rgba(255, 255, 255, 0.05)';
                }, 2000);
            });
        }
    </script>
</body>
</html>"#;
    Html(html_content.to_string())
}
