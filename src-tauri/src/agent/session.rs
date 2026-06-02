//! Session 生命周期管理（轻量版）。
//!
//! - 元数据持久化到 `%APPDATA%/zuzubunny/sessions/{session_id}/session.json`
//! - **不复制源文件**：workspace 即用户选中文件的所在目录
//! - 输出写入 `{workspace}/zuzu_out/`

use std::{fs, path::PathBuf};

use uuid::Uuid;

use super::types::{AgentSession, AgentSessionSummary, AttachedFile, FileSource, FileType};

/// ZuzuBunny sessions 元数据根目录（仅存 session.json，不存文件）。
fn sessions_root() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("zuzubunny")
        .join("sessions")
}

// ── Session 生命周期 ─────────────────────────────────────────────────

/// 创建新 session（仅元数据，workspace 由调用方后续设置）。
pub fn create_session() -> Result<AgentSession, super::types::AgentError> {
    let id = Uuid::new_v4().to_string();
    let workspace = sessions_root().join(&id);

    // 仅创建元数据目录
    fs::create_dir_all(&workspace)
        .map_err(|e| super::types::AgentError::SessionError {
            message: format!("创建 session 目录失败：{e}"),
        })?;

    let session = AgentSession::new(id, workspace);
    save_session_to_disk(&session)?;
    Ok(session)
}

/// 从磁盘加载 session。
pub fn load_session(session_id: &str) -> Result<AgentSession, super::types::AgentError> {
    let json_path = sessions_root().join(session_id).join("session.json");
    if !json_path.exists() {
        return Err(super::types::AgentError::SessionNotFound {
            session_id: session_id.to_string(),
        });
    }
    let json_str = fs::read_to_string(&json_path)
        .map_err(|e| super::types::AgentError::SessionError {
            message: format!("读取 session 文件失败：{e}"),
        })?;
    serde_json::from_str(&json_str).map_err(|e| super::types::AgentError::SessionError {
        message: format!("解析 session JSON 失败：{e}"),
    })
}

/// 持久化 session 到磁盘。
pub fn save_session(session: &AgentSession) -> Result<(), super::types::AgentError> {
    // 确保元数据目录存在
    let meta_dir = sessions_root().join(&session.id);
    fs::create_dir_all(&meta_dir).ok();
    save_session_to_disk_at(session, &meta_dir)
}

fn save_session_to_disk(session: &AgentSession) -> Result<(), super::types::AgentError> {
    let meta_dir = sessions_root().join(&session.id);
    save_session_to_disk_at(session, &meta_dir)
}

fn save_session_to_disk_at(
    session: &AgentSession,
    meta_dir: &PathBuf,
) -> Result<(), super::types::AgentError> {
    let json_str = serde_json::to_string_pretty(session)
        .map_err(|e| super::types::AgentError::SessionError {
            message: format!("序列化 session 失败：{e}"),
        })?;
    let json_path = meta_dir.join("session.json");
    fs::write(&json_path, json_str).map_err(|e| super::types::AgentError::SessionError {
        message: format!("写入 session 文件失败：{e}"),
    })
}

/// 删除 session（清理元数据目录）。
pub fn delete_session(session_id: &str) -> Result<(), super::types::AgentError> {
    let meta_dir = sessions_root().join(session_id);
    if meta_dir.exists() {
        fs::remove_dir_all(&meta_dir).map_err(|e| super::types::AgentError::SessionError {
            message: format!("删除 session 目录失败：{e}"),
        })?;
    }
    Ok(())
}

/// 列出所有 session 摘要。
pub fn list_sessions() -> Result<Vec<AgentSessionSummary>, super::types::AgentError> {
    let root = sessions_root();
    if !root.exists() {
        return Ok(Vec::new());
    }

    let mut summaries = Vec::new();
    let entries =
        fs::read_dir(&root).map_err(|e| super::types::AgentError::SessionError {
            message: format!("读取 sessions 目录失败：{e}"),
        })?;

    for entry in entries {
        let entry = match entry {
            Ok(e) => e,
            Err(_) => continue,
        };
        if !entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            continue;
        }

        let json_path = entry.path().join("session.json");
        if !json_path.exists() {
            continue;
        }

        if let Ok(session) = load_session(entry.file_name().to_string_lossy().as_ref()) {
            let title = session
                .messages
                .iter()
                .filter(|m| matches!(m.role, super::types::MessageRole::User))
                .map(|m| {
                    if m.content.len() > 100 {
                        format!("{}…", &m.content[..100])
                    } else {
                        m.content.clone()
                    }
                })
                .next()
                .unwrap_or_else(|| "(空会话)".to_string());

            summaries.push(AgentSessionSummary {
                id: session.id,
                title,
                file_count: session.attached_files.len(),
                message_count: session.messages.len(),
                created_at: session.created_at,
                updated_at: session.updated_at,
            });
        }
    }

    summaries.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    Ok(summaries)
}

