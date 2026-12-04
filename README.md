# Voice AI - Native Rust Engine 🦀⚡ (v3.5.0)

Trợ lý ảo AI điều khiển máy tính bằng giọng nói tiếng Việt chạy hoàn toàn cục bộ (**Pure Rust**), hỗ trợ xác minh giọng chủ nhân CAM++ fail-closed, **Voice Barge-in**, bộ nhớ dài hạn cá nhân (`memory.json`), Fast-Path NLU (< 100 µs), LLM Ollama tự động điều hướng, Whisper.cpp nạp sẵn trong RAM (`whisper-rs` Vulkan GPU kèm tự fallback CPU RAM), Piper TTS streaming và giao diện Dynamic Island Glassmorphism trên Quickshell / GTK4 dự phòng.

---

## 🌟 Tính năng nổi bật

### 1. ⚡ Bộ định tuyến ngôn ngữ tự nhiên (Fast-Path NLU)
- **Tốc độ thực thi**: Khớp lệnh hệ thống với độ trễ dưới mili-giây nhờ bộ định tuyến không dùng LLM trước (`Fast-Path`).
- **Điều khiển hệ thống & Ứng dụng**: Âm lượng, độ sáng màn hình, phần trăm pin, cấu hình hiệu năng (`powerprofilesctl`), thời tiết, hẹn giờ / báo thức đổ chuông thật, ghi chú, chụp màn hình Wayland/X11, mở ứng dụng Native/Snap/Flatpak, thao tác tệp an toàn, tìm kiếm Google/YouTube...
- **Chuẩn hóa tiếng Việt & Sửa dị âm Whisper**: Tự bóc tách dấu, chuẩn hóa đồng âm Whisper nhận nhầm.
- **Deep-Path LLM & Native Tool Calling**: Chuyển các câu hỏi tri thức, lập trình, suy luận sâu cho Ollama (`qwen3.8:2b`, Coder, Reasoning) kèm đọc dữ liệu thời gian thực (Web RAG / Tools).

### 2. 🔒 Bảo mật Giọng Chủ Nhân & Streaming Piper TTS
- **Xác minh giọng chủ nhân CAM++ ONNX (`owner_voice.json`)**: Khóa cứng mọi hội thoại micro khi chưa đăng ký; chỉ chủ nhân đã xác minh mới kích hoạt được trợ lý qua micro.
- **Thao tác xóa tệp an toàn**: Bắt buộc xác nhận danh sách tệp và nhập mật khẩu `sudo` (`pkexec` / `sudo -k`).
- **Streaming Ollama → Piper TTS**: Tách câu theo luồng (`SentenceStreamSplitter`), lọc bỏ `<think>...</think>`, hỗ trợ 5 hồ sơ giọng đọc tiếng Việt (`ngoc_lan`, `minh_anh`, `quang_huy`, `thu_ha`, `yen_nhi`, cùng các giọng legacy) và điều chỉnh tốc độ `0.75x – 1.50x`.

### 3. 🎧 Audio DSP, Silero VAD v5 & Wake Word
- **Luồng thu âm liên tục (`cpal` + `ringbuf`)**: Resampler 44.1k/48k → 16kHz, lọc thông cao 100Hz (`HighPassFilter`), tự khuếch đại Soft-AGC.
- **PipeWire WebRTC Echo Cancellation**: Triệt tiêu tiếng loa/nhạc dội ngược vào micro qua `EchoCancel_Source` / `EchoCancel_Sink`.
- **Unified Wake Word Engine**: Hỗ trợ Picovoice Porcupine (nếu đặt `PICOVOICE_ACCESS_KEY`) và openWakeWord ONNX (`"Alexa"`, `"Hey Jarvis"`).
- **Whisper Native RAM (`whisper-rs`)**: Nạp sẵn model vào VRAM/RAM một lần khi khởi động daemon; tự động fallback từ **Vulkan GPU → CPU RAM** nếu máy không có GPU Vulkan.

