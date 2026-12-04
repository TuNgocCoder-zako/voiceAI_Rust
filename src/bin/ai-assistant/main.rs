mod context;
mod daemon;
mod diagnostics;
mod pipeline;
mod platform;

use clap::Parser;
use context::{AppContext, Args, CliCommand};
use std::io::{self, BufRead, Write};
use std::sync::Arc;
use std::time::Instant;
use voice_ai::audio::{
    extract_voiced_speech_i16, load_wav_16k_f32, owner_profile_status_summary,
    reset_saved_owner_profile, OwnerVoiceManager, SileroVad, UnifiedWakeWordEngine,
    VerifyOutcome, WhisperEngine,
};
use voice_ai::config::Config;
use voice_ai::core::nlu::fast_path_nlu;
use voice_ai::core::nlu::router::TIMER_MANAGER;
use voice_ai::ipc::client::{send_ipc_command, send_ipc_command_with_options};
use voice_ai::speech::{play_chime, ChimeType, PiperTts};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = Args::parse();
    match args.command.take() {
        Some(CliCommand::Enroll) => args.enroll = true,
        Some(CliCommand::VoiceStatus) => args.voice_status = true,
        Some(CliCommand::ResetVoice) => args.reset_voice_profile = true,
        Some(CliCommand::Status) => args.status = true,
        None => {}
    }
    let config = Config::default();

    // 1. Nhóm lệnh điều khiển IPC nhanh (không cần nạp AppIndex / Whisper)
    if args.status {
        match send_ipc_command(&config.socket_path, "status", None).await {
            Ok(resp) => println!(
                "✅ Trợ lý AI đang chạy nền! Trạng thái: {:?}",
                resp.state.unwrap_or_default()
            ),
            Err(e) => println!("⚠️ Không kết nối được tới trợ lý đang chạy nền: {}", e),
        }
        return Ok(());
    }
    if args.trigger {
        match send_ipc_command(&config.socket_path, "trigger", None).await {
            Ok(resp) => println!("Tín hiệu kích hoạt đã gửi: {:?}", resp.message),
            Err(e) => eprintln!("Lỗi gửi trigger: {}", e),
        }
        return Ok(());
    }
    if args.stop {
        match send_ipc_command(&config.socket_path, "stop", None).await {
            Ok(resp) => println!("Tín hiệu dừng đã gửi: {:?}", resp.message),
            Err(e) => eprintln!("Lỗi gửi stop: {}", e),
        }
        return Ok(());
    }
    if args.relisten {
        match send_ipc_command(&config.socket_path, "relisten", None).await {
            Ok(resp) => println!("Tín hiệu relisten đã gửi: {:?}", resp.message),
            Err(e) => eprintln!("Lỗi gửi relisten: {}", e),
        }
        return Ok(());
    }
    if args.chat {
        match send_ipc_command(&config.socket_path, "chat", None).await {
            Ok(resp) => println!("💬 Đã gửi lệnh mở Chat Mode: {:?}", resp.message),
            Err(e) => eprintln!("⚠️ Lỗi gửi chat: {}", e),
        }
        tokio::time::sleep(tokio::time::Duration::from_millis(150)).await;
        platform::focus_overlay_window();
        return Ok(());
    }
    if args.focus {
        platform::focus_overlay_window();
        return Ok(());
    }
    if args.settings {
        if let Ok(resp) = send_ipc_command(&config.socket_path, "settings", None).await {
            println!("⚙️ {}", resp.message.unwrap_or_else(|| "Đã mở Cài đặt Overlay.".to_string()));
        } else {
            eprintln!("⚠️ Trợ lý chưa chạy nền. Hãy chạy 'systemctl --user start voice-ai' trước.");
        }
        return Ok(());
    }
    if args.onboarding {
        if let Ok(resp) = send_ipc_command(&config.socket_path, "onboarding", None).await {
            println!("✨ {}", resp.message.unwrap_or_else(|| "Đã mở Thiết lập lần đầu.".to_string()));
        } else {
            eprintln!("⚠️ Trợ lý chưa chạy nền. Hãy chạy 'systemctl --user start voice-ai' trước.");
        }
        return Ok(());
    }
    if args.complete_onboarding {
        voice_ai::core::state::set_onboarding_completed(true);
        let _ = send_ipc_command(&config.socket_path, "complete_onboarding", None).await;
        return Ok(());
    }
    if let Some(voice_q) = args.set_voice {
        if config.socket_path.exists() {
            if let Ok(resp) = send_ipc_command(&config.socket_path, "set_voice", Some(voice_q.clone())).await {
                if let Some(msg) = resp.message {
                    println!("🗣️ {}", msg);
                    return Ok(());
                }
            }
        }
        match voice_ai::speech::set_voice_by_query(&voice_q) {
            Ok(msg) => println!("🗣️ {}", msg),
            Err(e) => eprintln!("❌ {}", e),
        }
        return Ok(());
    }
    if let Some(speed) = args.set_speed {
        if config.socket_path.exists() {
            if let Ok(resp) =
                send_ipc_command(&config.socket_path, "set_speed", Some(format!("{:.2}", speed))).await
            {
                if let Some(msg) = resp.message {
                    println!("⏱️ {}", msg);
                    return Ok(());
                }
            }
        }
        println!("⏱️ {}", voice_ai::speech::set_voice_speed(speed));
        return Ok(());
    }
    if let Some(sp) = args.set_system_prompt {
        if config.socket_path.exists() {
            if let Ok(resp) =
                send_ipc_command(&config.socket_path, "set_system_prompt", Some(sp.clone())).await
            {
                if let Some(msg) = resp.message {
                    println!("📝 {}", msg);
                    return Ok(());
                }
            }
        }
        match voice_ai::ai::ollama::save_custom_system_prompt(&sp) {
            Ok(msg) => println!("📝 {}", msg),
            Err(e) => eprintln!("❌ {}", e),
        }
        return Ok(());
    }
    if args.reset_system_prompt {
        if config.socket_path.exists() {
            if let Ok(resp) =
                send_ipc_command(&config.socket_path, "reset_system_prompt", None).await
            {
                if let Some(msg) = resp.message {
                    println!("↺ {}", msg);
                    return Ok(());
                }
            }
        }
        match voice_ai::ai::ollama::reset_custom_system_prompt() {
            Ok(msg) => println!("↺ {}", msg),
            Err(e) => eprintln!("❌ {}", e),
        }
        return Ok(());
    }
    if let Some(al) = args.always_listen {
        if config.socket_path.exists() {
            if let Ok(resp) =
                send_ipc_command(&config.socket_path, "always_listen", Some(al.clone())).await
            {
                if let Some(msg) = resp.message {
                    println!("🎙️ {}", msg);
                    return Ok(());
                }
            }
        }
        let req = al.trim();
        if !req.eq_ignore_ascii_case("status") {
            let next = if req.eq_ignore_ascii_case("on") || req == "1" || req.eq_ignore_ascii_case("true") {
                true
            } else if req.eq_ignore_ascii_case("off") || req == "0" || req.eq_ignore_ascii_case("false") {
                false
            } else {
                !voice_ai::core::state::is_always_listen_followup()
            };
            voice_ai::core::state::set_always_listen_followup(next);
        }
        println!(
            "🎙️ Giữ mic nghe liên tục: {}",
            if voice_ai::core::state::is_always_listen_followup() { "ĐANG BẬT" } else { "ĐÃ TẮT" }
        );
        return Ok(());
    }
    if let Some(theme_arg) = args.theme {
        if config.socket_path.exists() {
            if let Ok(resp) =
                send_ipc_command(&config.socket_path, "theme", Some(theme_arg.clone())).await
            {
                if let Some(msg) = resp.message {
                    println!("🎨 {}", msg);
                    return Ok(());
                }
            }
        }
        let req = theme_arg.trim();
        if req.eq_ignore_ascii_case("status") || req.is_empty() {
            let mode = voice_ai::core::state::get_global_theme_mode();
            let eff = voice_ai::core::state::resolve_effective_theme(mode);
            println!("🎨 Giao diện hiện tại: {} (đang hiển thị: {})", mode.label_vi(), eff);
        } else if req.eq_ignore_ascii_case("toggle") || req.eq_ignore_ascii_case("next") {
            let (mode, eff) = voice_ai::core::state::cycle_global_theme_mode();
            println!("🎨 Đã chuyển giao diện sang chế độ {} ({}).", mode.label_vi(), eff);
        } else if let Some(mode) = voice_ai::core::state::ThemeMode::from_str_lossy(req) {
            let eff = voice_ai::core::state::set_global_theme_mode(mode);
            println!("🎨 Đã chuyển giao diện sang chế độ {} ({}).", mode.label_vi(), eff);
        } else {
            eprintln!("❌ Chế độ giao diện '{}' không hợp lệ (dùng: auto, light, dark, toggle, status).", req);
        }
        return Ok(());
    }
    if args.voice_status {
        if config.socket_path.exists() {
            if let Ok(resp) = send_ipc_command(&config.socket_path, "voice_status", None).await {
                if let Some(msg) = resp.message {
                    println!("🔐 {}", msg);
                    return Ok(());
                }
            }
        }
        println!("🔐 {}", owner_profile_status_summary());
        return Ok(());
    }
    if args.reset_voice_profile {
        if config.socket_path.exists() {
            if let Ok(resp) = send_ipc_command(&config.socket_path, "voice_reset", None).await {
                println!(
                    "🔓 {}",
                    resp.message.unwrap_or_else(|| "Đã đặt lại hồ sơ giọng nói.".to_string())
                );
                return Ok(());
            }
        }
        match reset_saved_owner_profile() {
            Ok(true) => println!("🔓 Đã xóa hồ sơ giọng nói chủ nhân."),
            Ok(false) => println!("🔓 Hiện chưa có hồ sơ giọng nói chủ nhân nào được lưu."),
            Err(e) => eprintln!("❌ Lỗi xóa hồ sơ giọng: {}", e),
        }
        return Ok(());
    }
    if let Some(wav_path) = args.verify_wav {
        let samples = load_wav_16k_f32(&wav_path)?;
        let mut mgr = OwnerVoiceManager::load_default();
        match mgr.verify_samples_f32(&samples, false, false) {
            VerifyOutcome::NotEnrolled => {
                println!("🔓 Chưa có hồ sơ giọng chủ nhân để đối chiếu.");
            }
            VerifyOutcome::Accepted {
                score, threshold, ..
            } => {
                println!(
                    "✅ KHỚP CHỦ NHÂN: score = {:.3} (ngưỡng >= {:.3})",
                    score, threshold
                );
            }
            VerifyOutcome::Rejected { score, threshold } => {
                println!(
                    "🚫 KHÔNG PHẢI CHỦ NHÂN: score = {:.3} (ngưỡng >= {:.3})",
                    score, threshold
                );
            }
            VerifyOutcome::AudioError(err) => {
                eprintln!("❌ Lỗi kiểm tra WAV: {}", err);
            }
        }
        return Ok(());
    }
    if args.enroll {
        if config.socket_path.exists()
            && send_ipc_command(&config.socket_path, "enroll", None)
                .await
                .is_ok()
        {
            println!(
                "🎙️ Đã kích hoạt chế độ đăng ký giọng chủ nhân trên dịch vụ đang chạy. Hãy gọi 'Alexa' 5 lần theo hướng dẫn trên Overlay!"
            );
            return Ok(());
        }
        let ctx = AppContext::new(config, args.model);
        platform::ensure_overlay_running();
        let mut silero = SileroVad::load_default();
        let mut wake_eng = UnifiedWakeWordEngine::load_default();
        daemon::run_enrollment_session(&ctx, wake_eng.as_mut(), silero.as_mut()).await;
        return Ok(());
    }

    // 2. Nhóm công cụ chẩn đoán & đo hiệu năng
    if args.benchmark {
        diagnostics::run_nlu_benchmark(200);
        return Ok(());
    }
    if args.debug_audio {
        diagnostics::run_audio_debugger()?;
        return Ok(());
    }

    // 3. Đọc văn bản trực tiếp (--speak)
    if let Some(text) = args.speak {
        if config.socket_path.exists()
            && send_ipc_command(&config.socket_path, "speak", Some(text.clone()))
                .await
                .is_ok()
        {
            return Ok(());
        }
        let tts = Arc::new(PiperTts::new());
        if tts.is_available() {
            let _ = tokio::task::spawn_blocking(move || tts.speak(&text, None)).await;
        }
        return Ok(());
    }

    // 4. Truy vấn đơn lẻ (--query): ưu tiên chuyển sang daemon đang chạy
    if let Some(q) = args.query {
        if config.socket_path.exists()
            && send_ipc_command_with_options(
                &config.socket_path,
                "query",
                Some(q.clone()),
                Some(args.deep),
                Some(args.silent),
            )
            .await
            .is_ok()
        {
            println!("📨 Đã gửi câu lệnh tới Trợ lý AI đang chạy nền: \"{}\"", q);
            return Ok(());
        }

        let ctx = AppContext::new(config, args.model);
        if !ctx.owner_voice.lock().unwrap().is_enrolled_active() {
            println!("🔒 Chưa xác minh giọng chủ nhân. Chạy './setup.sh' hoặc 'ai-voice' (gọi 'Alexa' 5 lần) trước khi sử dụng.");
            return Ok(());
        }
        let (handled, reply) = if args.deep {
            (false, String::new())
        } else {
            fast_path_nlu(&q, &ctx.app_index, false)
        };

        if handled {
            println!("🤖 [Fast-Path]: {}", reply);
            if args.voice && !args.silent && ctx.tts.is_available() {
                let tts_c = ctx.tts.clone();
                let rep_c = reply.clone();
                let _ = tokio::task::spawn_blocking(move || tts_c.speak(&rep_c, None)).await;
            }
        } else {
            pipeline::execute_llm_query(&ctx, &q, args.deep, false, args.voice && !args.silent).await;
        }
        return Ok(());
    }

    let ctx = AppContext::new(config, args.model);

    // 5. Chế độ Wake Word độc lập (--wake-word)
    if args.wake_word {
        let _ = ctx.whisper.preload();
        let wake_whisper = Arc::new(WhisperEngine::fast_wake_engine());
        TIMER_MANAGER.spawn_watcher(ctx.tts.clone(), ctx.state_manager.clone());
        platform::ensure_overlay_running();
        daemon::run_wake_word_loop(ctx, wake_whisper).await;
        return Ok(());
    }

    // 6. Chế độ Always-on VAD (--listen)
    if args.listen {
        let mut silero = SileroVad::load_default();
        if !ctx.owner_voice.lock().unwrap().is_enrolled_active() {
            println!("🔐 Chưa có hồ sơ giọng chủ nhân — mở đăng ký (5 lần gọi 'Alexa') trước khi lắng nghe.");
            platform::ensure_overlay_running();
            let mut wake_eng = UnifiedWakeWordEngine::load_default();
            daemon::run_enrollment_session(&ctx, wake_eng.as_mut(), silero.as_mut()).await;
            if !ctx.owner_voice.lock().unwrap().is_enrolled_active() {
                println!("🔒 Chưa hoàn tất xác minh giọng chủ nhân, dừng chế độ --listen.");
                return Ok(());
            }
        }
        let _ = ctx.whisper.preload();
        println!("🎙️ Chế độ đàm thoại liên tục (Always-on VAD + Xác minh giọng) - Nói 'tạm biệt' hoặc Ctrl+C để thoát.");
        loop {
            play_chime(ChimeType::Wake);
            tokio::time::sleep(tokio::time::Duration::from_millis(250)).await;
            ctx.recorder.flush();
            println!("\n🔴 Đang nghe...");
            match ctx.recorder.record(8.0, None) {
                Ok(samples) if samples.len() >= 3200 => {
                    let voiced = extract_voiced_speech_i16(&samples, silero.as_mut());
                    if !pipeline::verify_mic_entrance_speech(
                        &ctx,
                        &voiced,
                        None,
                        "Always-on Listen",
                        false,
                    ) {
                        play_chime(ChimeType::Error);
                        continue;
                    }
                    let t0 = Instant::now();
                    if let Ok(text) = ctx.whisper.transcribe_samples(&samples) {
                        let trimmed = text.trim();
                        if trimmed.is_empty() {
                            continue;
                        }
                        let _audio_focus =
                            voice_ai::tools::system::AssistantAudioFocusGuard::acquire(true);
                        println!("👤 Bạn ({:.2?}): \"{}\"", t0.elapsed(), trimmed);
                        if pipeline::is_exit_phrase(trimmed) {
                            let bye = "Tạm biệt bạn nhé! Hẹn gặp lại bạn sau.";
                            println!("🤖 Trợ lý: {}", bye);
                            if ctx.tts.is_available() {
                                let tts_c = ctx.tts.clone();
                                let _ = tokio::task::spawn_blocking(move || tts_c.speak(bye, None))
                                    .await;
                            }
                            break;
                        }
                        pipeline::execute_voice_command(&ctx, trimmed, false).await;
                    }
                }
                Ok(_) => continue,
                Err(e) => {
                    eprintln!("Lỗi thu âm: {}", e);
                    tokio::time::sleep(tokio::time::Duration::from_millis(500)).await;
                }
            }
        }
        return Ok(());
    }

    // 7. Chế độ Push-to-Talk văn bản (--push-to-talk)
    if args.push_to_talk {
        if !ctx.owner_voice.lock().unwrap().is_enrolled_active() {
            println!("🔒 Chưa xác minh giọng chủ nhân. Hãy chạy './setup.sh' hoặc 'ai-voice' (5 lần gọi 'Alexa') trước.");
            return Ok(());
        }
        println!("🎙️ Chế độ tương tác dòng lệnh (Push-to-Talk) - Nhập 'exit' để thoát.");
        let stdin = io::stdin();
        let mut stdout = io::stdout();
        loop {
            print!("\n👤 Bạn: ");
            stdout.flush()?;
            let mut line = String::new();
            if stdin.lock().read_line(&mut line)? == 0 {
                break;
            }
            let trimmed = line.trim();
            if trimmed.eq_ignore_ascii_case("exit") || trimmed.eq_ignore_ascii_case("quit") {
                break;
            }
            if trimmed.is_empty() {
                continue;
            }
            let start = Instant::now();
            let (handled, reply) = fast_path_nlu(trimmed, &ctx.app_index, false);
            if handled {
                println!(
                    "🤖 Trợ lý ({:.2} µs): {}",
                    start.elapsed().as_secs_f64() * 1_000_000.0,
                    reply
                );
                if args.voice && ctx.tts.is_available() {
                    let tts_c = ctx.tts.clone();
                    let rep_c = reply.clone();
                    let _ = tokio::task::spawn_blocking(move || tts_c.speak(&rep_c, None)).await;
                }
            } else {
                pipeline::execute_llm_query(&ctx, trimmed, args.deep, false, args.voice).await;
            }
        }
        return Ok(());
    }

    // 8. Chế độ mặc định: Full Daemon + IPC + Wake Word + Timer + Overlay Supervisor
    daemon::run_daemon(ctx).await
}
