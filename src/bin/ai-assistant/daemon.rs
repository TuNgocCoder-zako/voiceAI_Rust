use super::context::AppContext;
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Instant, SystemTime};
use voice_ai::audio::{
    cosine_similarity, detect_wake_word, evaluate_sample_quality,
    extract_active_speech_from_frames, l2_normalize, take_voice_enrollment_request,
    AudioRecorder, SileroVad, UnifiedWakeWordEngine, VerifyOutcome, WakeWordType, WhisperEngine,
    ENROLL_REQUIRED_SHOTS,
};
use voice_ai::core::nlu::fast_path_nlu;
use voice_ai::core::nlu::router::TIMER_MANAGER;
use voice_ai::core::state::{
    is_onboarding_completed, take_open_settings_request, AssistantState, SystemCheckSummary,
    UiVoiceOption,
};
use voice_ai::ipc::server::{ActionRequest, IpcServer};
use voice_ai::speech::tts::available_voice_profiles;
use voice_ai::speech::{play_chime, ChimeType};
use voice_ai::tools::system::is_media_playing;

fn check_tcp_reachable(endpoint: &str) -> bool {
    let clean = endpoint
        .trim()
        .trim_start_matches("http://")
        .trim_start_matches("https://");
    let host_port = clean.split('/').next().unwrap_or("127.0.0.1:11434");
    let target = if host_port.contains(':') {
        host_port.to_string()
    } else {
        format!("{}:11434", host_port)
    };
    use std::net::ToSocketAddrs;
    if let Ok(mut addrs) = target.to_socket_addrs() {
        if let Some(addr) = addrs.next() {
            return std::net::TcpStream::connect_timeout(
                &addr,
                std::time::Duration::from_millis(250),
            )
            .is_ok();
        }
    }
    false
}

fn collect_system_checks(ctx: &AppContext) -> SystemCheckSummary {
    let mic_ok = std::process::Command::new("wpctl")
        .args(["get-volume", "@DEFAULT_AUDIO_SOURCE@"])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(true);
    let tts_ok = ctx.tts.is_available();
    let ollama_ok = check_tcp_reachable(&ctx.config.ollama_url);
    SystemCheckSummary {
        mic_ok,
        tts_ok,
        ollama_ok,
        ollama_model: ctx.config.model.clone(),
        whisper_gpu: ctx.whisper.is_using_gpu(),
    }
}

async fn open_settings_panel(ctx: &AppContext, onboarding: bool) {
    let enrolled_now = ctx.owner_voice.lock().unwrap().is_enrolled_active();
    ctx.state_manager.set_owner_enrolled(enrolled_now);
    let ollama_url = ctx.config.ollama_url.clone();
    let cfg_model = ctx.config.model.clone();
    let tts_ok = ctx.tts.is_available();
    let whisper_gpu = ctx.whisper.is_using_gpu();
    let checks = tokio::task::spawn_blocking(move || SystemCheckSummary {
        mic_ok: std::process::Command::new("wpctl")
            .args(["get-volume", "@DEFAULT_AUDIO_SOURCE@"])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(true),
        tts_ok,
        ollama_ok: check_tcp_reachable(&ollama_url),
        ollama_model: cfg_model,
        whisper_gpu,
    })
    .await
    .unwrap_or_else(|_| collect_system_checks(ctx));

    let voices: Vec<UiVoiceOption> = available_voice_profiles()
        .into_iter()
        .map(|p| UiVoiceOption {
            id: p.id.to_string(),
            name: format!("{} ({})", p.display_name, p.gender),
            note: p.region_note.to_string(),
        })
        .collect();

    ctx.state_manager.trigger_settings(onboarding, checks, voices);
    tokio::spawn(async {
        tokio::time::sleep(tokio::time::Duration::from_millis(120)).await;
        crate::platform::focus_overlay_window();
    });
}