// ── 文件附件（不复制，仅注册） ───────────────────────────────────────

/// 注册用户上传的文件（不复制，仅记录元数据到 session）。
pub fn attach_files(
    session: &mut AgentSession,
    file_paths: &[PathBuf],
) -> Result<Vec<AttachedFile>, super::types::AgentError> {
    let mut attached = Vec::new();

    for file_path in file_paths {
        // 去重：已经注册过的跳过
        if let Some(existing) = session.find_file_by_path(file_path) {
            attached.push(existing.clone());
            continue;
        }

        if !file_path.exists() {
            continue;
        }

        let metadata = fs::metadata(file_path)?;
        let ext = file_path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("");
        let file_type = FileType::from_extension(ext);

        let att = AttachedFile {
            id: Uuid::new_v4().to_string(),
            path: file_path.clone(),
            file_type,
            source: FileSource::UserUpload,
            summary: None,
            metadata: None,
            size_bytes: metadata.len(),
        };

        session.attached_files.push(att.clone());
        attached.push(att);
    }

    Ok(attached)
}

/// 输出目录：`{workspace}/zuzu_out/`
pub fn outputs_dir(session: &AgentSession) -> PathBuf {
    session.workspace_path.join("zuzu_out")
}

/// 在输出目录中生成带 UUID 的文件名。
pub fn make_output_name(session: &AgentSession, extension: &str) -> PathBuf {
    let id = Uuid::new_v4().to_string();
    let ext = extension.trim_start_matches('.');
    outputs_dir(session).join(format!("{id}.{ext}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::types::{AgentSession, FileType, Message};

    fn temp_session() -> AgentSession {
        let id = format!("test-{}", Uuid::new_v4());
        let root = std::env::temp_dir().join("zuzu_test_sessions");
        let workspace = root.join(&id);
        let _ = fs::create_dir_all(&workspace);
        AgentSession::new(id, workspace)
    }

    #[test]
    fn create_and_load_roundtrip() {
        let mut session = temp_session();
        let meta_dir = std::env::temp_dir()
            .join("zuzu_test_sessions")
            .join(&session.id);
        fs::create_dir_all(&meta_dir).unwrap();
        session.push_message(Message::user("hello"));

        save_session_to_disk_at(&session, &meta_dir).expect("save");

        let json_path = meta_dir.join("session.json");
        let json_str = fs::read_to_string(&json_path).unwrap();
        let loaded: AgentSession = serde_json::from_str(&json_str).expect("load");
        assert_eq!(loaded.id, session.id);
        assert_eq!(loaded.messages.len(), 1);
        assert_eq!(loaded.messages[0].content, "hello");

        let _ = fs::remove_dir_all(&meta_dir);
    }

    #[test]
    fn attach_file_no_copy() {
        let mut session = temp_session();
        let tmp_dir = std::env::temp_dir();
        let src = tmp_dir.join("zuzu_test_attach.txt");
        fs::write(&src, b"test content").unwrap();

        let attached = attach_files(&mut session, &[src.clone()]).expect("attach");
        assert_eq!(attached.len(), 1);
        assert_eq!(attached[0].path, src);
        assert_eq!(
            fs::read_to_string(&attached[0].path).unwrap(),
            "test content"
        );
        assert_eq!(attached[0].file_type, FileType::Other);

        let _ = fs::remove_file(&src);
    }

    #[test]
    fn attach_file_dedup() {
        let mut session = temp_session();
        let tmp_dir = std::env::temp_dir();
        let src = tmp_dir.join("zuzu_test_dedup.png");
        fs::write(&src, b"fake png").unwrap();

        let r1 = attach_files(&mut session, &[src.clone()]).expect("first");
        let r2 = attach_files(&mut session, &[src.clone()]).expect("second");
        assert_eq!(r1[0].id, r2[0].id);
        assert_eq!(session.attached_files.len(), 1);

        let _ = fs::remove_file(&src);
    }

    #[test]
    fn outputs_dir_is_zuzu_out() {
        let mut session = temp_session();
        session.workspace_path = PathBuf::from("C:\\Users\\test\\Pictures");
        assert_eq!(
            outputs_dir(&session),
            PathBuf::from("C:\\Users\\test\\Pictures\\zuzu_out")
        );
    }
}