### 4. 🖥️ Giao diện Dynamic Island Glassmorphism & GNOME Quick Settings
- **Dynamic Island QML (`overlay/VoiceOverlay.qml` qua Quickshell)**: Hỗ trợ chế độ nền **Sáng / Tối / Tự động (`auto | light | dark`)**, khung nhập lệnh trực tiếp (`--chat`), tự mở rộng/thu gọn, hỗ trợ phím tắt `Super+I`.
- **Bảng Cài đặt & Thiết lập lần đầu 4 Tab (`--settings` / `--onboarding`)**:
  1. *Hệ thống*: Kiểm tra Mic, Piper TTS, Ollama và chế độ Whisper GPU/CPU.
  2. *Giao diện & Giọng*: Đổi theme Sáng/Tối/Tự động, chọn giọng Piper, test âm thanh & tốc độ đọc.
  3. *System Prompt*: Chỉnh sửa trực tiếp `~/.local/share/voice-ai/system_prompt.txt` hoặc khôi phục mặc định.
  4. *Bảo mật & Nghe*: Đăng ký/kiểm tra giọng chủ nhân và bật/tắt chế độ giữ micro nghe tiếp khi im lặng (`--always-listen`).
- **Tiện ích GNOME Quick Settings (`gnome-extension/voice-ai-toggle@ngoctu`)**: Nút bật/tắt nhanh `Voice AI` kèm menu lệnh trực tiếp trên thanh Quick Settings (hỗ trợ GNOME Shell 45–51).
- **UI dự phòng GTK4 (`voice-overlay`)**: Tự động dùng làm bong bóng hiển thị trạng thái nếu máy chưa cài Quickshell.

---

## 📦 Cài đặt nhanh bằng file `.deb` (Ubuntu 24.04+ / Debian 13+)

