use super::context::AppContext;
use std::io::{self, Write};
use std::time::Instant;
use voice_ai::audio::{detect_wake_word, AudioRecorder, SileroVad};
use voice_ai::core::nlu::fast_path_nlu;
use voice_ai::core::state::AssistantState;
use voice_ai::speech::{play_chime, ChimeType, SentenceStreamSplitter};

pub fn is_exit_phrase(text: &str) -> bool {
    let t = text.to_lowercase();
    let t = t.trim().trim_end_matches(['.', '!', '?']);
    let exits = [
        "tạm biệt",
        "kết thúc",
        "dừng lại",
        "dừng cuộc trò chuyện",
        "tắt trợ lý",
        "đóng trợ lý",
        "thôi im",
        "im lặng",
        "hẹn gặp lại",
        "tạm biệt nhé",
    ];
    exits
        .iter()
        .any(|&e| t == e || t.starts_with(e) || t.ends_with(e))
}

pub async fn capture_and_handle_followup(
    ctx: &AppContext,
    source_label: &str,
    mut silero_vad: Option<&mut SileroVad>,
    allow_one_breath: bool,
) {
    let mut one_breath_seed: Vec<Vec<f32>> = Vec::new();
    let mut is_one_breath = false;

    // 1. Dò nhanh One-Breath mặc định (có thể tắt bằng AI_ASSISTANT_ONE_BREATH=0)
    let one_breath_enabled = allow_one_breath
        && std::env::var("AI_ASSISTANT_ONE_BREATH")
            .map(|v| v != "0" && !v.eq_ignore_ascii_case("false"))
            .unwrap_or(true);
    if one_breath_enabled {
        if let Some(vad) = silero_vad.as_deref_mut() {
            const PROBE_FRAMES: usize = 10; // 10 x 32ms = 320ms
            let mut voice_after_tail = 0u32;

            for i in 0..PROBE_FRAMES {
                if ctx.state_manager.is_interrupted() {
                    if !ctx.state_manager.has_manual_trigger() {
                        ctx.state_manager.set_state(AssistantState::Idle, None).await;
                    }
                    return;
                }
                let mut f = vec![0.0f32; SileroVad::CHUNK_SAMPLES];
                match ctx.recorder.read_frame_f32(&mut f, Some(&ctx.state_manager)) {
                    Ok(true) => {
                        let p = vad.process_chunk(&f).unwrap_or(0.0);
                        // Chỉ tính giọng nói ở nửa sau cửa sổ (160ms..320ms)
                        // để loại bỏ hoàn toàn âm đuôi "-xa" và tiếng vang của Wake Word
                        if i >= 5 && p >= 0.45 {
                            voice_after_tail += 1;
                        }
                        one_breath_seed.push(f);
                    }
                    _ => break,
                }
            }

            if voice_after_tail >= 3 {
                is_one_breath = true;
            }
        }
    }

    if is_one_breath {
        println!("\n⚡ [{} | One-Breath] Đang thu câu lệnh liền mạch...", source_label);
        ctx.state_manager
            .set_state_full(
                AssistantState::Listening,
                Some("Đang nghe liền mạch...".to_string()),
                None,
            )
            .await;
    } else {
        println!("\n🔔 [{}] Đang lắng nghe câu lệnh tiếp theo...", source_label);
        ctx.state_manager
            .set_state_full(
                AssistantState::Listening,
                Some("Đang lắng nghe...".to_string()),
                None,
            )
            .await;

        play_chime(ChimeType::Wake);
        tokio::time::sleep(tokio::time::Duration::from_millis(80)).await;
        ctx.recorder.flush();
    }

    if ctx.state_manager.is_interrupted() {
        if !ctx.state_manager.has_manual_trigger() {
            ctx.state_manager.set_state(AssistantState::Idle, None).await;
        }
        return;
    }

    let followup_res = if let Some(vad) = silero_vad.as_deref_mut() {
        if is_one_breath {
            ctx.recorder
                .record_command_with_silero_seeded(
                    vad,
                    &one_breath_seed,
                    2.0,
                    12.0,
                    Some(&ctx.state_manager),
                )
                .map_err(|e| e.to_string())
        } else {
            ctx.recorder
                .record_command_with_silero(vad, 6.0, 12.0, Some(&ctx.state_manager))
                .map_err(|e| e.to_string())
        }
    } else {
        ctx.recorder
            .record(8.0, Some(&ctx.state_manager))
            .map_err(|e| e.to_string())
    };

    match followup_res {
        Ok(followup_samples) => {
            if ctx.state_manager.is_interrupted() {
                if !ctx.state_manager.has_manual_trigger() {
                    ctx.state_manager.set_state(AssistantState::Idle, None).await;
                }
                return;
            }
            if followup_samples.len() < 3200 {
                println!("⚠️ [VAD]: Không phát hiện giọng nói người dùng (đoạn âm thanh quá ngắn hoặc im lặng).");
                if !ctx.state_manager.has_manual_trigger() {
                    ctx.state_manager.set_state(AssistantState::Idle, None).await;
                }
                return;
            }

            ctx.state_manager
                .set_state_full(
                    AssistantState::Thinking,
                    Some("Đang nhận diện giọng nói...".to_string()),
                    None,
                )
                .await;

            let stt_start = Instant::now();
            if std::env::var("AI_ASSISTANT_DEBUG_WAV").is_ok() {
                let _ = AudioRecorder::save_wav(&followup_samples, "/tmp/last_stt_debug.wav", 16000);
            }
            println!(
                "🎙️ Đã thu {} mẫu ({:.2}s). Bắt đầu nhận diện Whisper...",
                followup_samples.len(),
                followup_samples.len() as f32 / 16000.0
            );

            let stt_res = ctx
                .whisper
                .transcribe_samples(&followup_samples)
                .map_err(|e| e.to_string());

            match stt_res {
                Ok(followup_text) => {
                    let mut q = followup_text.trim().to_string();
                    // Nếu chế độ One-Breath còn dính tiền tố từ khóa (vd: "Alexa mở YouTube") -> cắt sạch
                    if is_one_breath && !q.is_empty() {
                        if let Some((_, stripped)) = detect_wake_word(&q) {
                            q = stripped;
                        }
                    }

                    if !q.is_empty() {
                        println!("👤 Bạn ({:.2?}): \"{}\"", stt_start.elapsed(), q);
                        ctx.state_manager
                            .set_state_full(
                                AssistantState::Thinking,
                                Some("Đang xử lý...".to_string()),
                                Some(q.clone()),
                            )
                            .await;
                        execute_voice_command(ctx, &q, true).await;
                        return;
                    } else {
                        println!(
                            "⚠️ [Whisper STT ({:.2?})]: Không nhận diện được chữ nào (kết quả rỗng hoặc lọc nhiễu).",
                            stt_start.elapsed()
                        );
                        play_chime(ChimeType::Error);
                    }
                }
                Err(e) => {
                    eprintln!("❌ [Whisper STT]: Lỗi nhận diện giọng nói: {}", e);
                    play_chime(ChimeType::Error);
                }
            }
            if !ctx.state_manager.has_manual_trigger() {
                ctx.state_manager.set_state(AssistantState::Idle, None).await;
            }
        }
        Err(err) => {
            eprintln!("❌ Lỗi thu âm tiếp nối: {}", err);
            if !ctx.state_manager.has_manual_trigger() {
                ctx.state_manager.set_state(AssistantState::Idle, None).await;
            }
        }
    }
}

