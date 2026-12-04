use super::context::AppContext;
use std::collections::VecDeque;
use std::io::{self, Write};
use std::time::Instant;
use voice_ai::audio::{
    detect_wake_word, extract_active_speech_from_frames, extract_voiced_speech_i16,
    AudioRecorder, SileroVad, UnifiedWakeWordEngine, VerifyOutcome,
};
use voice_ai::core::nlu::fast_path_nlu;
use voice_ai::core::nlu::router::is_sensitive_voice_command;
use voice_ai::core::state::AssistantState;
use voice_ai::speech::{play_chime, ChimeType, SentenceStreamSplitter};

/// Bật chế độ trò chuyện liên tục sau khi trợ lý trả lời xong (mặc định bật; tắt qua `AI_ASSISTANT_CONTINUOUS_CHAT=0`).
pub fn is_continuous_chat_enabled() -> bool {
    std::env::var("AI_ASSISTANT_CONTINUOUS_CHAT")
        .map(|v| v != "0" && !v.eq_ignore_ascii_case("false"))
        .unwrap_or(true)
}

/// Bật ngắt lời bằng giọng nói chủ nhân ngay khi loa TTS đang phát (mặc định bật; tắt qua `AI_ASSISTANT_BARGE_IN=0`).
pub fn is_barge_in_enabled() -> bool {
    std::env::var("AI_ASSISTANT_BARGE_IN")
        .map(|v| v != "0" && !v.eq_ignore_ascii_case("false"))
        .unwrap_or(true)
}

fn followup_wait_secs() -> f32 {
    std::env::var("AI_ASSISTANT_FOLLOWUP_SECS")
        .ok()
        .and_then(|v| v.parse::<f32>().ok())
        .map(|s| s.clamp(2.0, 15.0))
        .unwrap_or(5.5)
}