pub async fn run_daemon(ctx: AppContext) -> Result<(), Box<dyn std::error::Error>> {
    println!("🌟 Khởi chạy Voice AI Assistant Daemon (Rust Core v3.5.0)...");
    crate::platform::ensure_mic_levels();
    if let Err(e) = ctx.whisper.preload() {
        eprintln!("⚠️ Chưa nạp sẵn được Whisper RAM: {}", e);
    }
    println!("🎧 Đang khởi tạo bộ lắng nghe từ khóa ('Alexa', 'Hey Jarvis' qua ONNX; 'Trợ lý ơi' ở chế độ Whisper dự phòng)...");

    let (action_tx, mut action_rx) = tokio::sync::mpsc::channel::<ActionRequest>(64);

    // Kích hoạt luồng đếm ngược Hẹn giờ / Báo thức chạy nền
    TIMER_MANAGER.spawn_watcher(ctx.tts.clone(), ctx.state_manager.clone());

    let server = IpcServer::new(&ctx.config.socket_path, ctx.state_manager.clone(), action_tx);

    tokio::spawn(async move {
        if let Err(e) = server.run().await {
            eprintln!("Lỗi IPC Server: {}", e);
        }
    });

    // Giám sát và tự động duy trì giao diện Dynamic Island Overlay luôn chạy
    tokio::spawn(async {
        loop {
            let _ = tokio::task::spawn_blocking(crate::platform::ensure_overlay_running).await;
            tokio::time::sleep(tokio::time::Duration::from_secs(5)).await;
        }
    });

    let ww_ctx = ctx.clone();
    let wake_whisper = Arc::new(WhisperEngine::fast_wake_engine());

    std::thread::Builder::new()
        .name("wake-word-worker".to_string())
        .spawn(move || {
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                rt.block_on(run_wake_word_loop(ww_ctx, wake_whisper));
            }));
            if res.is_err() {
                eprintln!("💥 [FATAL] wake-word-worker bị panic! Thoát tiến trình để systemd tự khởi động lại...");
                std::process::exit(1);
            }
        })
        .expect("Failed to spawn wake-word-worker thread");

    println!("⚡ Trợ lý đã sẵn sàng nhận lệnh qua Giọng nói (Wake Word) hoặc IPC Socket.");
    ctx.state_manager.set_state(AssistantState::Idle, None).await;

    if !is_onboarding_completed() && !ctx.owner_voice.lock().unwrap().is_enrolled_active() {
        let onb_ctx = ctx.clone();
        tokio::spawn(async move {
            tokio::time::sleep(tokio::time::Duration::from_millis(700)).await;
            open_settings_panel(&onb_ctx, true).await;
        });
    }

    while let Some(action) = action_rx.recv().await {
        match action {
            ActionRequest::Trigger => {
                println!("🔔 Nhận sự kiện Trigger: Đang kích hoạt micro lắng nghe...");
            }
            ActionRequest::Stop => {
                println!("⏹️ Nhận sự kiện Stop: Đã dừng.");
                voice_ai::tools::system::cancel_pending_sleep();
                ctx.state_manager.stop_all();
                ctx.state_manager.set_state(AssistantState::Idle, None).await;
            }
            ActionRequest::Relisten => {
                println!("🔄 Nhận sự kiện Relisten: Dừng tác vụ cũ và mở mic nghe lượt mới...");
            }
            ActionRequest::Speak(text) => {
                let focus_guard =
                    voice_ai::tools::system::AssistantAudioFocusGuard::acquire(true);
                if ctx.tts.is_speaking() {
                    ctx.state_manager.stop_all();
                    tokio::time::sleep(tokio::time::Duration::from_millis(80)).await;
                }
                ctx.state_manager.reset_interrupt();

                let act_ctx = ctx.clone();
                let start_gen = act_ctx.state_manager.current_generation();
                tokio::spawn(async move {
                    let _audio_focus = focus_guard;
                    act_ctx
                        .state_manager
                        .set_state_full(AssistantState::Speaking, Some(text.clone()), None)
                        .await;
                    if act_ctx.tts.is_available() {
                        let tts_bg = act_ctx.tts.clone();
                        let mgr_bg = act_ctx.state_manager.clone();
                        let txt_bg = text.clone();
                        let _ = tokio::task::spawn_blocking(move || {
                            tts_bg.speak(&txt_bg, Some(&mgr_bg));
                        })
                        .await;
                    }
                    if act_ctx.state_manager.current_generation() == start_gen
                        && !act_ctx.state_manager.has_manual_trigger()
                        && !act_ctx.state_manager.has_enroll_trigger()
                    {
                        act_ctx.state_manager.set_state(AssistantState::Idle, None).await;
                    }
                });
            }
            ActionRequest::Chat => {
                if !ctx.owner_voice.lock().unwrap().is_enrolled_active() {
                    println!("🔒 [Owner Voice]: Chưa xác minh giọng chủ nhân — khóa Chat và chuyển sang đăng ký giọng.");
                    ctx.state_manager.request_enroll();
                    continue;
                }
                println!("💬 Nhận sự kiện Chat: Bật giao diện nhập văn bản...");
                ctx.state_manager.trigger_chat();
                tokio::spawn(async {
                    tokio::time::sleep(tokio::time::Duration::from_millis(150)).await;
                    crate::platform::focus_overlay_window();
                });
                let mgr = ctx.state_manager.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(tokio::time::Duration::from_millis(5000)).await;
                    if mgr.get_state_sync() == AssistantState::Idle {
                        mgr.reset_chat_to_idle();
                    }
                });
            }
            ActionRequest::Query { text, deep, silent } => {
                if !ctx.owner_voice.lock().unwrap().is_enrolled_active() {
                    println!("🔒 [Owner Voice]: Từ chối truy vấn '{}' — chưa xác minh giọng chủ nhân.", text);
                    let low = text.to_lowercase();
                    if low.contains("đăng ký giọng") || low.contains("xác minh giọng") {
                        ctx.state_manager.request_enroll();
                    } else {
                        let msg = "Chưa xác minh giọng chủ nhân. Chạy './setup.sh' hoặc 'ai-voice' để đăng ký trước.";
                        let st = ctx.state_manager.clone();
                        tokio::spawn(async move {
                            st.set_state_full(
                                AssistantState::Speaking,
                                Some(msg.to_string()),
                                None,
                            )
                            .await;
                            tokio::time::sleep(tokio::time::Duration::from_millis(2000)).await;
                            if st.get_state_sync() == AssistantState::Speaking {
                                st.set_state(AssistantState::Idle, None).await;
                            }
                        });
                    }
                    continue;
                }
                let focus_guard =
                    voice_ai::tools::system::AssistantAudioFocusGuard::acquire(!silent);
                if ctx.tts.is_speaking() || ctx.state_manager.get_state_sync() != AssistantState::Idle {
                    voice_ai::tools::system::cancel_pending_sleep();
                    ctx.state_manager.stop_all();
                    tokio::time::sleep(tokio::time::Duration::from_millis(80)).await;
                }
                ctx.state_manager.reset_interrupt();

                let act_ctx = ctx.clone();
                let start_gen = act_ctx.state_manager.current_generation();
                tokio::spawn(async move {
                    let _ = voice_ai::tools::files::advance_user_turn();
                    println!("👤 Bạn (Text/IPC): \"{}\"", text);

                    let (handled, rep) = if deep {
                        (false, String::new())
                    } else {
                        let q_bg = text.clone();
                        let app_bg = act_ctx.app_index.clone();
                        tokio::task::spawn_blocking(move || fast_path_nlu(&q_bg, &app_bg, false))
                            .await
                            .unwrap_or((false, String::new()))
                    };

                    if handled {
                        let enrolled_now = act_ctx.owner_voice.lock().unwrap().is_enrolled_active();
                        act_ctx.state_manager.set_owner_enrolled(enrolled_now);
                        println!("🤖 [Fast-Path]: {}", rep);
                        act_ctx
                            .state_manager
                            .set_state_full(
                                AssistantState::Speaking,
                                Some(rep.clone()),
                                Some(text.clone()),
                            )
                            .await;

                        if !silent && act_ctx.tts.is_available() && !rep.is_empty() {
                            let tts_bg = act_ctx.tts.clone();
                            let mgr_bg = act_ctx.state_manager.clone();
                            let rep_bg = rep.clone();
                            let _ = tokio::task::spawn_blocking(move || {
                                tts_bg.speak(&rep_bg, Some(&mgr_bg));
                            })
                            .await;
                        }
                        if act_ctx.state_manager.current_generation() == start_gen
                            && !act_ctx.state_manager.has_manual_trigger()
                            && !act_ctx.state_manager.has_enroll_trigger()
                        {
                            act_ctx.state_manager.set_state(AssistantState::Idle, None).await;
                        }
                    } else {
                        crate::pipeline::execute_llm_query(
                            &act_ctx,
                            &text,
                            deep,
                            true,
                            !silent,
                        )
                        .await;
                    }
                    crate::pipeline::finalize_audio_and_power(&act_ctx, focus_guard).await;
                });
            }
            ActionRequest::Enroll => {
                println!("🎙️ Nhận sự kiện Enroll: Chuẩn bị quy trình đăng ký giọng chủ nhân (5 lần gọi Alexa)...");
            }
            ActionRequest::Settings { onboarding } => {
                println!("⚙️ Mở bảng {} trên Overlay...", if onboarding { "Thiết lập lần đầu" } else { "Tinh chỉnh" });
                let s_ctx = ctx.clone();
                tokio::spawn(async move {
                    open_settings_panel(&s_ctx, onboarding).await;
                });
            }
            ActionRequest::ResetVoiceProfile => {
                ctx.owner_voice.lock().unwrap().reload_if_dirty();
                ctx.state_manager.set_owner_enrolled(false);
                println!("🔓 [Owner Voice]: Đã xóa hồ sơ giọng chủ nhân qua IPC.");
            }
        }
    }

    Ok(())
}