pub async fn execute_voice_command(
    ctx: &AppContext,
    query: &str,
    update_ui: bool,
) {
    let start_nlu = Instant::now();
    let q_owned = query.to_string();
    let app_bg = ctx.app_index.clone();
    let (handled, reply) =
        tokio::task::spawn_blocking(move || fast_path_nlu(&q_owned, &app_bg, false))
            .await
            .unwrap_or((false, String::new()));
    let nlu_time = start_nlu.elapsed();

    if handled {
        println!(
            "🤖 Trợ lý ({:.2} µs): {}",
            nlu_time.as_secs_f64() * 1_000_000.0,
            reply
        );
        if update_ui {
            ctx.state_manager
                .set_state_full(
                    AssistantState::Speaking,
                    Some(reply.clone()),
                    Some(query.to_string()),
                )
                .await;
        }

        if ctx.tts.is_available() && !reply.is_empty() {
            let tts_bg = ctx.tts.clone();
            let rep_bg = reply.clone();
            let mgr_bg = if update_ui {
                Some(ctx.state_manager.clone())
            } else {
                None
            };
            let _ = tokio::task::spawn_blocking(move || {
                tts_bg.speak(&rep_bg, mgr_bg.as_ref());
            })
            .await;
        }

        if update_ui {
            if !ctx.state_manager.has_manual_trigger() {
                ctx.state_manager.set_state(AssistantState::Idle, None).await;
            }
        }
    } else {
        execute_llm_query(ctx, query, false, update_ui, true).await;
    }
}

