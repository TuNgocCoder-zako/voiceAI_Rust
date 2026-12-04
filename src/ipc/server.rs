use crate::core::state::StateManager;
use crate::ipc::client::{IpcCommand, IpcResponse};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;
use tokio::sync::mpsc;

pub enum ActionRequest {
    Trigger,
    Stop,
    Relisten,
    Query { text: String, deep: bool, silent: bool },
    Speak(String),
    Chat,
    Enroll,
    Settings { onboarding: bool },
    ResetVoiceProfile,
}

pub struct IpcServer {
    socket_path: std::path::PathBuf,
    state_manager: StateManager,
    action_tx: mpsc::Sender<ActionRequest>,
}

impl IpcServer {
    pub fn new<P: AsRef<Path>>(
        socket_path: P,
        state_manager: StateManager,
        action_tx: mpsc::Sender<ActionRequest>,
    ) -> Self {
        Self {
            socket_path: socket_path.as_ref().to_path_buf(),
            state_manager,
            action_tx,
        }
    }

    pub async fn run(&self) -> Result<(), Box<dyn std::error::Error>> {
        if self.socket_path.exists() {
            let _ = fs::remove_file(&self.socket_path);
        }

        let listener = UnixListener::bind(&self.socket_path)?;
        let _ = fs::set_permissions(&self.socket_path, fs::Permissions::from_mode(0o600));
        println!("🚀 IPC Server listening on {:?}", self.socket_path);

        loop {
            match listener.accept().await {
                Ok((stream, _)) => {
                    let state_mgr = self.state_manager.clone();
                    let tx = self.action_tx.clone();
                    tokio::spawn(async move {
                        let (read_half, mut write_half) = stream.into_split();
                        let mut reader = BufReader::new(read_half);
                        let mut line = String::new();

                        if let Ok(n) = reader.read_line(&mut line).await {
                            if n > 0 {
                                if let Ok(cmd) = serde_json::from_str::<IpcCommand>(&line) {
                                    let resp = match cmd.command.as_str() {
                                        "status" => {
                                            let current = state_mgr.get_state().await;
                                            IpcResponse {
                                                status: "ok".to_string(),
                                                message: Some("AI Assistant is running".to_string()),
                                                state: Some(current.to_string()),
                                            }
                                        }
                                        "trigger" => {
                                            state_mgr.trigger_listen();
                                            let _ = tx.send(ActionRequest::Trigger).await;
                                            IpcResponse {
                                                status: "ok".to_string(),
                                                message: Some("Triggered listening".to_string()),
                                                state: Some("listening".to_string()),
                                            }
                                        }
                                        "stop" => {
                                            state_mgr.stop_all();
                                            let _ = tx.send(ActionRequest::Stop).await;
                                            IpcResponse {
                                                status: "ok".to_string(),
                                                message: Some("Stopped speech/inference".to_string()),
                                                state: Some("idle".to_string()),
                                            }
                                        }
                                        "relisten" => {
                                            state_mgr.trigger_listen();
                                            let _ = tx.send(ActionRequest::Relisten).await;
                                            IpcResponse {
                                                status: "ok".to_string(),
                                                message: Some("Relisten requested".to_string()),
                                                state: Some("listening".to_string()),
                                            }
                                        }
                                        "chat" => {
                                            state_mgr.trigger_chat();
                                            let _ = tx.send(ActionRequest::Chat).await;
                                            IpcResponse {
                                                status: "ok".to_string(),
                                                message: Some("Chat mode activated".to_string()),
                                                state: Some("chat".to_string()),
                                            }
                                        }
                                        "settings" => {
                                            let _ = tx.send(ActionRequest::Settings { onboarding: false }).await;
                                            IpcResponse {
                                                status: "ok".to_string(),
                                                message: Some("Settings panel opened".to_string()),
                                                state: Some("settings".to_string()),
                                            }
                                        }
                                        "onboarding" => {
                                            let _ = tx.send(ActionRequest::Settings { onboarding: true }).await;
                                            IpcResponse {
                                                status: "ok".to_string(),
                                                message: Some("Onboarding wizard opened".to_string()),
                                                state: Some("onboarding".to_string()),
                                            }
                                        }
                                        "complete_onboarding" => {
                                            crate::core::state::set_onboarding_completed(true);
                                            state_mgr.reset_chat_to_idle();
                                            IpcResponse {
                                                status: "ok".to_string(),
                                                message: Some("Onboarding completed".to_string()),
                                                state: Some("idle".to_string()),
                                            }
                                        }
                                        "set_voice" => {
                                            let q = cmd.text.as_deref().unwrap_or("").trim();
                                            let msg = match crate::speech::set_voice_by_query(q) {
                                                Ok(m) => m,
                                                Err(e) => e,
                                            };
                                            IpcResponse {
                                                status: "ok".to_string(),
                                                message: Some(msg),
                                                state: Some(state_mgr.get_state().await.to_string()),
                                            }
                                        }
                                        "set_speed" => {
                                            let raw = cmd.text.as_deref().unwrap_or("1.15").trim();
                                            let msg = match raw.parse::<f32>() {
                                                Ok(spd) => crate::speech::set_voice_speed(spd),
                                                Err(_) => format!("Tốc độ '{}' không hợp lệ.", raw),
                                            };
                                            IpcResponse {
                                                status: "ok".to_string(),
                                                message: Some(msg),
                                                state: Some(state_mgr.get_state().await.to_string()),
                                            }
                                        }
                                        "set_system_prompt" => {
                                            let raw = cmd.text.as_deref().unwrap_or("");
                                            let msg = match crate::ai::ollama::save_custom_system_prompt(raw) {
                                                Ok(m) => m,
                                                Err(e) => e,
                                            };
                                            IpcResponse {
                                                status: "ok".to_string(),
                                                message: Some(msg),
                                                state: Some(state_mgr.get_state().await.to_string()),
                                            }
                                        }
                                        "reset_system_prompt" => {
                                            let msg = match crate::ai::ollama::reset_custom_system_prompt() {
                                                Ok(m) => m,
                                                Err(e) => e,
                                            };
                                            IpcResponse {
                                                status: "ok".to_string(),
                                                message: Some(msg),
                                                state: Some(state_mgr.get_state().await.to_string()),
                                            }
                                        }
                                        "always_listen" => {
                                            let req = cmd.text.as_deref().unwrap_or("status").trim();
                                            let next = if req.eq_ignore_ascii_case("on") || req == "1" || req.eq_ignore_ascii_case("true") {
                                                true
                                            } else if req.eq_ignore_ascii_case("off") || req == "0" || req.eq_ignore_ascii_case("false") {
                                                false
                                            } else {
                                                !crate::core::state::is_always_listen_followup()
                                            };
                                            if !req.eq_ignore_ascii_case("status") {
                                                crate::core::state::set_always_listen_followup(next);
                                            }
                                            let cur = crate::core::state::is_always_listen_followup();
                                            let msg = if cur {
                                                "Chế độ giữ mic nghe liên tục: ĐANG BẬT (không tự tắt khi im lặng).".to_string()
                                            } else {
                                                "Chế độ giữ mic nghe liên tục: ĐÃ TẮT (tự nghỉ sau 5.5s im lặng).".to_string()
                                            };
                                            IpcResponse {
                                                status: "ok".to_string(),
                                                message: Some(msg),
                                                state: Some(state_mgr.get_state().await.to_string()),
                                            }
                                        }
                                        "query" => {
                                            if let Some(text) = cmd.text {
                                                let _ = tx
                                                    .send(ActionRequest::Query {
                                                        text,
                                                        deep: cmd.deep.unwrap_or(false),
                                                        silent: cmd.silent.unwrap_or(false),
                                                    })
                                                    .await;
                                            }
                                            IpcResponse {
                                                status: "ok".to_string(),
                                                message: Some("Query enqueued".to_string()),
                                                state: None,
                                            }
                                        }
                                        "speak" => {
                                            if let Some(text) = cmd.text {
                                                let _ = tx.send(ActionRequest::Speak(text)).await;
                                            }
                                            IpcResponse {
                                                status: "ok".to_string(),
                                                message: Some("Speak enqueued".to_string()),
                                                state: Some("speaking".to_string()),
                                            }
                                        }
                                        "enroll" => {
                                            let current = state_mgr.get_state().await;
                                            if current != crate::core::state::AssistantState::Enrolling {
                                                state_mgr.request_enroll();
                                                let _ = tx.send(ActionRequest::Enroll).await;
                                            }
                                            IpcResponse {
                                                status: "ok".to_string(),
                                                message: Some("Voice enrollment started".to_string()),
                                                state: Some("enrolling".to_string()),
                                            }
                                        }
                                        "voice_reset" => {
                                            let msg = match crate::audio::reset_saved_owner_profile() {
                                                Ok(true) => "Đã xóa hồ sơ giọng chủ nhân.".to_string(),
                                                Ok(false) => "Chưa có hồ sơ giọng chủ nhân nào để xóa.".to_string(),
                                                Err(e) => e,
                                            };
                                            state_mgr.set_owner_enrolled(false);
                                            state_mgr.reset_chat_to_idle();
                                            let _ = tx.send(ActionRequest::ResetVoiceProfile).await;
                                            IpcResponse {
                                                status: "ok".to_string(),
                                                message: Some(msg),
                                                state: Some("idle".to_string()),
                                            }
                                        }
                                        "voice_status" => IpcResponse {
                                            status: "ok".to_string(),
                                            message: Some(crate::audio::owner_profile_status_summary()),
                                            state: Some(state_mgr.get_state().await.to_string()),
                                        },
                                        "theme" => {
                                            let req = cmd.text.as_deref().unwrap_or("status").trim();
                                            let msg = if req.eq_ignore_ascii_case("status") || req.is_empty() {
                                                let mode = state_mgr.theme_mode();
                                                let eff = state_mgr.effective_theme();
                                                format!("Giao diện hiện tại: {} (đang hiển thị: {})", mode.label_vi(), eff)
                                            } else if req.eq_ignore_ascii_case("toggle") || req.eq_ignore_ascii_case("next") {
                                                let (mode, eff) = state_mgr.cycle_theme_mode().await;
                                                format!("Đã chuyển giao diện sang chế độ {} ({}).", mode.label_vi(), eff)
                                            } else if let Some(mode) = crate::core::state::ThemeMode::from_str_lossy(req) {
                                                let eff = state_mgr.set_theme_mode(mode).await;
                                                format!("Đã chuyển giao diện sang chế độ {} ({}).", mode.label_vi(), eff)
                                            } else {
                                                format!("Chế độ giao diện '{}' không hợp lệ (dùng: auto, light, dark, toggle).", req)
                                            };
                                            IpcResponse {
                                                status: "ok".to_string(),
                                                message: Some(msg),
                                                state: Some(state_mgr.get_state().await.to_string()),
                                            }
                                        }
                                        _ => IpcResponse {
                                            status: "error".to_string(),
                                            message: Some("Unknown command".to_string()),
                                            state: None,
                                        },
                                    };

                                    if let Ok(mut resp_str) = serde_json::to_string(&resp) {
                                        resp_str.push('\n');
                                        let _ = write_half.write_all(resp_str.as_bytes()).await;
                                        let _ = write_half.flush().await;
                                        let _ = write_half.shutdown().await;
                                    }
                                }
                            }
                        }
                    });
                }
                Err(e) => {
                    eprintln!("IPC Accept error: {}", e);
                }
            }
        }
    }
}