fn max_continuous_turns() -> usize {
    std::env::var("AI_ASSISTANT_CONTINUOUS_MAX_TURNS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .map(|n| n.clamp(1, 30))
        .unwrap_or(8)
}

pub fn should_end_session_after_command(query: &str) -> bool {
    let t = query.to_lowercase();
    voice_ai::tools::system::has_pending_sleep()
        || voice_ai::audio::has_pending_voice_enrollment()
        || t.contains("khóa màn hình")
        || t.contains("khoá màn hình")
        || t.contains("lock screen")
}

/// Giải phóng Audio Focus và thực thi khóa màn hình + sleep nếu lượt nói vừa rồi có yêu cầu.
pub async fn finalize_audio_and_power(
    ctx: &AppContext,
    focus_guard: voice_ai::tools::system::AssistantAudioFocusGuard,
) {
    let interrupted = ctx.state_manager.is_interrupted()
        || ctx.state_manager.has_manual_trigger()
        || ctx.state_manager.has_enroll_trigger();
    if voice_ai::tools::system::take_pending_sleep(interrupted) {
        // Giữ media ở trạng thái tạm dừng khi máy đi ngủ thay vì tự bật lại nhạc
        voice_ai::tools::system::media_pause();
        drop(focus_guard);
        tokio::time::sleep(tokio::time::Duration::from_millis(220)).await;
        let started_at = Instant::now();
        let _ = tokio::task::spawn_blocking(voice_ai::tools::system::lock_and_sleep_now).await;
        // Khi máy vừa tỉnh dậy từ suspend, khởi tạo lại luồng cpal & ép mức gain micro sạch
        if started_at.elapsed() >= std::time::Duration::from_secs(2) {
            ctx.recorder.reinit_stream();
            std::thread::spawn(crate::platform::ensure_mic_levels);
        }
    } else {
        drop(focus_guard);
    }
}

pub fn is_exit_phrase(text: &str) -> bool {
    let mut t = text
        .to_lowercase()
        .trim()
        .trim_end_matches(['.', '!', '?', ','])
        .trim()
        .to_string();
    if t.is_empty() {
        return false;
    }

    for suffix in [" nhé", " nha", " ạ", " đi", " nhé bạn"] {
        if let Some(stripped) = t.strip_suffix(suffix) {
            t = stripped.trim().to_string();
        }
    }

    let contains_exits = [
        "tạm biệt",
        "dừng cuộc trò chuyện",
        "dừng trò chuyện",
        "tắt trợ lý",
        "đóng trợ lý",
        "thôi im",
        "hẹn gặp lại",
        "không cần nữa",
        "thôi đủ rồi",
        "ngừng nghe",
    ];
    if contains_exits.iter().any(|&e| t.contains(e)) {
        return true;
    }

    let edge_exits = ["kết thúc", "dừng lại", "im lặng"];
    if edge_exits
        .iter()
        .any(|&e| t == e || t.starts_with(e) || t.ends_with(e))
    {
        return true;
    }

    // Các câu kết thúc lịch sự ngắn chỉ khớp nguyên câu để không nuốt nhầm lệnh kiểu "cảm ơn bạn mở youtube"
    let exact_closings = [
        "cảm ơn",
        "cảm ơn bạn",
        "cảm ơn trợ lý",
        "xong rồi",
        "thôi",
        "được rồi",
        "ok rồi",
        "thế thôi",
        "bye",
        "bye bye",
    ];
    exact_closings.iter().any(|&c| t == c)
}

enum TurnListenOutcome {
    Command { text: String, voiced: Vec<f32> },
    VoiceRejected,
    SilentOrEmpty,
    Interrupted,
    Error,
}

async fn finish_idle_if_needed(ctx: &AppContext, update_ui: bool) {
    if update_ui
        && !ctx.state_manager.has_manual_trigger()
        && !ctx.state_manager.has_enroll_trigger()
        && !ctx.tts.is_speaking()
        && ctx.state_manager.get_state_sync() != AssistantState::Enrolling
    {
        ctx.state_manager.set_state(AssistantState::Idle, None).await;
    }
}

pub fn poll_barge_in_step(
    ctx: &AppContext,
    wake_ring: &mut VecDeque<([f32; SileroVad::CHUNK_SAMPLES], f32)>,
    mut silero_vad: Option<&mut SileroVad>,
    wake_engine: Option<&mut UnifiedWakeWordEngine>,
    was_busy: &mut bool,
) -> Option<(String, f32)> {
    if !is_barge_in_enabled() {
        return None;
    }
    let speaking = ctx.tts.is_speaking();
    let state = ctx.state_manager.get_state_sync();
    let active_busy = speaking || state == AssistantState::Thinking;
    if !active_busy {
        if *was_busy {
            *was_busy = false;
            wake_ring.clear();
            if let Some(eng) = wake_engine {
                eng.reset();
            }
            if let Some(v) = silero_vad {
                v.reset();
            }
        }
        return None;
    }

    if !*was_busy {
        *was_busy = true;
        wake_ring.clear();
        if let Some(v) = silero_vad.as_deref_mut() {
            v.reset();
        }
        ctx.recorder.flush();
    }

    let engine = wake_engine?;
    if !ctx.owner_voice.lock().unwrap().is_enrolled_active() {
        return None;
    }

    let mut frame_512 = [0.0f32; SileroVad::CHUNK_SAMPLES];
    while ctx.recorder.try_read_frame_f32(&mut frame_512) {
        let vad_prob = silero_vad
            .as_deref_mut()
            .and_then(|v| v.process_chunk(&frame_512).ok())
            .unwrap_or(1.0);
        if wake_ring.len() >= 60 {
            wake_ring.pop_front();
        }
        wake_ring.push_back((frame_512, vad_prob));

        if let Ok(res) = engine.process_frame_512(&frame_512, vad_prob, speaking) {
            if let Some(hit) = res.detected {
                if hit.score < res.active_threshold + 0.02 {
                    engine.cancel_cooldown();
                    continue;
                }
                let clip = extract_active_speech_from_frames(wake_ring.make_contiguous());
                let outcome = ctx
                    .owner_voice
                    .lock()
                    .unwrap()
                    .verify_samples_f32(&clip, false, false);
                if let VerifyOutcome::Accepted { score, .. } = outcome {
                    println!(
                        "🎙️ [Barge-In]: Chủ nhân ngắt lời ({}: {}, wake={:.2}, voice={:.3})!",
                        hit.backend,
                        hit.wake_word.name(),
                        hit.score,
                        score
                    );
                    wake_ring.clear();
                    return Some((
                        format!("Barge-In {}: {}", hit.backend, hit.wake_word.name()),
                        score,
                    ));
                }
                engine.cancel_cooldown();
                wake_ring.clear();
            }
        }
    }
    None
}

pub async fn wait_barge_in_cleanup(
    ctx: &AppContext,
    silero_vad: Option<&mut SileroVad>,
    wake_engine: Option<&mut UnifiedWakeWordEngine>,
) {
    for _ in 0..15 {
        if !ctx.tts.is_speaking() {
            break;
        }
        tokio::time::sleep(tokio::time::Duration::from_millis(10)).await;
    }
    ctx.state_manager.take_manual_trigger();
    ctx.state_manager.reset_interrupt();
    if let Some(eng) = wake_engine {
        eng.reset();
    }
    if let Some(v) = silero_vad {
        v.reset();
    }
    tokio::time::sleep(tokio::time::Duration::from_millis(60)).await;
    ctx.recorder.flush();
}

pub fn evaluate_mic_entrance_outcome(
    outcome: VerifyOutcome,
    stage1_score: Option<f32>,
    label: &str,
    allow_short_one_breath: bool,
) -> bool {
    match outcome {
        VerifyOutcome::Accepted {
            score, threshold, ..
        } => {
            println!(
                "🔐 [Owner Voice]: Khớp giọng '{}' (score={:.3} >= {:.3}).",
                label, score, threshold
            );
            true
        }
        VerifyOutcome::NotEnrolled => {
            println!(
                "🔒 [Owner Voice]: Chưa đăng ký giọng chủ nhân — khóa mở hội thoại '{}'.",
                label
            );
            false
        }
        VerifyOutcome::Rejected { score, threshold } => {
            println!(
                "🚫 [Owner Voice]: Từ chối '{}' — không khớp giọng chủ nhân (score={:.3} < {:.3}).",
                label, score, threshold
            );
            false
        }
        VerifyOutcome::AudioError(err) => {
            if allow_short_one_breath && stage1_score.is_some() {
                println!(
                    "ℹ️ [Owner Voice]: One-Breath đuôi ngắn ({}), tiếp tục theo 'Alexa' vừa xác thực.",
                    err
                );
                true
            } else {
                println!(
                    "🚫 [Owner Voice]: Chưa đủ dữ liệu giọng rõ để xác minh '{}' ({}).",
                    label, err
                );
                false
            }
        }
    }
}

/// Kiểm tra giọng nói tại cửa vào micro trước khi chạy STT hoặc mở hội thoại AI (fail-closed).
pub fn verify_mic_entrance_speech(
    ctx: &AppContext,
    voiced_samples: &[f32],
    stage1_score: Option<f32>,
    label: &str,
    allow_short_one_breath: bool,
) -> bool {
    let outcome = {
        let mut mgr = ctx.owner_voice.lock().unwrap();
        mgr.verify_voiced_f32_with_mode(
            voiced_samples,
            true,
            stage1_score,
            allow_short_one_breath,
        )
    };
    evaluate_mic_entrance_outcome(outcome, stage1_score, label, allow_short_one_breath)
}

async fn notify_voice_mismatch_and_close(ctx: &AppContext, update_ui: bool) {
    if update_ui {
        ctx.state_manager
            .set_state_full(
                AssistantState::Speaking,
                Some("Giọng không khớp".to_string()),
                None,
            )
            .await;
        tokio::time::sleep(tokio::time::Duration::from_millis(1050)).await;
    }
    finish_idle_if_needed(ctx, update_ui).await;
}

async fn speak_ui_line(ctx: &AppContext, text: &str, update_ui: bool) {
    println!("🤖 Trợ lý: {}", text);
    if update_ui {
        ctx.state_manager
            .set_state_full(AssistantState::Speaking, Some(text.to_string()), None)
            .await;
    }
    if ctx.tts.is_available() && !text.is_empty() {
        let tts_bg = ctx.tts.clone();
        let line_bg = text.to_string();
        let mgr_bg = if update_ui {
            Some(ctx.state_manager.clone())
        } else {
            None
        };
        let _ = tokio::task::spawn_blocking(move || tts_bg.speak(&line_bg, mgr_bg.as_ref())).await;
    }
}

async fn listen_and_transcribe_turn(
    ctx: &AppContext,
    source_label: &str,
    mut silero_vad: Option<&mut SileroVad>,
    allow_one_breath: bool,
    wait_secs: f32,
    is_followup_turn: bool,
    stage1_score: Option<f32>,
    quiet_relisten: bool,
) -> TurnListenOutcome {
    if is_followup_turn && !quiet_relisten {
        // Chờ ngắn để dư âm loa từ câu trả lời trước tắt hẳn rồi mới mở lại micro
        tokio::time::sleep(tokio::time::Duration::from_millis(280)).await;
        if ctx.state_manager.is_interrupted() {
            return TurnListenOutcome::Interrupted;
        }
        if let Some(vad) = silero_vad.as_deref_mut() {
            vad.reset();
        }
        ctx.recorder.flush();
    }

    let mut one_breath_seed: Vec<Vec<f32>> = Vec::new();
    let mut is_one_breath = false;

    // 1. Dò nhanh One-Breath mặc định ở lượt đầu sau Wake Word (tắt qua `AI_ASSISTANT_ONE_BREATH=0`)
    let one_breath_enabled = allow_one_breath
        && !is_followup_turn
        && std::env::var("AI_ASSISTANT_ONE_BREATH")
            .map(|v| v != "0" && !v.eq_ignore_ascii_case("false"))
            .unwrap_or(true);
    if one_breath_enabled {
        if let Some(vad) = silero_vad.as_deref_mut() {
            const PROBE_FRAMES: usize = 10; // 10 x 32ms = 320ms
            let mut voice_after_tail = 0u32;

            for i in 0..PROBE_FRAMES {
                if ctx.state_manager.is_interrupted() {
                    return TurnListenOutcome::Interrupted;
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
    } else if !quiet_relisten {
        let label = if is_followup_turn && voice_ai::tools::files::has_pending_delete() {
            "Chờ duyệt xóa (nói 'Duyệt xóa' / 'Hủy xóa')..."
        } else if is_followup_turn && voice_ai::core::state::is_always_listen_followup() {
            "Đang nghe liên tục (nói 'tạm biệt' để dừng)..."
        } else if is_followup_turn {
            "Đang nghe tiếp (nói để hỏi tiếp)..."
        } else {
            "Đang lắng nghe..."
        };
        if is_followup_turn {
            println!("\n💬 [{}]: Đang chờ câu hỏi tiếp theo...", source_label);
        } else {
            println!("\n🔔 [{}] Đang lắng nghe câu lệnh tiếp theo...", source_label);
        }
        ctx.state_manager
            .set_state_full(AssistantState::Listening, Some(label.to_string()), None)
            .await;

        play_chime(ChimeType::Wake);
        // Chime dài ~200ms: ở lượt tiếp nối chờ xả sạch tiếng chime trước khi mở VAD
        let chime_flush_ms = if is_followup_turn { 220 } else { 80 };
        tokio::time::sleep(tokio::time::Duration::from_millis(chime_flush_ms)).await;
        ctx.recorder.flush();
    }

    if ctx.state_manager.is_interrupted() {
        return TurnListenOutcome::Interrupted;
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
                .record_command_with_silero(vad, wait_secs, 12.0, Some(&ctx.state_manager))
                .map_err(|e| e.to_string())
        }
    } else {
        ctx.recorder
            .record(wait_secs.min(8.0), Some(&ctx.state_manager))
            .map_err(|e| e.to_string())
    };

    match followup_res {
        Ok(followup_samples) => {
            if ctx.state_manager.is_interrupted() {
                return TurnListenOutcome::Interrupted;
            }
            if followup_samples.len() < 3200 {
                if is_followup_turn {
                    println!("💬 [Hội thoại]: Không có câu hỏi tiếp theo, kết thúc phiên trò chuyện.");
                } else {
                    println!("⚠️ [VAD]: Không phát hiện giọng nói người dùng (đoạn âm thanh quá ngắn hoặc im lặng).");
                }
                return TurnListenOutcome::SilentOrEmpty;
            }

            let voiced = extract_voiced_speech_i16(&followup_samples, silero_vad.as_deref_mut());
            if !verify_mic_entrance_speech(
                ctx,
                &voiced,
                stage1_score,
                source_label,
                is_one_breath,
            ) {
                return TurnListenOutcome::VoiceRejected;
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

            match ctx
                .whisper
                .transcribe_samples(&followup_samples)
                .map_err(|e| e.to_string())
            {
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
                        TurnListenOutcome::Command { text: q, voiced }
                    } else {
                        println!(
                            "⚠️ [Whisper STT ({:.2?})]: Không nhận diện được chữ nào (kết quả rỗng hoặc lọc nhiễu).",
                            stt_start.elapsed()
                        );
                        if !is_followup_turn {
                            play_chime(ChimeType::Error);
                        }
                        TurnListenOutcome::SilentOrEmpty
                    }
                }
                Err(e) => {
                    eprintln!("❌ [Whisper STT]: Lỗi nhận diện giọng nói: {}", e);
                    if !is_followup_turn {
                        play_chime(ChimeType::Error);
                    }
                    TurnListenOutcome::Error
                }
            }
        }
        Err(err) => {
            eprintln!("❌ Lỗi thu âm tiếp nối: {}", err);
            TurnListenOutcome::Error
        }
    }
}

enum CommandBargeOutcome {
    Completed(bool),
    BargedIn { label: String, stage1_score: f32 },
}

async fn run_command_with_bargein(
    ctx: &AppContext,
    query: &str,
    update_ui: bool,
    return_to_idle: bool,
    mut silero_vad: Option<&mut SileroVad>,
    mut wake_engine: Option<&mut UnifiedWakeWordEngine>,
) -> CommandBargeOutcome {
    let mut wake_ring = VecDeque::with_capacity(64);
    let mut was_speaking = false;
    let mut cmd_fut = std::pin::pin!(execute_voice_command_session(
        ctx,
        query,
        update_ui,
        return_to_idle
    ));

    loop {
        tokio::select! {
            biased;
            completed = &mut cmd_fut => {
                return CommandBargeOutcome::Completed(completed);
            }
            _ = tokio::time::sleep(tokio::time::Duration::from_millis(12)) => {
                if let Some((label, s1)) = poll_barge_in_step(
                    ctx,
                    &mut wake_ring,
                    silero_vad.as_deref_mut(),
                    wake_engine.as_deref_mut(),
                    &mut was_speaking,
                ) {
                    ctx.state_manager.trigger_listen();
                    let _ = tokio::time::timeout(
                        tokio::time::Duration::from_millis(160),
                        &mut cmd_fut,
                    )
                    .await;
                    wait_barge_in_cleanup(
                        ctx,
                        silero_vad.as_deref_mut(),
                        wake_engine.as_deref_mut(),
                    )
                    .await;
                    return CommandBargeOutcome::BargedIn {
                        label,
                        stage1_score: s1,
                    };
                }
            }
        }
    }
}

pub async fn run_followup_session(
    ctx: &AppContext,
    silero_vad: Option<&mut SileroVad>,
    stage1_score: Option<f32>,
) {
    let _ = run_followup_session_with_bargein(ctx, silero_vad, None, stage1_score).await;
}

async fn run_followup_session_with_bargein(
    ctx: &AppContext,
    mut silero_vad: Option<&mut SileroVad>,
    mut wake_engine: Option<&mut UnifiedWakeWordEngine>,
    stage1_score: Option<f32>,
) -> Option<(String, f32)> {
    if !is_continuous_chat_enabled() {
        finish_idle_if_needed(ctx, true).await;
        return None;
    }

    let wait_secs = followup_wait_secs();
    let max_turns = max_continuous_turns();
    let mut turn: usize = 0;
    let mut quiet_relisten = false;
    let mut consecutive_rejects: u8 = 0;

    loop {
        if ctx.state_manager.is_interrupted()
            || ctx.state_manager.has_manual_trigger()
            || ctx.state_manager.has_enroll_trigger()
            || voice_ai::core::state::take_open_settings_request()
        {
            break;
        }
        let keep_forever = voice_ai::core::state::is_always_listen_followup();
        turn += 1;
        if !keep_forever && turn > max_turns {
            break;
        }

        let turn_wait = if voice_ai::tools::files::has_pending_delete() {
            wait_secs.max(15.0)
        } else {
            wait_secs
        };
        let label = format!("Hội thoại #{}", turn);
        match listen_and_transcribe_turn(
            ctx,
            &label,
            silero_vad.as_deref_mut(),
            false,
            turn_wait,
            true,
            stage1_score,
            quiet_relisten,
        )
        .await
        {
            TurnListenOutcome::Command { text: q, .. } => {
                quiet_relisten = false;
                consecutive_rejects = 0;
                if is_exit_phrase(&q) {
                    speak_ui_line(ctx, "Dạ vâng, khi nào cần bạn cứ gọi tôi nhé.", true).await;
                    break;
                }

                match run_command_with_bargein(
                    ctx,
                    &q,
                    true,
                    false,
                    silero_vad.as_deref_mut(),
                    wake_engine.as_deref_mut(),
                )
                .await
                {
                    CommandBargeOutcome::Completed(should_continue) => {
                        if !should_continue || should_end_session_after_command(&q) {
                            break;
                        }
                    }
                    CommandBargeOutcome::BargedIn {
                        label: barge_label,
                        stage1_score: barge_s1,
                    } => {
                        return Some((barge_label, barge_s1));
                    }
                }
            }
            TurnListenOutcome::VoiceRejected => {
                consecutive_rejects = consecutive_rejects.saturating_add(1);
                if keep_forever && consecutive_rejects < 3 {
                    play_chime(ChimeType::Error);
                    quiet_relisten = true;
                    continue;
                }
                notify_voice_mismatch_and_close(ctx, true).await;
                return None;
            }
            TurnListenOutcome::SilentOrEmpty => {
                if keep_forever && !voice_ai::tools::files::has_pending_delete() {
                    quiet_relisten = true;
                    continue;
                }
                break;
            }
            TurnListenOutcome::Interrupted | TurnListenOutcome::Error => break,
        }
    }

    finish_idle_if_needed(ctx, true).await;
    None
}

pub async fn capture_and_handle_followup(
    ctx: &AppContext,
    source_label: &str,
    silero_vad: Option<&mut SileroVad>,
    allow_one_breath: bool,
) {
    capture_and_handle_followup_with_bargein(
        ctx,
        source_label,
        silero_vad,
        None,
        allow_one_breath,
        None,
    )
    .await;
}

pub async fn capture_and_handle_followup_with_bargein(
    ctx: &AppContext,
    source_label: &str,
    mut silero_vad: Option<&mut SileroVad>,
    mut wake_engine: Option<&mut UnifiedWakeWordEngine>,
    allow_one_breath: bool,
    stage1_score: Option<f32>,
) {
    let audio_focus = voice_ai::tools::system::AssistantAudioFocusGuard::acquire(true);
    let mut cur_label = source_label.to_string();
    let mut cur_allow_one_breath = allow_one_breath;
    let mut cur_stage1 = stage1_score;

    loop {
        match listen_and_transcribe_turn(
            ctx,
            &cur_label,
            silero_vad.as_deref_mut(),
            cur_allow_one_breath,
            6.0,
            false,
            cur_stage1,
            false,
        )
        .await
        {
            TurnListenOutcome::Command { text: q, voiced } => {
                if is_exit_phrase(&q) {
                    speak_ui_line(ctx, "Dạ vâng, khi nào cần bạn cứ gọi tôi nhé.", true).await;
                    finish_idle_if_needed(ctx, true).await;
                    break;
                }

                let keep_alive =
                    is_continuous_chat_enabled() && !should_end_session_after_command(&q);
                match run_command_with_bargein(
                    ctx,
                    &q,
                    true,
                    !keep_alive,
                    silero_vad.as_deref_mut(),
                    wake_engine.as_deref_mut(),
                )
                .await
                {
                    CommandBargeOutcome::BargedIn {
                        label: barge_label,
                        stage1_score: barge_s1,
                    } => {
                        cur_label = barge_label;
                        cur_allow_one_breath = true;
                        cur_stage1 = Some(barge_s1);
                        continue;
                    }
                    CommandBargeOutcome::Completed(should_continue) => {
                        if should_continue && !is_sensitive_voice_command(&q) {
                            if let Some(s1) = cur_stage1 {
                                ctx.owner_voice
                                    .lock()
                                    .unwrap()
                                    .learn_owner_speech_f32(&voiced, s1);
                            }
                        }
                        if keep_alive && should_continue && !should_end_session_after_command(&q) {
                            if let Some((barge_label, barge_s1)) = run_followup_session_with_bargein(
                                ctx,
                                silero_vad.as_deref_mut(),
                                wake_engine.as_deref_mut(),
                                cur_stage1,
                            )
                            .await
                            {
                                cur_label = barge_label;
                                cur_allow_one_breath = true;
                                cur_stage1 = Some(barge_s1);
                                continue;
                            }
                        } else {
                            finish_idle_if_needed(ctx, true).await;
                        }
                        break;
                    }
                }
            }
            TurnListenOutcome::VoiceRejected => {
                notify_voice_mismatch_and_close(ctx, true).await;
                break;
            }
            TurnListenOutcome::SilentOrEmpty
            | TurnListenOutcome::Interrupted
            | TurnListenOutcome::Error => {
                finish_idle_if_needed(ctx, true).await;
                break;
            }
        }
    }
    finalize_audio_and_power(ctx, audio_focus).await;
}

pub async fn execute_voice_command(ctx: &AppContext, query: &str, update_ui: bool) {
    let _ = execute_voice_command_session(ctx, query, update_ui, true).await;
}

pub async fn execute_voice_command_session(
    ctx: &AppContext,
    query: &str,
    update_ui: bool,
    return_to_idle: bool,
) -> bool {

    let _ = voice_ai::tools::files::advance_user_turn();
    let start_nlu = Instant::now();
    let q_owned = query.to_string();
    let app_bg = ctx.app_index.clone();
    let (handled, reply) =
        tokio::task::spawn_blocking(move || fast_path_nlu(&q_owned, &app_bg, false))
            .await
            .unwrap_or((false, String::new()));
    let nlu_time = start_nlu.elapsed();

    let enrolled_now = ctx.owner_voice.lock().unwrap().is_enrolled_active();
    ctx.state_manager.set_owner_enrolled(enrolled_now);

    if handled {
        println!(
            "🤖 Trợ lý ({:.2} µs): {}",
            nlu_time.as_secs_f64() * 1_000_000.0,
            reply
        );
        if !reply.is_empty() {
            let mut hist = ctx.history.lock().unwrap();
            hist.push_turn(query, &reply);
        }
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

        if return_to_idle {
            finish_idle_if_needed(ctx, update_ui).await;
        }
        !(update_ui && ctx.state_manager.is_interrupted())
    } else {
        execute_llm_query_with_idle(ctx, query, false, update_ui, true, return_to_idle).await
    }
}

pub async fn execute_llm_query(
    ctx: &AppContext,
    prompt: &str,
    force_deep: bool,
    update_ui: bool,
    speak: bool,
) {
    let _ = voice_ai::tools::files::advance_user_turn();
    let _ = execute_llm_query_with_idle(ctx, prompt, force_deep, update_ui, speak, true).await;
}

async fn execute_llm_query_with_idle(
    ctx: &AppContext,
    prompt: &str,
    force_deep: bool,
    update_ui: bool,
    speak: bool,
    return_to_idle: bool,
) -> bool {
    let start_gen = ctx.state_manager.current_generation();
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
        if update_ui {
            ctx.state_manager
                .set_state_full(
                    AssistantState::Thinking,
                    Some("Đang suy nghĩ...".to_string()),
                    Some(prompt.to_string()),
                )
                .await;
        }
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

    let sys_prompt = {
        let now_clock = chrono::Local::now().format("%H:%M").to_string();
        let mem_ctx = voice_ai::core::memory::MemoryManager::global().format_system_context();
        let timer_ctx = voice_ai::core::nlu::router::TIMER_MANAGER.active_system_context();
        format!(
            "{}\n[Ngữ cảnh thời gian thực]: Bây giờ là {}.{}{}",
            voice_ai::ai::ollama::load_effective_system_prompt(),
            now_clock,
            timer_ctx,
            mem_ctx
        )
    };
    let mut messages = {
        let mut hist = ctx.history.lock().unwrap();
        hist.build_messages(&sys_prompt, &effective_prompt)
    };
    let tools = voice_ai::ai::contextual_tool_definitions(
        prompt,
        voice_ai::tools::files::has_pending_delete(),
    );
    let low_prompt = prompt.to_lowercase();
    let might_need_local_tool = [
        "mở ", "bật ", "tắt ", "đóng ", "âm lượng", "độ sáng", "wifi", "bluetooth",
        "hẹn giờ", "báo thức", "pin", "ram", "cpu", "ổ cứng", "đĩa cứng", "cấu hình", "uptime", "bật máy", "chụp màn hình", "khóa màn hình", "khóa máy",
        "tắt máy", "ngủ", "sleep", "suspend", "lock", "ghi chú", "nhớ",
        "file", "tệp", "tập tin", "thư mục", "tài liệu", "tìm ", "đọc ", "tạo ", "sửa ",
        "đổi tên", "xóa ", "duyệt", "hủy", "giọng", "tốc độ đọc", "tốc độ nói",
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
            let mut last_sent = String::new();
            while let Some(mut text_snap) = ui_rx.recv().await {
                while let Ok(newer) = ui_rx.try_recv() {
                    text_snap = newer;
                }
                if mgr_ui.is_interrupted() {
                    break;
                }
                if text_snap == last_sent {
                    continue;
                }
                last_sent = text_snap.clone();
                mgr_ui
                    .set_state_full(AssistantState::Speaking, Some(text_snap), Some(q_ui.clone()))
                    .await;
                tokio::time::sleep(tokio::time::Duration::from_millis(55)).await;
            }
        }))
    } else {
        None
    };

    let mut splitter = SentenceStreamSplitter::new();
    let mut visible_acc = String::new();
    let mut raw_reply_acc = String::new();
    let mut stream_res: Result<(), String> = Ok(());
    let mut last_ui_push = Instant::now() - std::time::Duration::from_millis(120);
    let mut last_ui_len: usize = 0;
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
        let mut round_options = options.clone();
        if round == 0 && allow_tools_this_round && !force_deep {
            round_options.temperature = Some(0.1);
        }

        let turn_res = llm_client
            .chat_turn_with_tools(
                Some(&target_model),
                &messages,
                Some(round_options),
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
                    let sentence_finished = !ready_sentences.is_empty();
                    for sent in ready_sentences {
                        if !visible_acc.is_empty() {
                            visible_acc.push(' ');
                        }
                        visible_acc.push_str(&sent);

                        if let Some(ref tx) = tts_tx_opt {
                            let _ = tx.send(sent);
                        }
                    }

                    if update_ui {
                        let pending = splitter.pending_visible().trim_start();
                        let total_len = visible_acc.len() + pending.len();
                        if total_len > 0
                            && (sentence_finished
                                || (total_len != last_ui_len
                                    && last_ui_push.elapsed().as_millis() >= 65))
                        {
                            let mut snap = visible_acc.clone();
                            if !pending.is_empty() {
                                if !snap.is_empty() {
                                    snap.push(' ');
                                }
                                snap.push_str(pending);
                            }
                            last_ui_len = total_len;
                            last_ui_push = Instant::now();
                            let _ = ui_tx.send(snap);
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
                return false;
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

            let interrupted = (update_ui && ctx.state_manager.is_interrupted())
                || ctx.state_manager.current_generation() != start_gen;
            if (return_to_idle || interrupted)
                && ctx.state_manager.current_generation() == start_gen
            {
                finish_idle_if_needed(ctx, update_ui).await;
            }
            !interrupted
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
            if ctx.state_manager.current_generation() == start_gen {
                finish_idle_if_needed(ctx, update_ui).await;
            }
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_exit_phrase_detection() {
        assert!(is_exit_phrase("Tạm biệt."));
        assert!(is_exit_phrase("Thôi dừng cuộc trò chuyện nhé"));
        assert!(is_exit_phrase("Cảm ơn nhé!"));
        assert!(is_exit_phrase("xong rồi"));
        assert!(!is_exit_phrase("Cảm ơn bạn mở YouTube giúp tôi"));
        assert!(!is_exit_phrase("Thời tiết Hà Nội hôm nay"));
    }

    #[test]
    fn test_should_end_session_after_lock_command() {
        voice_ai::tools::system::cancel_pending_sleep();
        assert!(should_end_session_after_command("khóa màn hình đi"));
        assert!(should_end_session_after_command("Lock screen"));
        assert!(!should_end_session_after_command("Kiểm tra pin hiện tại"));

        voice_ai::tools::system::request_lock_and_sleep();
        assert!(should_end_session_after_command("tắt máy đi"));
        assert!(should_end_session_after_command("khuya rồi cho máy nghỉ"));
        voice_ai::tools::system::cancel_pending_sleep();
    }

    #[test]
    fn test_mic_entrance_fail_closed_gatekeeper() {
        // Chưa đăng ký giọng -> luôn từ chối kể cả One-Breath hay kích hoạt tay
        assert!(!evaluate_mic_entrance_outcome(
            VerifyOutcome::NotEnrolled,
            Some(0.75),
            "Wake",
            true
        ));
        assert!(!evaluate_mic_entrance_outcome(
            VerifyOutcome::NotEnrolled,
            None,
            "Manual Trigger",
            false
        ));

        // Sai giọng -> luôn từ chối
        assert!(!evaluate_mic_entrance_outcome(
            VerifyOutcome::Rejected {
                score: 0.21,
                threshold: 0.46
            },
            Some(0.75),
            "Followup",
            true
        ));

        // Đuôi quá ngắn chỉ được bỏ qua riêng khi nối liền 1 hơi ngay sau 'Alexa' đã xác thực
        assert!(!evaluate_mic_entrance_outcome(
            VerifyOutcome::AudioError("too short".into()),
            None,
            "Manual Trigger",
            false
        ));
        assert!(evaluate_mic_entrance_outcome(
            VerifyOutcome::AudioError("too short".into()),
            Some(0.70),
            "One-Breath",
            true
        ));

        // Đúng giọng -> cho phép vào AI
        assert!(evaluate_mic_entrance_outcome(
            VerifyOutcome::Accepted {
                score: 0.65,
                threshold: 0.46,
                adapted: false
            },
            None,
            "Manual Trigger",
            false
        ));
    }
}