Tải bản phát hành mới nhất từ [GitHub Releases](https://github.com/TuNgocCoder-zako/voiceAI_Rust/releases):

```bash
# 1. Tải gói .deb (v3.5.0)
wget https://github.com/TuNgocCoder-zako/voiceAI_Rust/releases/download/v3.5.0/voice-ai_3.5.0_amd64.deb

# 2. Cài đặt gói (dùng ./ để apt đọc file cục bộ)
sudo apt install ./voice-ai_3.5.0_amd64.deb

# 3. Thiết lập dữ liệu người dùng (KHÔNG dùng sudo)
voice-ai-setup
```

> [!IMPORTANT]
> **Bắt buộc trên GNOME Wayland (Ubuntu mặc định):** Sau khi chạy `voice-ai-setup`, hãy **Đăng xuất → Đăng nhập lại (hoặc Khởi động lại máy) 1 lần**. GNOME Shell trên Wayland chỉ nạp extension mới trong `/usr/share/gnome-shell/extensions/` và phím tắt `Super+I` sau khi khởi động lại phiên đăng nhập; nếu chưa đăng nhập lại, nút `Voice AI` trong Quick Settings sẽ chưa hoạt động đúng (hoặc bấm `Mở khung Chat` chưa lên).

Lệnh `voice-ai-setup` sẽ tự động:
- Kiểm tra và tải các thành phần người dùng còn thiếu: **Whisper (`ggml-base.bin` ~142 MB)**, **Piper TTS + giọng tiếng Việt (~61 MB)**, **Ollama + model `qwen3.8:2b` (~2.1 GB)**.
- Gợi ý cài **Quickshell** (trên Ubuntu qua PPA `ppa:avengemedia/danklinux`) nếu máy chưa có.
- Kích hoạt `systemctl --user enable --now voice-ai`, gắn phím tắt **`Super+I`**, và bật nút **GNOME Quick Settings** *(trên GNOME Wayland cần đăng xuất rồi đăng nhập lại 1 lần để Shell nạp extension mới)*.

Các cờ hữu ích của `voice-ai-setup`:
```bash
voice-ai-setup --offline       # Chỉ cấu hình cục bộ bằng dữ liệu đã có sẵn
voice-ai-setup --no-ollama     # Bỏ qua bước tự cài Ollama và tải qwen3.8:2b
voice-ai-setup --no-quickshell # Bỏ qua gợi ý cài Quickshell
voice-ai-setup --no-enroll     # Không mở trình đăng ký giọng nói ngay
```

> **Lưu ý tương thích:** Thư viện `ort` (`2.0.0-rc.15`) đóng gói sẵn `libonnxruntime.a` đòi tối thiểu `GLIBC_2.38` và `GLIBCXX_3.4.31`, nên gói `.deb` hỗ trợ từ **Ubuntu 24.04 LTS / Debian 13 (Trixie)** trở lên.

---

## 🛠️ Cài đặt từ mã nguồn & Tự đóng gói `.deb`

### 1. Cài đặt trực tiếp bằng `./setup.sh`
```bash
git clone https://github.com/TuNgocCoder-zako/voiceAI_Rust.git
cd voiceAI_Rust
./setup.sh
```
`./setup.sh` tự kiểm tra và cài Rust (nếu thiếu), Ollama + `qwen3.8:2b`, Piper TTS, tải các model ONNX/Whisper còn thiếu (hỗ trợ `--offline` khi dùng cùng cache/model có sẵn), biên dịch bản `--release`, cài lệnh `ai-voice` / `ai-assistant-rs` vào `~/.local/bin`, cấu hình `systemd --user` và mở trình thiết lập lần đầu.

### 2. Tự đóng gói lại file `.deb` (qua Docker Ubuntu 24.04)
```bash
./build-deb.sh
```
Script dùng [packaging/Dockerfile](packaging/Dockerfile) để biên dịch trong container Ubuntu 24.04 (`glibc 2.39`), kiểm tra ABI và xuất ra `dist/voice-ai_3.5.0_amd64.deb`.

### 3. Kích hoạt PipeWire WebRTC Echo Cancellation (Khuyên dùng)
Tạo tệp `~/.config/pipewire/pipewire.conf.d/20-echo-cancel.conf`:
```conf
context.modules = [
  {
    name = libpipewire-module-echo-cancel
    args = {
      library.name = aec/libspa-aec-webrtc
      node.description = "VoiceAI Echo-Cancel"
      aec.args = {
        webrtc.gain_control = false
        webrtc.extended_filter = true
        webrtc.high_pass_filter = true
        webrtc.noise_suppression = true
      }
      capture.props = { node.name = "echo_cancel_capture" }
      source.props = {
        node.name = "EchoCancel_Source"
        node.description = "VoiceAI Mic (Echo-Cancel)"
        audio.rate = 16000
        audio.channels = 1
        priority.session = 1500
      }
      sink.props = {
        node.name = "EchoCancel_Sink"
        node.description = "VoiceAI Speaker (Echo-Cancel)"
        priority.session = 10
      }
      playback.props = { node.name = "echo_cancel_playback" }
    }
  }
]
```
Khởi động lại PipeWire:
```bash
systemctl --user restart pipewire pipewire-pulse wireplumber
```

---

## 🚀 Lệnh điều khiển nhanh (`ai-voice` & `ai-assistant-rs`)

```bash
ai-voice                  # Đăng ký / cập nhật giọng chủ nhân (5 lần gọi 'Alexa')
ai-voice status           # Kiểm tra trạng thái daemon đang chạy nền
ai-voice voice-status     # Xem trạng thái hồ sơ giọng chủ nhân
ai-voice setup            # Chạy lại voice-ai-setup (khi cài bằng .deb)
ai-voice logs             # Xem log hoạt động realtime (journalctl --user -u voice-ai)
ai-voice restart          # Khởi động lại dịch vụ nền
```

Các cờ CLI của `ai-assistant-rs` (cũng có thể truyền qua `ai-voice`):
```bash
ai-assistant-rs --trigger                  # Đánh thức nghe lệnh ngay
ai-assistant-rs --chat                     # Mở khung nhập văn bản Chat trên Overlay
ai-assistant-rs --settings                 # Mở bảng Cài đặt 4 tab trên Overlay
ai-assistant-rs --onboarding               # Mở trình hướng dẫn Thiết lập lần đầu
ai-assistant-rs --stop                     # Dừng đọc / ngắt lượt hiện tại
ai-assistant-rs --relisten                 # Ngắt lượt cũ và nghe lượt mới ngay
ai-assistant-rs --theme auto|light|dark|toggle
ai-assistant-rs --set-voice ngoc_lan
ai-assistant-rs --set-speed 1.15
ai-assistant-rs --always-listen on|off|toggle
ai-assistant-rs --set-system-prompt "..."
ai-assistant-rs --reset-system-prompt
ai-assistant-rs --query "mấy giờ rồi" [--voice] [--deep] [--silent]
ai-assistant-rs --speak "Xin chào"
ai-assistant-rs --debug-audio              # Theo dõi điểm Silero VAD & openWakeWord realtime
ai-assistant-rs --benchmark                # Đo hiệu năng Fast-Path NLU
ai-assistant-rs --push-to-talk             # Chế độ nhập văn bản tương tác trên terminal
```

---

## 🛠️ Cấu trúc Thư mục Dự án

```text
voice-ai/
├── Cargo.toml                            # Phụ thuộc Rust (ort, whisper-rs, cpal, tokio, gtk4...)
├── build-deb.sh                          # Đóng gói .deb tương thích Ubuntu 24.04+ / Debian 13+
├── setup.sh                              # Cài đặt từ mã nguồn (Rust, Ollama, Piper, models, service)
├── src/
│   ├── lib.rs                            # Thư viện lõi (ai, audio, config, core, ipc, speech, tools)
│   ├── config.rs                         # Cấu hình mặc định & biến môi trường
│   ├── bin/
│   │   ├── ai-assistant/                 # CLI & Daemon chính
│   │   │   ├── main.rs                   # Điều phối CLI & IPC client
│   │   │   ├── context.rs                # AppContext & định nghĩa tham số clap Args
│   │   │   ├── daemon.rs                 # IPC server, Timer watcher & Wake Word loop
│   │   │   ├── pipeline.rs               # Thu âm, xác minh giọng, STT, NLU/LLM, Piper TTS
│   │   │   ├── platform.rs               # Supervisor cho Quickshell / GTK4 overlay & PipeWire mic
│   │   │   └── diagnostics.rs            # Benchmark NLU & --debug-audio
│   │   └── voice-overlay.rs              # Giao diện GTK4 dự phòng (--features gtk-overlay)
│   ├── audio/                            # cpal capture, Silero VAD, openWakeWord, Porcupine, CAM++, Whisper
│   ├── core/                             # Fast-Path NLU, StateManager, ConversationHistory & memory.json
│   ├── ai/                               # Ollama/LLM client, ModelRouter & Tool definitions
│   ├── speech/                           # Piper Neural TTS, SentenceStreamSplitter & âm báo Chime
│   ├── ipc/                              # Unix Domain Socket IPC server/client
│   └── tools/                            # Hệ thống, ứng dụng, tệp an toàn, hẹn giờ, dev, web RAG
├── overlay/
│   └── VoiceOverlay.qml                  # Giao diện Dynamic Island Glassmorphism (Quickshell)
├── gnome-extension/
│   └── voice-ai-toggle@ngoctu/           # Nút bật/tắt nhanh trong GNOME Quick Settings (45–51)
├── packaging/                            # Tài nguyên đóng gói .deb (Dockerfile, wrapper, .desktop, service)
├── systemd/
│   └── voice-ai.service                  # Mẫu systemd user unit cho bản cài từ mã nguồn
├── docs/                                 # Tài liệu thiết kế (GLOSSARY.md, MAP.md, WAKEWORD_UPGRADE_GUIDE.md)
└── DECISIONS.md                          # Ghi chép quyết định kiến trúc (ADRs)
```

---

## 📄 Bản quyền
Phát triển bởi **TuNgocCoder-zako** — Phát hành theo giấy phép MIT.