pub async fn execute_llm_query(
    ctx: &AppContext,
    prompt: &str,
    force_deep: bool,
    update_ui: bool,
    speak: bool,
) {
    let should_presearch = voice_ai::tools::web::needs_proactive_web_search(prompt);
    let route_fut = async {
        if let Some(ref m) = ctx.model_override {
            let (bk, ep, _) = ctx.model_router.resolve_active_backend().await;
            (
                bk,
                ep,
                m.to_string(),
                voice_ai::ai::TaskRole::General,
                voice_ai::ai::ChatOptions::default(),
            )
        } else {
            ctx.model_router
                .route_prompt_with_backend(prompt, force_deep, &ctx.config.model)
                .await
        }
    };

    let ((backend, endpoint, target_model, role, options), presearch_ctx) = if should_presearch {
        if update_ui {
            ctx.state_manager
                .set_state_full(
                    AssistantState::Thinking,
                    Some("Đang tra cứu thông tin trực tuyến...".to_string()),
                    Some(prompt.to_string()),
                )
                .await;
        }
        tokio::join!(route_fut, voice_ai::tools::web::search_web_snippets(prompt))
    } else {
        (route_fut.await, None)
    };

    let backend_label = match backend {
        voice_ai::ai::BackendKind::Ollama => "Ollama",
        voice_ai::ai::BackendKind::OpenAiCompat => "OpenAI API",
    };
    println!(
        "🌐 [Deep-Path LLM | {}]: Điều hướng tự động -> model '{}' [{}]",
        backend_label,
        target_model,
        role.label()
    );

    let llm_client = if backend == ctx.ollama.backend() && endpoint == ctx.ollama.base_url() {
        (*ctx.ollama).clone()
    } else {
        voice_ai::ai::OllamaClient::with_backend(&endpoint, &target_model, backend)
    };

    let mut effective_prompt = prompt.to_string();
    let has_presearch = presearch_ctx.is_some();
    if let Some(ref web_ctx) = presearch_ctx {
        println!("🌍 [Web RAG]: Đã lấy dữ liệu trực tuyến bổ sung cho '{}'.", prompt);
        effective_prompt = format!(
            "{}\n\n[Dữ liệu tra cứu trực tuyến đáng tin cậy — hãy dựa vào đây để trả lời chính xác, tự nhiên bằng tiếng Việt và KHÔNG bịa thông tin khác]:\n{}",
            prompt, web_ctx
        );
    }

    let mut messages = {
        let mut hist = ctx.history.lock().unwrap();
        hist.build_messages(voice_ai::ai::ollama::SYSTEM_PROMPT, &effective_prompt)
    };
    let tools = voice_ai::ai::assistant_tool_definitions();
    let low_prompt = prompt.to_lowercase();
    let might_need_local_tool = [
        "mở ", "bật ", "tắt ", "đóng ", "âm lượng", "độ sáng", "wifi", "bluetooth",
        "hẹn giờ", "báo thức", "pin", "ram", "cpu", "chụp màn hình", "khóa màn hình",
    ]
    .iter()
    .any(|&kw| low_prompt.contains(kw));
    let attach_tools = !has_presearch || might_need_local_tool;

    let mut tts_tx_opt: Option<std::sync::mpsc::Sender<String>> = None;
    let mut tts_handle: Option<tokio::task::JoinHandle<bool>> = None;

    if speak && ctx.tts.is_available() {
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        let tts_bg = ctx.tts.clone();
        let mgr_bg = if update_ui {
            Some(ctx.state_manager.clone())
        } else {
            None
        };
        let handle = tokio::task::spawn_blocking(move || tts_bg.speak_stream(rx, mgr_bg.as_ref()));
        tts_tx_opt = Some(tx);
        tts_handle = Some(handle);
    }

    // Kênh cập nhật UI tuần tự để đảm bảo không bao giờ ghi đè Speaking sau khi đã về Idle
    let (ui_tx, mut ui_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    let ui_handle = if update_ui {
        let mgr_ui = ctx.state_manager.clone();
        let q_ui = prompt.to_string();
        Some(tokio::spawn(async move {
            while let Some(text_snap) = ui_rx.recv().await {
                if mgr_ui.is_interrupted() {
                    break;
                }
                mgr_ui
                    .set_state_full(AssistantState::Speaking, Some(text_snap), Some(q_ui.clone()))
                    .await;
            }
        }))
    } else {
        None
    };

    let mut splitter = SentenceStreamSplitter::new();
    let mut visible_acc = String::new();
    let mut raw_reply_acc = String::new();
    let mut stream_res: Result<(), String> = Ok(());
    let was_cancelled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    const MAX_TOOL_ROUNDS: usize = 3;

    for round in 0..MAX_TOOL_ROUNDS {
        if update_ui && ctx.state_manager.is_interrupted() {
            was_cancelled.store(true, std::sync::atomic::Ordering::SeqCst);
            break;
        }

        let was_cancelled_cb = was_cancelled.clone();
        let allow_tools_this_round = attach_tools && (round + 1 < MAX_TOOL_ROUNDS);
        // Nếu đã có dữ liệu Web RAG sẵn và không cần tool cục bộ -> tắt think để trả lời thẳng siêu nhanh;
        // nếu đang kèm tool schema (hoặc bật Suy luận sâu) -> bật think ở lượt 0 để gọi tool chuẩn.
        let round_think = if force_deep {
            true
        } else if round == 0 && allow_tools_this_round {
            true
        } else {
            false
        };

        let turn_res = llm_client
            .chat_turn_with_tools(
                Some(&target_model),
                &messages,
                Some(options.clone()),
                if allow_tools_this_round {
                    Some(&tools)
                } else {
                    None
                },
                Some(round_think),
                Some("3m"),
                |chunk| {
                    if update_ui && ctx.state_manager.is_interrupted() {
                        was_cancelled_cb.store(true, std::sync::atomic::Ordering::SeqCst);
                        tts_tx_opt = None;
                        return;
                    }

                    print!("{}", chunk);
                    let _ = io::stdout().flush();

                    let ready_sentences = splitter.push(chunk);
                    for sent in ready_sentences {
                        if !visible_acc.is_empty() {
                            visible_acc.push(' ');
                        }
                        visible_acc.push_str(&sent);

                        if let Some(ref tx) = tts_tx_opt {
                            let _ = tx.send(sent);
                        }

                        if update_ui {
                            let _ = ui_tx.send(visible_acc.clone());
                        }
                    }
                },
                {
                    let was_cancelled_poll = was_cancelled.clone();
                    let mgr = ctx.state_manager.clone();
                    move || {
                        if update_ui && mgr.is_interrupted() {
                            was_cancelled_poll.store(true, std::sync::atomic::Ordering::SeqCst);
                            true
                        } else {
                            false
                        }
                    }
                },
            )
            .await
            .map_err(|e| e.to_string());

        match turn_res {
            Ok(turn) => {
                if was_cancelled.load(std::sync::atomic::Ordering::SeqCst)
                    || (update_ui && ctx.state_manager.is_interrupted())
                {
                    was_cancelled.store(true, std::sync::atomic::Ordering::SeqCst);
                    break;
                }

                if !turn.content.is_empty() {
                    if !raw_reply_acc.is_empty() {
                        raw_reply_acc.push('\n');
                    }
                    raw_reply_acc.push_str(&turn.content);
                }

                if turn.tool_calls.is_empty() {
                    break;
                }

                // Mô hình yêu cầu gọi tool thật
                if update_ui && visible_acc.is_empty() {
                    ctx.state_manager
                        .set_state_full(
                            AssistantState::Thinking,
                            Some("Đang thực thi công cụ...".to_string()),
                            Some(prompt.to_string()),
                        )
                        .await;
                }

                messages.push(voice_ai::ai::ChatMessage::assistant_with_tools(
                    &turn.content,
                    turn.tool_calls.clone(),
                ));

                for call in &turn.tool_calls {
                    if update_ui && ctx.state_manager.is_interrupted() {
                        was_cancelled.store(true, std::sync::atomic::Ordering::SeqCst);
                        break;
                    }
                    println!(
                        "\n🛠️ [Tool Call]: {}({})",
                        call.function.name, call.function.arguments
                    );
                    let tool_out = voice_ai::ai::execute_tool_call(call, &ctx.app_index).await;
                    println!("   ↳ [Kết quả]: {}", tool_out);
                    messages.push(voice_ai::ai::ChatMessage::tool_result(
                        &call.function.name,
                        call.id.clone(),
                        tool_out,
                    ));
                }

                // Reset splitter cho lượt tổng hợp tiếp theo (nếu còn nội dung lỡ dở)
                let _ = splitter.flush();
            }
            Err(e) => {
                stream_res = Err(e);
                break;
            }
        }
    }

    drop(ui_tx);
    if let Some(h) = ui_handle {
        let _ = h.await;
    }

    for last_sent in splitter.flush() {
        if !visible_acc.is_empty() {
            visible_acc.push(' ');
        }
        visible_acc.push_str(&last_sent);
        if let Some(ref tx) = tts_tx_opt {
            let _ = tx.send(last_sent);
        }
    }
    drop(tts_tx_opt);

    match stream_res {
        Ok(()) => {
            println!();
            if was_cancelled.load(std::sync::atomic::Ordering::SeqCst)
                || (update_ui && ctx.state_manager.is_interrupted())
            {
                if let Some(handle) = tts_handle {
                    let _ = handle.await;
                }
                return;
            }

            let (_thought, mut clean_reply) = voice_ai::ai::filter_thinking_content(&raw_reply_acc);
            if clean_reply.trim().is_empty() {
                if !visible_acc.trim().is_empty() {
                    clean_reply = visible_acc.trim().to_string();
                } else {
                    clean_reply =
                        "Dạ, tôi chưa tổng hợp kịp câu trả lời. Bạn hỏi lại ngắn gọn hơn giúp tôi nhé."
                            .to_string();
                }
            }

            {
                let mut hist = ctx.history.lock().unwrap();
                hist.push_turn(prompt, &clean_reply);
            }

            if update_ui {
                ctx.state_manager
                    .set_state_full(
                        AssistantState::Speaking,
                        Some(clean_reply.clone()),
                        Some(prompt.to_string()),
                    )
                    .await;
            }

            if let Some(handle) = tts_handle {
                let _ = handle.await;
            }

            if update_ui {
                if !ctx.state_manager.has_manual_trigger() {
                    ctx.state_manager.set_state(AssistantState::Idle, None).await;
                }
            }
        }
        Err(err_msg) => {
            if let Some(handle) = tts_handle {
                let _ = handle.await;
            }
            let msg = format!(
                "Dạ, hiện tại dịch vụ {} chưa thể xử lý mô hình '{}': {}",
                backend_label, target_model, err_msg
            );
            println!("⚠️ {}", msg);
            if speak && ctx.tts.is_available() {
                let tts_bg = ctx.tts.clone();
                let mgr_bg = if update_ui {
                    Some(ctx.state_manager.clone())
                } else {
                    None
                };
                let _ = tokio::task::spawn_blocking(move || {
                    tts_bg.speak(
                        "Dạ, hiện tại dịch vụ trí tuệ nhân tạo chưa sẵn sàng.",
                        mgr_bg.as_ref(),
                    );
                })
                .await;
            }
            if update_ui {
                if !ctx.state_manager.has_manual_trigger() {
                    ctx.state_manager.set_state(AssistantState::Idle, None).await;
                }
            }
        }
    }
}