pub async fn run_wake_word_loop(
    ctx: AppContext,
    wake_whisper: Arc<WhisperEngine>,
) {
    let mut silero_vad = SileroVad::load_default();
    let mut wake_engine = UnifiedWakeWordEngine::load_default();

    if let Some(engine) = wake_engine.as_ref() {
        println!(
            "🎧 [Hands-Free]: {} + Silero VAD đã sẵn sàng ('Alexa', 'Hey Jarvis').",
            engine.backend_name()
        );
    } else {
        println!("⚠️ [Fallback]: Chưa nạp được Wake Word Engine, tạm dùng Whisper Wake Word.");
    }

    let mut last_music_check = Instant::now() - std::time::Duration::from_secs(5);
    let mut cached_music_playing = false;
    let mut last_heartbeat = Instant::now();
    let mut last_vad_log = Instant::now() - std::time::Duration::from_secs(5);
    let mut high_clipping_frames: u32 = 0;
    let mut last_mic_autofix = Instant::now() - std::time::Duration::from_secs(30);
    let mut last_vram_check = Instant::now();
    let mut last_mono_tick = Instant::now();
    let mut last_wall_tick = SystemTime::now();
    let mut tts_was_speaking = false;
    let idle_unload_secs = std::env::var("AI_ASSISTANT_WHISPER_IDLE_SECS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(600);
    let mut wake_ring: VecDeque<([f32; SileroVad::CHUNK_SAMPLES], f32)> =
        VecDeque::with_capacity(64);

    // Chạy lại ensure_mic_levels sau 3s khi luồng cpal đã mở để chặn WirePlumber tự khôi phục gain cũ
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(3));
        crate::platform::ensure_mic_levels();
    });

    let mut last_passive_enroll_attempt: Option<Instant> = None;

    // Lần đầu cài đặt / chưa có hồ sơ giọng: tự mở xác minh 5 lần gọi 'Alexa' trước khi cho phép trò chuyện
    if !ctx.owner_voice.lock().unwrap().is_enrolled_active()
        && ctx.owner_voice.lock().unwrap().is_model_available()
        && wake_engine.is_some()
        && !ctx.state_manager.has_enroll_trigger()
    {
        println!(
            "🔐 [Owner Voice]: Chưa phát hiện hồ sơ giọng chủ nhân — tự mở bước đăng ký giọng (5 lần gọi 'Alexa')..."
        );
        tokio::time::sleep(tokio::time::Duration::from_millis(900)).await;
        if !ctx.state_manager.is_interrupted() && !ctx.owner_voice.lock().unwrap().is_enrolled_active()
        {
            ctx.state_manager.take_enroll_trigger();
            let _ = take_voice_enrollment_request();
            run_enrollment_session(&ctx, wake_engine.as_mut(), silero_vad.as_mut()).await;
            last_passive_enroll_attempt = Some(Instant::now());
            wake_ring.clear();
            if let Some(eng) = wake_engine.as_mut() {
                eng.reset();
            }
            if let Some(v) = silero_vad.as_mut() {
                v.reset();
            }
            ctx.recorder.flush();
        }
    }

    loop {
        // Phát hiện máy vừa tỉnh dậy từ Suspend/Sleep qua bước nhảy đồng hồ thực
        let now_mono = Instant::now();
        let now_wall = SystemTime::now();
        let mono_dt = now_mono.duration_since(last_mono_tick).as_secs_f32();
        let wall_dt = now_wall
            .duration_since(last_wall_tick)
            .map(|d| d.as_secs_f32())
            .unwrap_or(mono_dt);
        last_mono_tick = now_mono;
        last_wall_tick = now_wall;
        if wall_dt - mono_dt > 5.0 {
            println!(
                "🌅 [Power]: Phát hiện máy vừa thức dậy sau chế độ ngủ (+{:.1}s) -> Khởi tạo lại micro & PipeWire.",
                wall_dt - mono_dt
            );
            ctx.recorder.reinit_stream();
            std::thread::spawn(crate::platform::ensure_mic_levels);
            wake_ring.clear();
            if let Some(eng) = wake_engine.as_mut() {
                eng.reset();
            }
            if let Some(v) = silero_vad.as_mut() {
                v.reset();
            }
            ctx.recorder.flush();
        }

        // Giải phóng VRAM Whisper nếu daemon rảnh lâu (tự nạp nóng lại ở lượt gọi kế tiếp)
        if last_vram_check.elapsed() >= std::time::Duration::from_secs(30) {
            last_vram_check = Instant::now();
            if ctx.state_manager.get_state_sync() == AssistantState::Idle
                && ctx.whisper.unload_if_idle(idle_unload_secs)
            {
                println!(
                    "💤 [Whisper VRAM]: Đã tạm giải phóng VRAM sau {}s không sử dụng (sẽ tự nạp lại khi gọi).",
                    idle_unload_secs
                );
            }
        }

        // 0. Ưu tiên mở bảng Tinh chỉnh / Thiết lập nếu được yêu cầu qua giọng nói
        if take_open_settings_request() {
            open_settings_panel(&ctx, false).await;
            tokio::time::sleep(tokio::time::Duration::from_millis(200)).await;
            continue;
        }

        // 0.1. Ưu tiên xử lý quy trình đăng ký giọng chủ nhân (5 lần gọi Alexa)
        if ctx.state_manager.has_enroll_trigger() || take_voice_enrollment_request() {
            for _ in 0..20 {
                if !ctx.tts.is_speaking() {
                    break;
                }
                tokio::time::sleep(tokio::time::Duration::from_millis(25)).await;
            }
            ctx.state_manager.take_enroll_trigger();
            let _ = take_voice_enrollment_request();
            ctx.state_manager.reset_interrupt();

            run_enrollment_session(&ctx, wake_engine.as_mut(), silero_vad.as_mut()).await;
            ctx.state_manager.take_enroll_trigger();
            ctx.state_manager.take_manual_trigger();
            let _ = take_voice_enrollment_request();
            wake_ring.clear();
            if let Some(eng) = wake_engine.as_mut() {
                eng.reset();
            }
            if let Some(v) = silero_vad.as_mut() {
                v.reset();
            }
            ctx.recorder.flush();
            tokio::time::sleep(tokio::time::Duration::from_millis(300)).await;
            continue;
        }

        // 1. Ưu tiên xử lý kích hoạt thủ công (--trigger / --relisten)
        if ctx.state_manager.has_manual_trigger() {
            for _ in 0..20 {
                if !ctx.tts.is_speaking() {
                    break;
                }
                tokio::time::sleep(tokio::time::Duration::from_millis(25)).await;
            }
            ctx.state_manager.take_manual_trigger();
            ctx.state_manager.reset_interrupt();

            if !ctx.owner_voice.lock().unwrap().is_enrolled_active() {
                println!(
                    "🔒 [Owner Voice]: Chưa đăng ký giọng chủ nhân — mở quy trình đăng ký trước khi trò chuyện."
                );
                run_enrollment_session(&ctx, wake_engine.as_mut(), silero_vad.as_mut()).await;
                last_passive_enroll_attempt = Some(Instant::now());
            } else {
                crate::pipeline::capture_and_handle_followup_with_bargein(
                    &ctx,
                    "Manual Trigger",
                    silero_vad.as_mut(),
                    wake_engine.as_mut(),
                    false,
                    None,
                )
                .await;
            }

            wake_ring.clear();
            if let Some(eng) = wake_engine.as_mut() {
                eng.reset();
            }
            ctx.recorder.flush();
            if !ctx.state_manager.has_manual_trigger() && !ctx.state_manager.has_enroll_trigger() {
                tokio::time::sleep(tokio::time::Duration::from_millis(350)).await;
            }
            continue;
        }

        // 2. Xử lý tín hiệu --stop
        if ctx.state_manager.is_interrupted() {
            if ctx.tts.is_speaking() {
                tokio::time::sleep(tokio::time::Duration::from_millis(50)).await;
                continue;
            }
            tokio::time::sleep(tokio::time::Duration::from_millis(150)).await;
            if !ctx.state_manager.has_manual_trigger() && !ctx.state_manager.has_enroll_trigger() {
                ctx.state_manager.reset_interrupt();
            }
            wake_ring.clear();
            if let Some(eng) = wake_engine.as_mut() {
                eng.reset();
            }
            ctx.recorder.flush();
            continue;
        }

        // 3. Khi đang nói (TTS) hoặc Thinking: theo dõi Voice Barge-in; các trạng thái khác: tạm nghỉ nhẹ
        let st_now = ctx.state_manager.get_state_sync();
        if ctx.tts.is_speaking() || st_now != AssistantState::Idle {
            if ctx.tts.is_speaking() || st_now == AssistantState::Thinking {
                if let Some((barge_label, barge_s1)) = crate::pipeline::poll_barge_in_step(
                    &ctx,
                    &mut wake_ring,
                    silero_vad.as_mut(),
                    wake_engine.as_mut(),
                    &mut tts_was_speaking,
                ) {
                    ctx.state_manager.trigger_listen();
                    crate::pipeline::wait_barge_in_cleanup(
                        &ctx,
                        silero_vad.as_mut(),
                        wake_engine.as_mut(),
                    )
                    .await;
                    crate::pipeline::capture_and_handle_followup_with_bargein(
                        &ctx,
                        &barge_label,
                        silero_vad.as_mut(),
                        wake_engine.as_mut(),
                        true,
                        Some(barge_s1),
                    )
                    .await;
                    wake_ring.clear();
                    if let Some(eng) = wake_engine.as_mut() {
                        eng.reset();
                    }
                    ctx.recorder.flush();
                    continue;
                }
                tokio::time::sleep(tokio::time::Duration::from_millis(14)).await;
            } else {
                tts_was_speaking = false;
                tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;
                wake_ring.clear();
                if let Some(eng) = wake_engine.as_mut() {
                    eng.reset();
                }
                ctx.recorder.flush();
            }
            continue;
        }
        tts_was_speaking = false;

        // 4A. NHÁNH CHÍNH: UnifiedWakeWordEngine (Porcupine 32ms hoặc openWakeWord ONNX)
        if let Some(engine) = wake_engine.as_mut() {
            if last_music_check.elapsed() >= std::time::Duration::from_secs(2) {
                cached_music_playing = is_media_playing();
                last_music_check = Instant::now();
            }

            let mut frame_512 = [0.0f32; SileroVad::CHUNK_SAMPLES];
            match ctx.recorder.read_frame_f32(&mut frame_512, Some(&ctx.state_manager)) {
                Ok(true) => {
                    let rms = (frame_512.iter().map(|&s| s * s).sum::<f32>() / frame_512.len() as f32).sqrt();
                    let vad_prob = silero_vad
                        .as_mut()
                        .and_then(|v| v.process_chunk(&frame_512).ok())
                        .unwrap_or(1.0);

                    if wake_ring.len() >= 60 {
                        wake_ring.pop_front();
                    }
                    wake_ring.push_back((frame_512, vad_prob));

                    if (rms >= 0.14 && vad_prob < 0.12) || rms >= 0.35 {
                        high_clipping_frames = high_clipping_frames.saturating_add(1);
                        if high_clipping_frames >= 25
                            && last_mic_autofix.elapsed() >= std::time::Duration::from_secs(20)
                        {
                            println!(
                                "🔧 [Audio]: Phát hiện mic bị quá tải/tăng gain đột biến (RMS={:.3}, VAD={:.2}) -> Tự động hạ Capture/Boost chống rè.",
                                rms, vad_prob
                            );
                            high_clipping_frames = 0;
                            last_mic_autofix = Instant::now();
                            std::thread::spawn(crate::platform::ensure_mic_levels);
                        }
                    } else {
                        high_clipping_frames = 0;
                    }

                    match engine.process_frame_512(&frame_512, vad_prob, cached_music_playing) {
                        Ok(res) => {
                            // Ghi log chi tiết khi phát hiện giọng người (VAD >= 0.20) hoặc âm lượng có tiếng nói (RMS >= 0.02)
                            if vad_prob >= 0.20 || rms >= 0.025 {
                                if last_vad_log.elapsed() >= std::time::Duration::from_millis(500) {
                                    println!(
                                        "🎙️ [Thu âm]: Giọng nói (VAD={:.2}, RMS={:.3}) | {}",
                                        vad_prob,
                                        rms,
                                        if res.debug_summary.is_empty() { "chờ điểm OWW..." } else { &res.debug_summary }
                                    );
                                    last_vad_log = Instant::now();
                                }
                            } else if last_heartbeat.elapsed() >= std::time::Duration::from_secs(5) {
                                println!(
                                    "🎙️ [Túc trực]: Mic đang lắng nghe (RMS={:.4}, VAD={:.2}) | {}",
                                    rms,
                                    vad_prob,
                                    if res.debug_summary.is_empty() { "sẵn sàng" } else { &res.debug_summary }
                                );
                                last_heartbeat = Instant::now();
                            }

                            if let Some(hit) = res.detected {
                                println!(
                                    "\n✨ [{}: {}] Độ khớp: {:.2} (Ngưỡng: {:.2}{})",
                                    hit.backend,
                                    hit.wake_word.name(),
                                    hit.score,
                                    res.active_threshold,
                                    if cached_music_playing { " 🎵" } else { "" }
                                );

                                let mut needs_enrollment = false;
                                let (owner_allowed, owner_stage1_score) = {
                                    let mut owner_mgr = ctx.owner_voice.lock().unwrap();
                                    if owner_mgr.is_enrolled_active() {
                                        let clip = extract_active_speech_from_frames(
                                            wake_ring.make_contiguous(),
                                        );
                                        match owner_mgr.verify_samples_f32(&clip, false, true) {
                                            VerifyOutcome::Accepted {
                                                score,
                                                threshold,
                                                adapted,
                                            } => {
                                                println!(
                                                    "🔐 [Owner Voice]: Khớp chủ nhân (score={:.3} >= {:.3}{})",
                                                    score,
                                                    threshold,
                                                    if adapted { ", đã thích nghi" } else { "" }
                                                );
                                                (true, Some(score))
                                            }
                                            VerifyOutcome::Rejected { score, threshold } => {
                                                println!(
                                                    "🚫 [Owner Voice]: Im lặng bỏ qua — không khớp giọng chủ nhân (score={:.3} < {:.3})",
                                                    score, threshold
                                                );
                                                (false, None)
                                            }
                                            VerifyOutcome::AudioError(err) => {
                                                println!(
                                                    "🚫 [Owner Voice]: Im lặng bỏ qua — mẫu wake word không hợp lệ ({})",
                                                    err
                                                );
                                                (false, None)
                                            }
                                            VerifyOutcome::NotEnrolled => {
                                                needs_enrollment = true;
                                                (false, None)
                                            }
                                        }
                                    } else {
                                        needs_enrollment = true;
                                        (false, None)
                                    }
                                };

                                if needs_enrollment {
                                    println!("🔒 [Owner Voice]: Chưa đăng ký giọng chủ nhân — khóa mở hội thoại AI.");
                                    wake_ring.clear();
                                    engine.reset();
                                    engine.cancel_cooldown();
                                    if let Some(v) = silero_vad.as_mut() {
                                        v.reset();
                                    }
                                    ctx.recorder.flush();
                                    let allow_prompt = last_passive_enroll_attempt
                                        .map(|t| t.elapsed() >= std::time::Duration::from_secs(15))
                                        .unwrap_or(true);
                                    if allow_prompt {
                                        last_passive_enroll_attempt = Some(Instant::now());
                                        ctx.state_manager.request_enroll();
                                    }
                                    continue;
                                }

                                if !owner_allowed {
                                    wake_ring.clear();
                                    engine.reset();
                                    engine.cancel_cooldown();
                                    if let Some(v) = silero_vad.as_mut() {
                                        v.reset();
                                    }
                                    ctx.recorder.flush();
                                    continue;
                                }

                                let hit_label =
                                    format!("{}: {}", hit.backend, hit.wake_word.name());
                                let err_backend = engine.backend_name();
                                let _ = err_backend;
                                wake_ring.clear();
                                crate::pipeline::capture_and_handle_followup_with_bargein(
                                    &ctx,
                                    &hit_label,
                                    silero_vad.as_mut(),
                                    wake_engine.as_mut(),
                                    true, // Cho phép nói liền 1 hơi & ngắt lời Barge-In!
                                    owner_stage1_score,
                                )
                                .await;

                                if !ctx.state_manager.has_manual_trigger()
                                    && !ctx.state_manager.has_enroll_trigger()
                                    && !ctx.tts.is_speaking()
                                {
                                    ctx.state_manager.set_state(AssistantState::Idle, None).await;
                                }

                                if let Some(eng) = wake_engine.as_mut() {
                                    eng.reset();
                                }
                                if let Some(v) = silero_vad.as_mut() {
                                    v.reset();
                                }
                                ctx.recorder.flush();
                                if !ctx.state_manager.has_manual_trigger()
                                    && !ctx.state_manager.has_enroll_trigger()
                                {
                                    tokio::time::sleep(tokio::time::Duration::from_millis(350)).await;
                                }
                            }
                        }
                        Err(e) => eprintln!("⚠️ Lỗi Wake Word ({}): {}", engine.backend_name(), e),
                    }
                }
                Ok(false) => continue,
                Err(e) => {
                    eprintln!("Lỗi đọc luồng audio cpal: {}", e);
                    tokio::time::sleep(tokio::time::Duration::from_millis(300)).await;
                }
            }
            continue;
        }

        // 4B. NHÁNH DỰ PHÒNG (khi máy chưa tải tệp .onnx): dùng lại vòng lặp Whisper cũ
        let record_res = ctx
            .recorder
            .record(3.5, Some(&ctx.state_manager))
            .map_err(|e| e.to_string());
        if let Ok(samples) = record_res {
            if ctx.state_manager.has_manual_trigger()
                || ctx.state_manager.is_interrupted()
                || ctx.state_manager.get_state_sync() != AssistantState::Idle
                || samples.len() < 3200
            {
                continue;
            }
            let temp_wav = "/tmp/wake_input.wav";
            if AudioRecorder::save_wav(&samples, temp_wav, 16000).is_ok() {
                if let Ok(transcript) = wake_whisper.transcribe_wav(temp_wav) {
                    let trimmed = transcript.trim();
                    if !trimmed.is_empty() {
                        println!("🎧 [Mic]: \"{}\"", trimmed);
                        if let Some((wake_word, cmd)) = detect_wake_word(trimmed) {
                            if !ctx.owner_voice.lock().unwrap().is_enrolled_active() {
                                println!("🔒 [Owner Voice]: Chưa xác minh giọng chủ nhân — bỏ qua lệnh wake word dự phòng.");
                                continue;
                            }
                            let voiced = voice_ai::audio::extract_voiced_speech_i16(
                                &samples,
                                silero_vad.as_mut(),
                            );
                            if !crate::pipeline::verify_mic_entrance_speech(
                                &ctx,
                                &voiced,
                                None,
                                &format!("Whisper Wake: {}", wake_word.name()),
                                false,
                            ) {
                                continue;
                            }
                            if cmd.is_empty() {
                                crate::pipeline::capture_and_handle_followup(
                                    &ctx,
                                    &format!("Wake Word: {}", wake_word.name()),
                                    silero_vad.as_mut(),
                                    false,
                                )
                                .await;

                                if !ctx.state_manager.has_manual_trigger() && !ctx.tts.is_speaking() {
                                    ctx.state_manager.set_state(AssistantState::Idle, None).await;
                                }
                            } else {
                                let audio_focus =
                                    voice_ai::tools::system::AssistantAudioFocusGuard::acquire(true);
                                play_chime(ChimeType::Wake);
                                let keep_alive = crate::pipeline::is_continuous_chat_enabled()
                                    && !crate::pipeline::should_end_session_after_command(&cmd);
                                let should_continue =
                                    crate::pipeline::execute_voice_command_session(
                                        &ctx,
                                        &cmd,
                                        true,
                                        !keep_alive,
                                    )
                                    .await;
                                if keep_alive
                                    && should_continue
                                    && !crate::pipeline::should_end_session_after_command(&cmd)
                                {
                                    crate::pipeline::run_followup_session(
                                        &ctx,
                                        silero_vad.as_mut(),
                                        None,
                                    )
                                    .await;
                                }
                                crate::pipeline::finalize_audio_and_power(&ctx, audio_focus).await;
                            }
                            if !ctx.state_manager.has_manual_trigger()
                                && !ctx.state_manager.has_enroll_trigger()
                            {
                                tokio::time::sleep(tokio::time::Duration::from_millis(450)).await;
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Quy trình đăng ký giọng nói chủ nhân qua 5 lần gọi "Alexa".
pub async fn run_enrollment_session(
    ctx: &AppContext,
    mut wake_engine: Option<&mut UnifiedWakeWordEngine>,
    mut silero_vad: Option<&mut SileroVad>,
) {
    let model_ready = ctx.owner_voice.lock().unwrap().is_model_available();
    if !model_ready {
        eprintln!("⚠️ [Enroll]: Chưa có mô hình ONNX Speaker ID (models/speaker/campplus_sv_zh_en_16k.onnx).");
        ctx.state_manager
            .set_state_full(
                AssistantState::Speaking,
                Some("Thiếu mô hình nhận diện giọng nói ONNX.".to_string()),
                None,
            )
            .await;
        tokio::time::sleep(tokio::time::Duration::from_millis(1800)).await;
        ctx.state_manager.set_state(AssistantState::Idle, None).await;
        return;
    }

    let Some(engine) = wake_engine.as_deref_mut() else {
        eprintln!("⚠️ [Enroll]: Cần bật openWakeWord ONNX để thu 5 lần gọi 'Alexa'.");
        ctx.state_manager
            .set_state_full(
                AssistantState::Speaking,
                Some("Chưa nạp bộ nhận diện từ khóa Alexa ONNX.".to_string()),
                None,
            )
            .await;
        tokio::time::sleep(tokio::time::Duration::from_millis(1800)).await;
        ctx.state_manager.set_state(AssistantState::Idle, None).await;
        return;
    };

    let _audio_focus = voice_ai::tools::system::AssistantAudioFocusGuard::acquire(true);
    let total = ENROLL_REQUIRED_SHOTS as u8;

    ctx.state_manager
        .set_enroll_state(
            1,
            total,
            "Đăng ký giọng chủ nhân (1/5)",
            "Hãy gọi 'Alexa' 5 lần để hệ thống ghi nhớ giọng của bạn",
        )
        .await;

    if ctx.tts.is_available() {
        let tts_bg = ctx.tts.clone();
        let mgr_bg = ctx.state_manager.clone();
        let _ = tokio::task::spawn_blocking(move || {
            tts_bg.speak(
                "Hãy gọi Alexa năm lần theo từng bước để tôi ghi nhớ giọng của bạn.",
                Some(&mgr_bg),
            );
        })
        .await;
    }

    if ctx.state_manager.is_interrupted() {
        ctx.state_manager.reset_interrupt();
        ctx.state_manager.set_state(AssistantState::Idle, None).await;
        return;
    }

    engine.reset();
    if let Some(vad) = silero_vad.as_deref_mut() {
        vad.reset();
    }
    tokio::time::sleep(tokio::time::Duration::from_millis(180)).await;
    ctx.recorder.flush();
    play_chime(ChimeType::Wake);
    tokio::time::sleep(tokio::time::Duration::from_millis(150)).await;
    ctx.recorder.flush();

    let mut collected: Vec<Vec<f32>> = Vec::with_capacity(ENROLL_REQUIRED_SHOTS);
    let mut ring: VecDeque<([f32; SileroVad::CHUNK_SAMPLES], f32)> = VecDeque::with_capacity(64);
    let mut last_progress = Instant::now();
    let max_idle_per_shot = std::time::Duration::from_secs(25);

    ctx.state_manager
        .set_enroll_state(
            1,
            total,
            "Gọi 'Alexa' lần 1/5",
            "Nói tự nhiên ở khoảng cách ngồi bình thường",
        )
        .await;

    while collected.len() < ENROLL_REQUIRED_SHOTS {
        if ctx.state_manager.is_interrupted() {
            println!("🛑 [Enroll]: Người dùng đã hủy quá trình đăng ký giọng nói.");
            ctx.state_manager.reset_interrupt();
            ctx.state_manager.set_state(AssistantState::Idle, None).await;
            return;
        }
        let _ = ctx.state_manager.take_manual_trigger();

        if last_progress.elapsed() >= max_idle_per_shot {
            println!("⌛ [Enroll]: Hết thời gian chờ gọi 'Alexa', tự động thoát chế độ đăng ký.");
            if ctx.tts.is_available() {
                let tts_bg = ctx.tts.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    tts_bg.speak("Đã hết thời gian chờ, hủy đăng ký giọng nói.", None);
                })
                .await;
            }
            ctx.state_manager.set_state(AssistantState::Idle, None).await;
            return;
        }

        let mut frame_512 = [0.0f32; SileroVad::CHUNK_SAMPLES];
        match ctx.recorder.read_frame_f32(&mut frame_512, Some(&ctx.state_manager)) {
            Ok(true) => {
                let vad_prob = silero_vad
                    .as_deref_mut()
                    .and_then(|v| v.process_chunk(&frame_512).ok())
                    .unwrap_or(1.0);
                if ring.len() >= 60 {
                    ring.pop_front();
                }
                ring.push_back((frame_512, vad_prob));

                if let Ok(res) = engine.process_frame_512(&frame_512, vad_prob, false) {
                    if let Some(hit) = res.detected {
                        if hit.wake_word != WakeWordType::Alexa {
                            continue;
                        }
                        let step_idx = collected.len() + 1;
                        let clip = extract_active_speech_from_frames(ring.make_contiguous());

                        match evaluate_sample_quality(&clip) {
                            Ok((rms, dur)) => {
                                let emb_res = {
                                    let mut owner_mgr = ctx.owner_voice.lock().unwrap();
                                    owner_mgr.extract_embedding(&clip)
                                };
                                match emb_res {
                                    Ok(emb) => {
                                        let consistent = if collected.is_empty() {
                                            true
                                        } else {
                                            let dim = emb.len();
                                            let mut mean = vec![0.0f32; dim];
                                            for prev in &collected {
                                                for (m, &x) in mean.iter_mut().zip(prev.iter()) {
                                                    *m += x;
                                                }
                                            }
                                            l2_normalize(&mut mean);
                                            let sim = cosine_similarity(&emb, &mean);
                                            println!(
                                                "🎙️ [Enroll {}/{}]: Độ đồng nhất với mẫu trước = {:.3}",
                                                step_idx, ENROLL_REQUIRED_SHOTS, sim
                                            );
                                            sim >= 0.36
                                        };

                                        if !consistent {
                                            play_chime(ChimeType::Error);
                                            ctx.state_manager
                                                .set_enroll_state(
                                                    step_idx as u8,
                                                    total,
                                                    &format!("Gọi lại 'Alexa' ({}/5)", step_idx),
                                                    "Mẫu vừa rồi chưa khớp giọng trước đó — vui lòng gọi lại",
                                                )
                                                .await;
                                        } else {
                                            collected.push(emb);
                                            last_progress = Instant::now();
                                            println!(
                                                "✅ [Enroll {}/{}]: Thu mẫu 'Alexa' đạt chuẩn ({:.2}s, RMS={:.3}).",
                                                collected.len(),
                                                ENROLL_REQUIRED_SHOTS,
                                                dur,
                                                rms
                                            );
                                            play_chime(ChimeType::Success);

                                            if collected.len() < ENROLL_REQUIRED_SHOTS {
                                                let next = collected.len() + 1;
                                                ctx.state_manager
                                                    .set_enroll_state(
                                                        next as u8,
                                                        total,
                                                        &format!("Gọi 'Alexa' lần {}/5", next),
                                                        &format!("Đã lưu mẫu {}/5 — mời bạn gọi tiếp!", collected.len()),
                                                    )
                                                    .await;
                                            }
                                        }
                                    }
                                    Err(err) => {
                                        play_chime(ChimeType::Error);
                                        ctx.state_manager
                                            .set_enroll_state(
                                                step_idx as u8,
                                                total,
                                                &format!("Gọi lại 'Alexa' ({}/5)", step_idx),
                                                &err,
                                            )
                                            .await;
                                    }
                                }
                            }
                            Err(reason) => {
                                play_chime(ChimeType::Error);
                                ctx.state_manager
                                    .set_enroll_state(
                                        step_idx as u8,
                                        total,
                                        &format!("Gọi lại 'Alexa' ({}/5)", step_idx),
                                        &reason,
                                    )
                                    .await;
                            }
                        }

                        ring.clear();
                        engine.reset();
                        if let Some(vad) = silero_vad.as_deref_mut() {
                            vad.reset();
                        }
                        tokio::time::sleep(tokio::time::Duration::from_millis(380)).await;
                        engine.cancel_cooldown();
                        ctx.recorder.flush();
                    }
                }
            }
            Ok(false) => {
                if ctx.state_manager.is_interrupted() {
                    ctx.state_manager.reset_interrupt();
                    ctx.state_manager.set_state(AssistantState::Idle, None).await;
                    return;
                }
            }
            Err(e) => {
                eprintln!("⚠️ [Enroll] Lỗi thu âm: {}", e);
                tokio::time::sleep(tokio::time::Duration::from_millis(250)).await;
            }
        }
    }

    let save_res = {
        let mut owner_mgr = ctx.owner_voice.lock().unwrap();
        owner_mgr.enroll_embeddings(collected)
    };
    match save_res {
        Ok(prof) => {
            ctx.state_manager.set_owner_enrolled(true);
            println!(
                "🔐 [Enroll]: Hoàn tất 5/5 mẫu! Đã lưu hồ sơ giọng chủ nhân (ngưỡng={:.2}).",
                prof.verify_threshold
            );
            let done_msg = "Đã lưu xong giọng chủ nhân (5/5).";
            ctx.state_manager
                .set_state_full(AssistantState::Speaking, Some(done_msg.to_string()), None)
                .await;
            if ctx.tts.is_available() {
                let tts_bg = ctx.tts.clone();
                let mgr_bg = ctx.state_manager.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    tts_bg.speak(
                        "Đã đăng ký thành công giọng nói chủ nhân qua năm lần gọi Alexa.",
                        Some(&mgr_bg),
                    );
                })
                .await;
            }
        }
        Err(e) => {
            eprintln!("❌ [Enroll]: Lưu hồ sơ thất bại: {}", e);
            ctx.state_manager
                .set_state_full(AssistantState::Speaking, Some(e), None)
                .await;
            tokio::time::sleep(tokio::time::Duration::from_millis(1600)).await;
        }
    }

    ctx.state_manager.set_state(AssistantState::Idle, None).await;
}
