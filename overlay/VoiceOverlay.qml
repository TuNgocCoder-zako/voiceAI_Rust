import QtQuick
import QtQuick.Layouts
import Quickshell
import Quickshell.Io

ShellRoot {
    id: root

    property string stateFilePath: {
        let xdg = Quickshell.env("XDG_RUNTIME_DIR");
        return (xdg && xdg.length > 0) ? (xdg + "/alexa_state.json") : "/tmp/alexa_state.json";
    }

    property string assistantBin: {
        let explicitBin = Quickshell.env("AI_ASSISTANT_BIN");
        if (explicitBin && explicitBin.length > 0) return explicitBin;
        let home = Quickshell.env("HOME");
        if (home && home.length > 0) return home + "/.local/bin/ai-assistant-rs";
        return "/usr/bin/ai-assistant-rs";
    }

    Process {
        id: binProbeUserRunner
        property string homePath: Quickshell.env("HOME") || ""
        command: ["/bin/sh", "-c", "[ -n \"$1\" ] && [ -x \"$1/.local/bin/ai-assistant-rs\" ]", "--", homePath]
        onExited: (exitCode) => {
            let explicitBin = Quickshell.env("AI_ASSISTANT_BIN");
            if (explicitBin && explicitBin.length > 0) return;
            if (exitCode === 0 && homePath.length > 0) {
                root.assistantBin = homePath + "/.local/bin/ai-assistant-rs";
            } else {
                binProbeSysRunner.running = true;
            }
        }
    }

    Process {
        id: binProbeSysRunner
        command: ["/bin/sh", "-c", "[ -x /usr/bin/ai-assistant-rs ]"]
        onExited: (exitCode) => {
            if (exitCode === 0) {
                root.assistantBin = "/usr/bin/ai-assistant-rs";
            } else {
                root.assistantBin = "/usr/local/bin/ai-assistant-rs";
            }
        }
    }

    Component.onCompleted: {
        let explicitBin = Quickshell.env("AI_ASSISTANT_BIN");
        if (!explicitBin || explicitBin.length === 0) {
            binProbeUserRunner.running = true;
        }
    }

    property string currentStatus: "idle"   // "idle", "listening", "thinking", "speaking", "enrolling"
    property string previousStatus: "idle"
    property string statusText: ""
    property string subText: ""
    property bool isVisible: false
    property bool isTextMode: false
    property bool isDeepThinking: false
    property bool userIsTyping: false
    property string toastMessage: ""
    property int enrollStep: 0
    property int enrollTotal: 5
    property bool ownerEnrolled: false

    property bool isLongAnswer: false
    property string longAnswerText: ""
    property string queryText: ""
    property string cardSessionQuery: ""
    property real lockedCardTierHeight: 0
    property bool userScrolledUp: false
    property string lastRawState: ""
    property bool isCardDismissed: false

    property string themeMode: "auto"       // "auto", "light", "dark"
    property string resolvedTheme: "dark"   // "light", "dark"
    readonly property bool isDark: resolvedTheme !== "light"

    property bool isSettingsMode: false
    property bool isOnboardingFlow: false
    property int settingsStep: 0            // 0: Hệ thống, 1: Giao diện & Giọng, 2: Prompt, 3: Bảo mật & Nghe
    property bool onboardingDone: false
    property bool alwaysListenFollowup: false
    property string systemPromptText: ""
    property string systemPromptPath: "~/.local/share/voice-ai/system_prompt.txt"
    property string activeVoiceId: "ngoc_lan"
    property real activeVoiceSpeed: 1.15
    property var voiceOptions: [
        { id: "ngoc_lan", name: "Ngọc Lan (Nữ)", note: "miền Bắc ấm áp" },
        { id: "minh_anh", name: "Minh Anh (Nữ)", note: "rõ ràng, dứt khoát" },
        { id: "quang_huy", name: "Quang Huy (Nam)", note: "nhẹ nhàng, tự nhiên" },
        { id: "yen_nhi", name: "Yến Nhi (Nữ)", note: "miền Nam ngọt ngào" },
        { id: "thanh_nien", name: "Thanh Niên (Nam)", note: "trầm khỏe" }
    ]
    property var systemChecks: ({
        mic_ok: true,
        tts_ok: true,
        ollama_ok: true,
        ollama_model: "qwen3.8:2b",
        whisper_gpu: true
    })

    // Bảng màu nhấn dịu nhẹ theo trạng thái
    readonly property color accentColor: {
        if (currentStatus === "enrolling") return isDark ? "#34d399" : "#059669";
        if (currentStatus === "listening") return isDark ? "#f472b6" : "#db2777";
        if (currentStatus === "thinking") return isDark ? "#a78bfa" : "#7c3aed";
        if (currentStatus === "speaking") return isDark ? "#38bdf8" : "#0284c7";
        return isDark ? "#6366f1" : "#4f46e5";
    }

    // Bảng màu Glassmorphism sắc nét Sáng / Tối cho toàn bộ Overlay
    readonly property color surfaceBg: isDark ? Qt.rgba(0.067, 0.078, 0.114, 0.96) : Qt.rgba(0.992, 0.996, 1.000, 0.97)
    readonly property color surfaceSolidBg: isDark ? "#11141d" : "#fdfeff"
    readonly property color glassHighlight: isDark ? Qt.rgba(1, 1, 1, 0.12) : Qt.rgba(1, 1, 1, 1.0)
    readonly property color outerRingColor: isDark ? Qt.rgba(0, 0, 0, 0.55) : Qt.rgba(0.06, 0.10, 0.20, 0.12)
    readonly property color surfaceElevated: isDark ? Qt.rgba(1, 1, 1, 0.08) : Qt.rgba(0.06, 0.10, 0.18, 0.08)
    readonly property color surfaceButton: isDark ? Qt.rgba(1, 1, 1, 0.045) : "#f1f5f9"
    readonly property color surfaceHover: isDark ? Qt.rgba(1, 1, 1, 0.095) : "#e2e8f0"
    readonly property color surfaceActionHover: isDark ? Qt.rgba(1, 1, 1, 0.095) : "#e2e8f0"
    readonly property color segmentTrackBg: isDark ? Qt.rgba(0, 0, 0, 0.34) : "#eef2f6"
    readonly property color segmentActiveBg: isDark ? "#1d2333" : "#ffffff"
    readonly property color selectedBg: isDark ? Qt.rgba(0.23, 0.37, 0.72, 0.34) : "#eff6ff"
    readonly property color selectedBorder: isDark ? "#60a5fa" : "#3b82f6"
    readonly property color selectedText: isDark ? "#eff6ff" : "#1d4ed8"
    readonly property color borderSubtle: isDark ? Qt.rgba(1, 1, 1, 0.11) : Qt.rgba(0.06, 0.10, 0.18, 0.13)
    readonly property color borderControl: isDark ? Qt.rgba(1, 1, 1, 0.09) : Qt.rgba(0.06, 0.10, 0.18, 0.10)
    readonly property color borderControlHover: isDark ? Qt.rgba(1, 1, 1, 0.22) : Qt.rgba(0.06, 0.10, 0.18, 0.24)
    readonly property color textPrimary: isDark ? "#f8fafc" : "#0f172a"
    readonly property color textBody: isDark ? "#e2e8f0" : "#1e293b"
    readonly property color textSecondary: isDark ? "#cbd5e1" : "#334155"
    readonly property color textMuted: isDark ? "#94a3b8" : "#64748b"
    readonly property color textDim: isDark ? "#64748b" : "#94a3b8"
    readonly property color shimmerPrimary: isDark ? "#23283a" : "#cbd5e1"
    readonly property color shimmerSecondary: isDark ? "#1b1f2e" : "#e2e8f0"
    readonly property color deepBg: isDark ? Qt.rgba(0.31, 0.27, 0.72, 0.36) : "#ede9fe"
    readonly property color deepBorder: isDark ? "#818cf8" : "#7c3aed"
    readonly property color deepDot: isDark ? "#a5b4fc" : "#6d28d9"
    readonly property color deepText: isDark ? "#e0e7ff" : "#4c1d95"
    readonly property color enrollBg: isDark ? Qt.rgba(0.06, 0.36, 0.24, 0.32) : "#ecfdf5"
    readonly property color enrollBgHover: isDark ? Qt.rgba(0.06, 0.42, 0.28, 0.45) : "#d1fae5"
    readonly property color enrollText: isDark ? "#6ee7b7" : "#047857"
    readonly property color sendDisabledBg: isDark ? Qt.rgba(1, 1, 1, 0.07) : "#e2e8f0"
    readonly property color stopBg: isDark ? "#1cef4444" : "#14dc2626"
    readonly property color stopBgHover: isDark ? "#33ef4444" : "#24dc2626"
    readonly property color stopText: isDark ? "#f87171" : "#dc2626"

    onIsTextModeChanged: {
        if (root.isTextMode) {
            textInput.forceActiveFocus();
            root.requestWindowFocus();
        } else {
            root.userIsTyping = false;
        }
    }

    FileView {
        id: stateFile
        path: root.stateFilePath
        watchChanges: true
        printErrors: false
        onFileChanged: reload()
        onLoaded: root.updateState()
    }

    function updateState() {
        let raw = stateFile.text();
        if (!raw || raw.trim().length === 0) return;
        if (raw === root.lastRawState) return;
        root.lastRawState = raw;

        try {
            let data = JSON.parse(raw);
            let st = data.status || "idle";

            // Watchdog chống treo UI nếu tiến trình dừng bất ngờ
            let updated = data.updated_at || 0;
            let nowSec = Date.now() / 1000.0;
            if (updated > 0 && st !== "idle" && st !== "chat") {
                let textLen = (data.text || "").length;
                let maxDuration = (st === "thinking" || st === "enrolling") ? 120.0 : Math.max(20.0, Math.min(300.0, textLen / 8.0 + 15.0));
                if (nowSec - updated > maxDuration) {
                    st = "idle";
                }
            }

            let nextEnrollStep = data.enroll_step || 0;
            if (root.enrollStep !== nextEnrollStep) {
                root.enrollStep = nextEnrollStep;
            }
            let nextEnrollTotal = data.enroll_total || 5;
            if (root.enrollTotal !== nextEnrollTotal) {
                root.enrollTotal = nextEnrollTotal;
            }
            let nextOwnerEnrolled = !!data.owner_enrolled;
            if (root.ownerEnrolled !== nextOwnerEnrolled) {
                root.ownerEnrolled = nextOwnerEnrolled;
            }
            if (data.theme_mode && root.themeMode !== data.theme_mode) {
                root.themeMode = data.theme_mode;
            }
            if (data.theme && root.resolvedTheme !== data.theme) {
                root.resolvedTheme = data.theme;
            }
            if (data.onboarding_completed !== undefined) {
                root.onboardingDone = !!data.onboarding_completed;
            }
            if (data.always_listen_followup !== undefined) {
                root.alwaysListenFollowup = !!data.always_listen_followup;
            }
            if (data.system_prompt !== undefined && data.system_prompt.length > 0) {
                root.systemPromptText = data.system_prompt;
                if (!systemPromptInput.activeFocus) {
                    systemPromptInput.text = data.system_prompt;
                }
            }
            if (data.system_prompt_path && data.system_prompt_path.length > 0) {
                root.systemPromptPath = data.system_prompt_path;
            }
            if (data.voice_id && data.voice_id.length > 0 && root.activeVoiceId !== data.voice_id) {
                root.activeVoiceId = data.voice_id;
            }
            if (data.voice_speed && data.voice_speed > 0.4) {
                root.activeVoiceSpeed = data.voice_speed;
            }
            if (data.voices && data.voices.length > 0) {
                root.voiceOptions = data.voices;
            }
            if (data.checks) {
                root.systemChecks = data.checks;
            }

            if (st === "onboarding" || st === "settings") {
                let firstRun = (st === "onboarding");
                root.isOnboardingFlow = firstRun;
                if (!root.isSettingsMode) {
                    root.settingsStep = firstRun ? 0 : 1;
                }
                root.isSettingsMode = true;
                root.isTextMode = false;
                root.isCardDismissed = true;
                root.isLongAnswer = false;
                root.isVisible = true;
                autoCollapseTimer.stop();
                hideTimer.stop();
            }

            if (st === "chat") {
                if (!root.isTextMode) {
                    root.isSettingsMode = false;
                    root.isVisible = true;
                    root.isTextMode = true;
                    root.userIsTyping = false;
                    textInput.forceActiveFocus();
                    autoCollapseTimer.restart();
                }
            }

            let prevStatus = root.currentStatus;
            root.previousStatus = prevStatus;
            if (root.currentStatus !== st) {
                root.currentStatus = st;
            }

            let nextSubText = data.subtext || "";
            if (root.subText !== nextSubText) {
                root.subText = nextSubText;
            }

            let newQuery = data.query || "";
            if (newQuery && newQuery !== root.queryText) {
                root.queryText = newQuery;
                root.isCardDismissed = false;
                root.lockedCardTierHeight = 0;
                root.userScrolledUp = false;
                textFlickable.contentY = 0;
            }

            let isLong = !!data.is_long_text;
            let nextStatusText = data.text || "";
            if (root.statusText !== nextStatusText) {
                root.statusText = nextStatusText;
            }

            if (st === "thinking" && newQuery.length > 0) {
                root.cardSessionQuery = newQuery;
            } else if (st === "speaking" && newQuery.length > 0 && !isLong && root.cardSessionQuery !== newQuery) {
                root.cardSessionQuery = "";
            }

            let isCardContinuation = (st === "speaking" || st === "idle")
                && root.cardSessionQuery.length > 0
                && root.cardSessionQuery === root.queryText;
            let answer = data.long_answer || ((isLong || isCardContinuation) ? (data.text || "") : "");

            if ((isLong || isCardContinuation) && answer.length > 0 && !root.isCardDismissed) {
                if (!root.isLongAnswer) root.isLongAnswer = true;
                if (root.longAnswerText !== answer) {
                    root.longAnswerText = answer;
                }
                root.isVisible = true;
            } else if (
                !isLong &&
                !isCardContinuation &&
                st !== "idle" &&
                !(st === "listening" && (prevStatus === "speaking" || prevStatus === "listening"))
            ) {
                root.isLongAnswer = false;
                root.longAnswerText = "";
                root.lockedCardTierHeight = 0;
            }

            // Chuyển đổi trạng thái đóng / mở mượt mà & tắt gọn khi hết phiên
            if (st === "enrolling") {
                root.isSettingsMode = false;
                root.isTextMode = false;
                root.userIsTyping = false;
                root.isCardDismissed = true;
                root.isLongAnswer = false;
                autoCollapseTimer.stop();
                hideTimer.stop();
                root.isVisible = true;
            } else if (st === "onboarding" || st === "settings") {
                autoCollapseTimer.stop();
                hideTimer.stop();
                root.isVisible = true;
            } else if (st === "thinking" || st === "speaking") {
                root.isSettingsMode = false;
                if (!root.userIsTyping && textInput.text.trim().length === 0) {
                    root.isTextMode = false;
                }
                autoCollapseTimer.stop();
                hideTimer.stop();
                root.isVisible = true;
            } else if (st === "listening") {
                root.isSettingsMode = false;
                hideTimer.stop();
                autoCollapseTimer.stop();
                root.isVisible = true;
            } else if (st === "idle") {
                if (root.isSettingsMode) {
                    autoCollapseTimer.stop();
                    hideTimer.stop();
                } else if (root.isTextMode) {
                    if (textInput.text.trim().length > 0 || root.userIsTyping || textInput.inputMethodComposing) {
                        autoCollapseTimer.stop();
                        hideTimer.stop();
                    } else if (!autoCollapseTimer.running && !cardHover.hovered && !pillHover.hovered) {
                        autoCollapseTimer.interval = 6000;
                        autoCollapseTimer.restart();
                    }
                } else if (prevStatus === "listening") {
                    // Phiên trò chuyện liên tục vừa kết thúc sau thời gian chờ im lặng:
                    // Thu gọn ngay lập tức (không giữ lại 2-3s thừa) trừ khi người dùng đang rê chuột đọc thẻ.
                    hideTimer.stop();
                    if (cardHover.hovered || pillHover.hovered) {
                        if (root.isLongAnswer) {
                            autoCollapseTimer.interval = 2000;
                            autoCollapseTimer.restart();
                        }
                    } else if (root.isLongAnswer && !root.isCardDismissed) {
                        autoCollapseTimer.interval = 1400;
                        autoCollapseTimer.restart();
                    } else {
                        root.closeChat();
                    }
                } else {
                    if (root.isLongAnswer && !root.isCardDismissed) {
                        if (!autoCollapseTimer.running && !cardHover.hovered && !pillHover.hovered) {
                            autoCollapseTimer.interval = 3400;
                            autoCollapseTimer.restart();
                        }
                    } else if (root.isVisible && !cardHover.hovered && !pillHover.hovered) {
                        hideTimer.restart();
                    }
                }
            }
        } catch (e) {
            // Bỏ qua lỗi đọc giữa chừng khi ghi nguyên tử
        }
    }

    Timer {
        id: pollFallback
        interval: root.isVisible ? 450 : 1000
        running: true
        repeat: true
        onTriggered: stateFile.reload()
    }

    // Đóng nhanh sau khi trợ lý nói xong câu ngắn / lời tạm biệt
    Timer {
        id: hideTimer
        interval: 420
        repeat: false
        onTriggered: {
            if (root.isTextMode || textInput.text.trim().length > 0 || root.userIsTyping || root.isLongAnswer || cardHover.hovered || pillHover.hovered) {
                return;
            }
            root.closeChat();
        }
    }

    Timer {
        id: autoCollapseTimer
        interval: 3400
        repeat: false
        onTriggered: {
            if (root.currentStatus === "listening" || root.currentStatus === "thinking" || root.currentStatus === "speaking" || root.currentStatus === "enrolling") {
                return;
            }
            if (root.isTextMode && (textInput.text.trim().length > 0 || textInput.inputMethodComposing)) {
                return;
            }
            if (cardHover.hovered || pillHover.hovered) {
                return;
            }
            root.closeChat();
        }
    }

    Timer {
        id: toastTimer
        interval: 1500
        repeat: false
        onTriggered: root.toastMessage = ""
    }

    function showToast(msg) {
        root.toastMessage = msg;
        toastTimer.restart();
    }

    function dismissCard() {
        root.isCardDismissed = true;
        root.isLongAnswer = false;
        root.cardSessionQuery = "";
        root.lockedCardTierHeight = 0;
        root.userScrolledUp = false;
        autoCollapseTimer.stop();
        if (root.currentStatus === "idle" && !root.isTextMode) {
            hideTimer.restart();
        }
    }

    function closeChat() {
        autoCollapseTimer.stop();
        hideTimer.stop();
        root.isTextMode = false;
        root.userIsTyping = false;
        textInput.text = "";
        root.isCardDismissed = true;
        root.isLongAnswer = false;
        root.cardSessionQuery = "";
        root.lockedCardTierHeight = 0;
        root.userScrolledUp = false;
        root.isVisible = false;
    }

    Process {
        id: focusRunner
        property var commandList: []
        command: commandList
    }

    function requestWindowFocus() {
        if (focusRunner.running) focusRunner.running = false;
        focusRunner.commandList = [root.assistantBin, "--focus"];
        focusRunner.running = true;
    }

    Process {
        id: cmdRunner
        property var commandList: []
        command: commandList
    }

    function copyToClipboard(text) {
        if (!text || text.length === 0) return;
        if (cmdRunner.running) cmdRunner.running = false;
        cmdRunner.commandList = [
            "/bin/sh", "-c",
            "if command -v wl-copy >/dev/null 2>&1; then printf '%s' \"$1\" | wl-copy; elif command -v xclip >/dev/null 2>&1; then printf '%s' \"$1\" | xclip -selection clipboard; fi",
            "--",
            text
        ];
        cmdRunner.running = true;
        showToast("Đã sao chép");
    }

    function toggleSpeakLongAnswer() {
        if (cmdRunner.running) cmdRunner.running = false;
        if (root.currentStatus === "speaking") {
            cmdRunner.commandList = [root.assistantBin, "--stop"];
            cmdRunner.running = true;
            showToast("Đã dừng đọc");
        } else {
            let toSpeak = root.longAnswerText.substring(0, 8000);
            cmdRunner.commandList = [root.assistantBin, "--speak", toSpeak];
            cmdRunner.running = true;
            showToast("Đang đọc...");
        }
    }

    function interruptAndListen() {
        if (cmdRunner.running) cmdRunner.running = false;
        cmdRunner.commandList = [root.assistantBin, "--relisten"];
        cmdRunner.running = true;
        showToast("Đang nghe câu mới...");
    }

    function cycleThemeMode() {
        let nextMode = root.themeMode === "auto" ? "light" : (root.themeMode === "light" ? "dark" : "auto");
        setThemeModeExplicit(nextMode);
    }

    function setThemeModeExplicit(mode) {
        root.themeMode = mode;
        if (mode === "light" || mode === "dark") {
            root.resolvedTheme = mode;
        }
        if (cmdRunner.running) cmdRunner.running = false;
        cmdRunner.commandList = [root.assistantBin, "--theme", mode];
        cmdRunner.running = true;
        let label = mode === "light" ? "Giao diện Sáng" : (mode === "dark" ? "Giao diện Tối" : "Giao diện Tự động");
        showToast(label);
    }

    function selectVoiceProfile(voiceId) {
        root.activeVoiceId = voiceId;
        if (cmdRunner.running) cmdRunner.running = false;
        cmdRunner.commandList = [root.assistantBin, "--set-voice", voiceId];
        cmdRunner.running = true;
        showToast("Đã chọn giọng đọc");
    }

    function selectVoiceSpeed(spd) {
        root.activeVoiceSpeed = spd;
        if (cmdRunner.running) cmdRunner.running = false;
        cmdRunner.commandList = [root.assistantBin, "--set-speed", spd.toFixed(2)];
        cmdRunner.running = true;
        showToast("Tốc độ " + spd.toFixed(2) + "x");
    }

    function previewVoiceSpeech() {
        if (cmdRunner.running) cmdRunner.running = false;
        cmdRunner.commandList = [root.assistantBin, "--speak", "Xin chào, tôi là trợ lý AI của bạn. Rất vui được hỗ trợ hôm nay."];
        cmdRunner.running = true;
        showToast("Đang đọc mẫu giọng...");
    }

    function openSettingsOverlay(onboarding) {
        root.isOnboardingFlow = !!onboarding;
        root.settingsStep = onboarding ? 0 : 1;
        root.isSettingsMode = true;
        root.isTextMode = false;
        root.isCardDismissed = true;
        root.isLongAnswer = false;
        root.isVisible = true;
        autoCollapseTimer.stop();
        hideTimer.stop();
        if (cmdRunner.running) cmdRunner.running = false;
        cmdRunner.commandList = [root.assistantBin, onboarding ? "--onboarding" : "--settings"];
        cmdRunner.running = true;
    }

    function closeSettingsOverlay(markOnboardingDone) {
        root.isSettingsMode = false;
        if (markOnboardingDone) {
            root.onboardingDone = true;
            if (cmdRunner.running) cmdRunner.running = false;
            cmdRunner.commandList = [root.assistantBin, "--complete-onboarding"];
            cmdRunner.running = true;
            showToast("Sẵn sàng sử dụng!");
        }
        if (root.currentStatus === "idle" && !root.isTextMode) {
            root.isVisible = false;
        }
    }

    function toggleAlwaysListenFollowup() {
        let nextVal = !root.alwaysListenFollowup;
        root.alwaysListenFollowup = nextVal;
        if (cmdRunner.running) cmdRunner.running = false;
        cmdRunner.commandList = [root.assistantBin, "--always-listen", nextVal ? "on" : "off"];
        cmdRunner.running = true;
        showToast(nextVal ? "Bật giữ mic nghe liên tục" : "Tự nghỉ sau 5.5s im lặng");
    }

    function saveSystemPromptText(text) {
        root.systemPromptText = text;
        if (cmdRunner.running) cmdRunner.running = false;
        cmdRunner.commandList = [root.assistantBin, "--set-system-prompt", text];
        cmdRunner.running = true;
        showToast("Đã lưu file system_prompt.txt");
    }

    function resetSystemPromptText() {
        if (cmdRunner.running) cmdRunner.running = false;
        cmdRunner.commandList = [
            "/bin/sh", "-c",
            "\"$1\" --reset-system-prompt && \"$1\" --settings",
            "--",
            root.assistantBin
        ];
        cmdRunner.running = true;
        showToast("Đã khôi phục System Prompt mặc định");
    }

    function formatMarkdownHtml(raw) {
        if (!raw) return "";
        let esc = raw
            .replace(/&/g, "&amp;")
            .replace(/</g, "&lt;")
            .replace(/>/g, "&gt;");
        let codeColor = root.isDark ? "#93c5fd" : "#1d4ed8";
        let codeBg = root.isDark ? "#222638" : "#e2e8f0";
        let headingColor = root.isDark ? "#c4b5fd" : "#5b21b6";
        let lines = esc.split("\n");
        let out = [];
        for (let i = 0; i < lines.length; i++) {
            let line = lines[i];
            if (/^\s*#{1,3}\s+/.test(line)) {
                line = line.replace(/^\s*#{1,3}\s+(.*)$/, "<b style='color:" + headingColor + ";'>$1</b>");
            } else if (/^\s*[-*]\s+/.test(line)) {
                line = line.replace(/^\s*[-*]\s+(.*)$/, "&bull; $1");
            }
            line = line.replace(/\*\*([^*]+)\*\*/g, "<b>$1</b>");
            line = line.replace(/`([^`]+)`/g, "<span style='background-color:" + codeBg + "; color:" + codeColor + "; font-family:monospace;'>&nbsp;$1&nbsp;</span>");
            out.push(line);
        }
        return out.join("<br/>");
    }

    function sendTextQuery(text, deep, keepCard) {
        if (!text || text.trim().length === 0) return;
        autoCollapseTimer.stop();
        hideTimer.stop();
        let query = text.trim();
        root.queryText = query;
        root.statusText = query;
        root.cardSessionQuery = keepCard ? query : "";
        root.lockedCardTierHeight = 0;
        root.userScrolledUp = false;
        textFlickable.contentY = 0;
        root.currentStatus = "thinking";
        root.isTextMode = false;
        root.userIsTyping = false;
        root.isCardDismissed = false;

        let args = [root.assistantBin, "--query", query];
        if (deep) {
            args.push("--deep");
        }
        if (cmdRunner.running) {
            cmdRunner.running = false;
        }
        cmdRunner.commandList = args;
        cmdRunner.running = true;
    }

    function takeScreenshot() {
        showToast("Chụp màn hình...");
        if (cmdRunner.running) cmdRunner.running = false;
        cmdRunner.commandList = [
            "/bin/sh", "-c",
            "if [ -n \"$HYPRLAND_INSTANCE_SIGNATURE\" ] && command -v grim >/dev/null 2>&1; then grim; elif command -v gnome-screenshot >/dev/null 2>&1; then gnome-screenshot -a; else gdbus call --session --dest org.freedesktop.portal.Desktop --object-path /org/freedesktop/portal/desktop --method org.freedesktop.portal.Screenshot.Screenshot '' \"{'interactive': <true>}\"; fi"
        ];
        cmdRunner.running = true;
    }

    function startVoiceEnrollment() {
        root.isTextMode = false;
        root.userIsTyping = false;
        autoCollapseTimer.stop();
        hideTimer.stop();
        if (cmdRunner.running) cmdRunner.running = false;
        cmdRunner.commandList = [root.assistantBin, "--enroll"];
        cmdRunner.running = true;
        showToast("Bắt đầu đăng ký giọng (5 lần Alexa)...");
    }

    function cancelVoiceEnrollment() {
        if (cmdRunner.running) cmdRunner.running = false;
        cmdRunner.commandList = [root.assistantBin, "--stop"];
        cmdRunner.running = true;
        root.currentStatus = "idle";
        root.closeChat();
    }

    PanelWindow {
        id: win
        screen: Quickshell.screens[0]
        visible: root.isVisible || mainContent.opacity > 0.01
        exclusionMode: ExclusionMode.Ignore
        focusable: true

        anchors {
            bottom: true
        }
        margins {
            bottom: 48
        }

        // Bề mặt cửa sổ cố định kích thước: tuyệt đối không resize surface ở mức WM/XWayland
        implicitWidth: 580
        implicitHeight: 586
        color: "transparent"

        mask: Region {
            Region { item: pillMaskItem }
            Region { item: cardMaskItem }
        }

        Item {
            id: mainContent
            anchors.horizontalCenter: parent.horizontalCenter
            anchors.bottom: parent.bottom
            anchors.bottomMargin: 22

            width: 520
            height: 542

            // Chỉ trượt nhẹ + mờ dần (không scale chữ -> hiển thị sắc nét tuyệt đối 60 FPS)
            opacity: root.isVisible ? 1.0 : 0.0
            property real slideY: root.isVisible ? 0.0 : 12.0

            transform: Translate {
                y: mainContent.slideY
            }

            Behavior on opacity {
                NumberAnimation { duration: 180; easing.type: Easing.OutCubic }
            }
            Behavior on slideY {
                NumberAnimation { duration: 240; easing.type: Easing.OutBack; easing.overshoot: 1.05 }
            }

            // Vùng mask xuyên chuột cho phần nền phía trên
            Item {
                id: pillMaskItem
                x: pillContainer.x - 10
                y: pillContainer.y - 10
                width: pillContainer.width + 20
                height: pillContainer.height + 20
            }

            Item {
                id: cardMaskItem
                property real stableH: root.isSettingsMode ? settingsCard.targetHeight : (responseCard.shouldShowCard ? responseCard.targetHeight : 0)
                property real activeW: root.isSettingsMode ? settingsCard.width : responseCard.width
                property real activeX: root.isSettingsMode ? settingsCard.x : responseCard.x
                property bool anyCard: root.isSettingsMode || responseCard.shouldShowCard
                x: activeX - 10
                y: pillContainer.y - 10 - stableH - 10
                width: anyCard ? (activeW + 20) : 0
                height: anyCard ? (stableH + 20) : 0
            }

            // ==========================================================
            // COMPONENT 1: COMPACT RESPONSE CARD (480px, 3-tier height)
            // ==========================================================
            Item {
                id: responseCard
                anchors.bottom: pillContainer.top
                anchors.bottomMargin: 10
                anchors.horizontalCenter: parent.horizontalCenter
                width: 480

                HoverHandler {
                    id: cardHover
                    onHoveredChanged: {
                        if (hovered) {
                            autoCollapseTimer.stop();
                            hideTimer.stop();
                        } else if (!root.isSettingsMode && !root.isTextMode && !textInput.activeFocus && textInput.text.trim().length === 0 && root.currentStatus === "idle") {
                            if (root.isLongAnswer && !root.isCardDismissed) {
                                autoCollapseTimer.interval = 900;
                                autoCollapseTimer.restart();
                            } else if (root.isVisible) {
                                hideTimer.restart();
                            }
                        }
                    }
                }

                property bool shouldShowCard: !root.isSettingsMode && !root.isCardDismissed && (
                    root.isLongAnswer ||
                    (root.currentStatus === "thinking" && root.cardSessionQuery.length > 0 && root.cardSessionQuery === root.queryText)
                )

                function syncCardTier() {
                    if (!root.isLongAnswer) return;
                    let needed = answerText.implicitHeight + 92;
                    let tier = 195;
                    if (needed > 295) tier = 395;
                    else if (needed > 195) tier = 295;
                    if (tier > root.lockedCardTierHeight) {
                        root.lockedCardTierHeight = tier;
                    }
                }

                Connections {
                    target: root
                    function onIsLongAnswerChanged() {
                        responseCard.syncCardTier();
                    }
                }

                property real targetHeight: {
                    if (!shouldShowCard) return 0;
                    if (root.isLongAnswer) return Math.max(195, root.lockedCardTierHeight);
                    return 112;
                }

                property real cardVisibleHeight: shouldShowCard ? targetHeight : 0
                height: cardVisibleHeight
                visible: cardVisibleHeight > 2
                opacity: shouldShowCard ? 1.0 : 0.0

                Behavior on cardVisibleHeight {
                    NumberAnimation { duration: 230; easing.type: Easing.OutBack; easing.overshoot: 0.75 }
                }
                Behavior on opacity {
                    NumberAnimation { duration: 160; easing.type: Easing.OutCubic }
                }

                // Viền bóng mảnh ôm khít bo góc (không tạo hộp mờ thừa bên ngoài)
                Rectangle {
                    anchors.fill: parent
                    anchors.margins: -1
                    radius: 19
                    color: "transparent"
                    border.width: 1
                    border.color: root.outerRingColor
                }

                Rectangle {
                    id: cardBg
                    anchors.fill: parent
                    radius: 18
                    color: root.surfaceBg
                    border.width: 1
                    border.color: root.currentStatus === "thinking"
                        ? (root.isDark ? "#6d5bd0" : "#a78bfa")
                        : root.borderSubtle
                    clip: true

                    // Viền phản sáng kính mờ phía cạnh trên
                    Rectangle {
                        anchors.top: parent.top
                        anchors.left: parent.left
                        anchors.right: parent.right
                        anchors.leftMargin: 16
                        anchors.rightMargin: 16
                        height: 1
                        color: root.glassHighlight
                    }

                    Behavior on color { ColorAnimation { duration: 180 } }
                    Behavior on border.color {
                        ColorAnimation { duration: 200 }
                    }

                    ColumnLayout {
                        anchors.fill: parent
                        anchors.leftMargin: 15
                        anchors.rightMargin: 15
                        anchors.topMargin: 11
                        anchors.bottomMargin: 10
                        spacing: 6

                        // ── A. Header tinh giản ──
                        RowLayout {
                            Layout.fillWidth: true
                            Layout.preferredHeight: 24
                            spacing: 8

                            Item {
                                Layout.fillWidth: true
                                Layout.preferredHeight: 22
                                Layout.alignment: Qt.AlignVCenter

                                RowLayout {
                                    anchors.fill: parent
                                    spacing: 6

                                    Rectangle {
                                        width: 6
                                        height: 6
                                        radius: 3
                                        color: root.accentColor
                                        Layout.alignment: Qt.AlignVCenter

                                        Behavior on color {
                                            ColorAnimation { duration: 200 }
                                        }
                                    }

                                    Text {
                                        Layout.fillWidth: true
                                        Layout.alignment: Qt.AlignVCenter
                                        text: root.queryText.length > 0 ? root.queryText : (root.currentStatus === "thinking" ? "Đang xử lý..." : "Phản hồi")
                                        color: root.textMuted
                                        font.pixelSize: 13
                                        font.family: "Noto Sans"
                                        font.weight: Font.Medium
                                        elide: Text.ElideRight
                                    }
                                }

                                MouseArea {
                                    anchors.fill: parent
                                    cursorShape: Qt.PointingHandCursor
                                    onClicked: {
                                        root.isTextMode = true;
                                        if (root.queryText.length > 0) {
                                            textInput.text = root.queryText;
                                        }
                                        textInput.forceActiveFocus();
                                    }
                                }
                            }

                            // Trạng thái gọn nhẹ
                            Text {
                                Layout.alignment: Qt.AlignVCenter
                                visible: root.currentStatus === "thinking" || root.isDeepThinking
                                text: root.currentStatus === "thinking"
                                    ? (root.isDeepThinking ? "Suy luận sâu" : "Đang nghĩ")
                                    : ""
                                font.pixelSize: 11
                                font.family: "Noto Sans"
                                font.weight: Font.Medium
                                color: "#a78bfa"
                            }

                            // Nút đổi giao diện Sáng / Tối / Tự động
                            Rectangle {
                                Layout.preferredWidth: 22
                                Layout.preferredHeight: 22
                                radius: 11
                                color: cardThemeMouse.containsMouse ? root.surfaceHover : "transparent"
                                Layout.alignment: Qt.AlignVCenter

                                Text {
                                    anchors.centerIn: parent
                                    text: root.themeMode === "light" ? "☀" : (root.themeMode === "dark" ? "☾" : "◐")
                                    font.pixelSize: 11
                                    font.family: "Noto Sans"
                                    color: cardThemeMouse.containsMouse ? root.textPrimary : root.textMuted
                                }

                                MouseArea {
                                    id: cardThemeMouse
                                    anchors.fill: parent
                                    hoverEnabled: true
                                    cursorShape: Qt.PointingHandCursor
                                    onClicked: root.cycleThemeMode()
                                }
                            }

                            // Nút đóng mảnh (✕)
                            Rectangle {
                                Layout.preferredWidth: 22
                                Layout.preferredHeight: 22
                                radius: 11
                                color: closeCardMouse.containsMouse ? root.surfaceHover : "transparent"
                                Layout.alignment: Qt.AlignVCenter

                                Text {
                                    anchors.centerIn: parent
                                    text: "✕"
                                    font.pixelSize: 11
                                    font.family: "Noto Sans"
                                    color: closeCardMouse.containsMouse ? root.textPrimary : root.textDim
                                }

                                MouseArea {
                                    id: closeCardMouse
                                    anchors.fill: parent
                                    hoverEnabled: true
                                    cursorShape: Qt.PointingHandCursor
                                    onClicked: root.dismissCard()
                                }
                            }
                        }

                        // Đường phân cách mảnh
                        Rectangle {
                            Layout.fillWidth: true
                            Layout.preferredHeight: 1
                            color: root.surfaceElevated
                        }

                        // ── B. Nội dung câu trả lời / Shimmer suy luận ──
                        Item {
                            Layout.fillWidth: true
                            Layout.fillHeight: true
                            clip: true

                            Item {
                                id: thinkingSkeleton
                                anchors.fill: parent
                                property bool active: root.currentStatus === "thinking" && !root.isLongAnswer
                                opacity: active ? 1.0 : 0.0
                                visible: opacity > 0.01
                                property real shimmerOpacity: 0.35

                                Behavior on opacity {
                                    NumberAnimation { duration: 140; easing.type: Easing.OutCubic }
                                }

                                SequentialAnimation on shimmerOpacity {
                                    running: thinkingSkeleton.active && thinkingSkeleton.visible
                                    loops: Animation.Infinite
                                    NumberAnimation { from: 0.25; to: 0.65; duration: 750; easing.type: Easing.InOutSine }
                                    NumberAnimation { from: 0.65; to: 0.25; duration: 750; easing.type: Easing.InOutSine }
                                }

                                ColumnLayout {
                                    anchors.verticalCenter: parent.verticalCenter
                                    width: parent.width
                                    spacing: 8

                                    Text {
                                        text: root.isDeepThinking ? "Đang phân tích sâu với Qwen3..." : (root.statusText.length > 0 ? root.statusText : "Đang tổng hợp câu trả lời...")
                                        color: root.textSecondary
                                        font.pixelSize: 13
                                        font.family: "Noto Sans"
                                        elide: Text.ElideRight
                                        Layout.fillWidth: true
                                    }

                                    Rectangle {
                                        Layout.fillWidth: true
                                        Layout.preferredHeight: 9
                                        radius: 4.5
                                        color: root.shimmerPrimary
                                        opacity: thinkingSkeleton.shimmerOpacity
                                    }

                                    Rectangle {
                                        Layout.preferredWidth: parent.width * 0.68
                                        Layout.preferredHeight: 9
                                        radius: 4.5
                                        color: root.shimmerSecondary
                                        opacity: thinkingSkeleton.shimmerOpacity * 0.85
                                    }
                                }
                            }

                            Flickable {
                                id: textFlickable
                                anchors.fill: parent
                                opacity: thinkingSkeleton.active ? 0.0 : 1.0
                                visible: opacity > 0.01
                                contentWidth: width
                                contentHeight: answerText.implicitHeight
                                boundsBehavior: Flickable.StopAtBounds
                                clip: true

                                Behavior on opacity {
                                    NumberAnimation { duration: 140; easing.type: Easing.OutCubic }
                                }

                                Behavior on contentY {
                                    enabled: !root.userScrolledUp
                                    NumberAnimation { duration: 130; easing.type: Easing.OutCubic }
                                }

                                function followTailIfNeeded() {
                                    if (!root.userScrolledUp && (root.currentStatus === "speaking" || root.currentStatus === "thinking")) {
                                        let maxScroll = Math.max(0, contentHeight - height);
                                        if (maxScroll > 0) {
                                            contentY = maxScroll;
                                        }
                                    }
                                }

                                onContentHeightChanged: followTailIfNeeded()
                                onHeightChanged: followTailIfNeeded()

                                WheelHandler {
                                    target: textFlickable
                                    onWheel: (event) => {
                                        let maxY = Math.max(0, textFlickable.contentHeight - textFlickable.height);
                                        let nextY = Math.max(0, Math.min(maxY, textFlickable.contentY - event.angleDelta.y));
                                        textFlickable.contentY = nextY;
                                        root.userScrolledUp = nextY < maxY - 14;
                                    }
                                }

                                TextEdit {
                                    id: answerText
                                    width: textFlickable.width - 8
                                    textFormat: TextEdit.RichText
                                    text: root.formatMarkdownHtml(root.longAnswerText)
                                    color: root.textBody
                                    font.pixelSize: 14
                                    font.family: "Noto Sans"
                                    font.weight: Font.Normal
                                    wrapMode: TextEdit.Wrap
                                    readOnly: true
                                    selectByMouse: true
                                    activeFocusOnPress: false
                                    cursorVisible: false
                                    selectionColor: "#3b82f6"
                                    onImplicitHeightChanged: responseCard.syncCardTier()
                                }
                            }

                            // Thanh cuộn siêu mảnh
                            Rectangle {
                                anchors.right: parent.right
                                visible: !thinkingSkeleton.active && textFlickable.contentHeight > textFlickable.height
                                width: 3
                                radius: 1.5
                                color: "#475569"
                                opacity: 0.55
                                height: Math.max(18, textFlickable.height * (textFlickable.height / Math.max(1, textFlickable.contentHeight)))
                                y: (textFlickable.contentY / Math.max(1, (textFlickable.contentHeight - textFlickable.height))) * (textFlickable.height - height)
                            }
                        }

                        // ── C. Thanh công cụ tối giản (chỉ các nút cần thiết, đồng bộ monochrome) ──
                        RowLayout {
                            Layout.fillWidth: true
                            Layout.preferredHeight: root.isLongAnswer ? 26 : 0
                            visible: root.isLongAnswer
                            spacing: 6

                            // Sao chép (icon vector 2 khung mảnh)
                            Rectangle {
                                Layout.preferredWidth: 26
                                Layout.preferredHeight: 26
                                radius: 13
                                color: copyMouse.containsMouse ? root.surfaceActionHover : "transparent"

                                Item {
                                    anchors.centerIn: parent
                                    width: 13
                                    height: 13

                                    Rectangle {
                                        x: 3; y: 0
                                        width: 9; height: 9; radius: 1.5
                                        color: "transparent"
                                        border.width: 1.3
                                        border.color: copyMouse.containsMouse ? (root.isDark ? "#c4b5fd" : "#7c3aed") : root.textMuted
                                    }
                                    Rectangle {
                                        x: 0; y: 3
                                        width: 9; height: 9; radius: 1.5
                                        color: root.surfaceSolidBg
                                        border.width: 1.3
                                        border.color: copyMouse.containsMouse ? (root.isDark ? "#c4b5fd" : "#7c3aed") : root.textMuted
                                    }
                                }

                                MouseArea {
                                    id: copyMouse
                                    anchors.fill: parent
                                    hoverEnabled: true
                                    cursorShape: Qt.PointingHandCursor
                                    onClicked: root.copyToClipboard(root.longAnswerText)
                                }
                            }

                            // Tạo lại câu trả lời
                            Rectangle {
                                Layout.preferredWidth: 26
                                Layout.preferredHeight: 26
                                radius: 13
                                color: regenMouse.containsMouse ? root.surfaceActionHover : "transparent"

                                Text {
                                    anchors.centerIn: parent
                                    text: "↻"
                                    font.pixelSize: 14
                                    font.family: "Noto Sans"
                                    color: regenMouse.containsMouse ? (root.isDark ? "#93c5fd" : "#2563eb") : root.textMuted
                                }

                                MouseArea {
                                    id: regenMouse
                                    anchors.fill: parent
                                    hoverEnabled: true
                                    cursorShape: Qt.PointingHandCursor
                                    onClicked: {
                                        root.showToast("Đang tạo lại...");
                                        root.sendTextQuery(root.queryText, root.isDeepThinking, true);
                                    }
                                }
                            }

                            // Đọc / Dừng đọc câu trả lời
                            Rectangle {
                                Layout.preferredWidth: 26
                                Layout.preferredHeight: 26
                                radius: 13
                                color: speakerMouse.containsMouse ? root.surfaceActionHover : "transparent"

                                Text {
                                    anchors.centerIn: parent
                                    text: root.currentStatus === "speaking" ? "❚❚" : "▶"
                                    font.pixelSize: root.currentStatus === "speaking" ? 9 : 10
                                    font.family: "Noto Sans"
                                    color: root.currentStatus === "speaking" ? (root.isDark ? "#38bdf8" : "#0284c7") : (speakerMouse.containsMouse ? root.textPrimary : root.textMuted)
                                }

                                MouseArea {
                                    id: speakerMouse
                                    anchors.fill: parent
                                    hoverEnabled: true
                                    cursorShape: Qt.PointingHandCursor
                                    onClicked: root.toggleSpeakLongAnswer()
                                }
                            }

                            Item { Layout.fillWidth: true }

                            // Ngắt lời để hỏi câu mới (chỉ hiện khi đang nghĩ / nói)
                            Rectangle {
                                Layout.preferredWidth: 26
                                Layout.preferredHeight: 26
                                radius: 13
                                visible: root.currentStatus === "thinking" || root.currentStatus === "speaking"
                                color: cardStopMouse.containsMouse ? "#33ef4444" : "#18ef4444"

                                Rectangle {
                                    anchors.centerIn: parent
                                    width: 8
                                    height: 8
                                    radius: 1.5
                                    color: "#f87171"
                                }

                                MouseArea {
                                    id: cardStopMouse
                                    anchors.fill: parent
                                    hoverEnabled: true
                                    cursorShape: Qt.PointingHandCursor
                                    onClicked: root.interruptAndListen()
                                }
                            }
                        }
                    }
                }
            }

            // ==========================================================
            // COMPONENT 1.5: SETTINGS & ONBOARDING WIZARD CARD (500px)
            // ==========================================================
            Item {
                id: settingsCard
                anchors.bottom: pillContainer.top
                anchors.bottomMargin: 10
                anchors.horizontalCenter: parent.horizontalCenter
                width: 500
                property real targetHeight: root.isSettingsMode ? 452 : 0
                height: targetHeight
                visible: height > 2
                opacity: root.isSettingsMode ? 1.0 : 0.0

                Behavior on height {
                    NumberAnimation { duration: 230; easing.type: Easing.OutBack; easing.overshoot: 0.65 }
                }
                Behavior on opacity {
                    NumberAnimation { duration: 170; easing.type: Easing.OutCubic }
                }

                // Viền bóng mảnh ôm khít bo góc
                Rectangle {
                    anchors.fill: parent
                    anchors.margins: -1
                    radius: 21
                    color: "transparent"
                    border.width: 1
                    border.color: root.outerRingColor
                }

                Rectangle {
                    anchors.fill: parent
                    radius: 20
                    color: root.surfaceBg
                    border.width: 1
                    border.color: root.borderSubtle
                    clip: true

                    Behavior on color { ColorAnimation { duration: 180 } }

                    // Viền phản sáng cạnh trên
                    Rectangle {
                        anchors.top: parent.top
                        anchors.left: parent.left
                        anchors.right: parent.right
                        anchors.leftMargin: 20
                        anchors.rightMargin: 20
                        height: 1
                        color: root.glassHighlight
                    }

                    ColumnLayout {
                        anchors.fill: parent
                        anchors.leftMargin: 18
                        anchors.rightMargin: 18
                        anchors.topMargin: 14
                        anchors.bottomMargin: 14
                        spacing: 11

                        // Header: Tiêu đề + nút đóng
                        RowLayout {
                            Layout.fillWidth: true
                            spacing: 8

                            Rectangle {
                                width: 8
                                height: 8
                                radius: 4
                                color: root.isOnboardingFlow ? "#10b981" : "#3b82f6"
                            }

                            Text {
                                Layout.fillWidth: true
                                text: root.isOnboardingFlow
                                    ? "Chào mừng đến với Voice AI — Thiết lập nhanh"
                                    : "Tinh chỉnh giao diện & giọng nói"
                                color: root.textPrimary
                                font.pixelSize: 14
                                font.family: "Noto Sans"
                                font.weight: Font.DemiBold
                                elide: Text.ElideRight
                            }

                            Rectangle {
                                Layout.preferredWidth: 26
                                Layout.preferredHeight: 26
                                radius: 13
                                color: closeSettingsMouse.containsMouse ? root.surfaceHover : "transparent"

                                Text {
                                    anchors.centerIn: parent
                                    text: "✕"
                                    font.pixelSize: 12
                                    font.family: "Noto Sans"
                                    color: closeSettingsMouse.containsMouse ? root.textPrimary : root.textDim
                                }

                                MouseArea {
                                    id: closeSettingsMouse
                                    anchors.fill: parent
                                    hoverEnabled: true
                                    cursorShape: Qt.PointingHandCursor
                                    onClicked: root.closeSettingsOverlay(false)
                                }
                            }
                        }

                        // Segmented Control Tab Bar
                        Rectangle {
                            Layout.fillWidth: true
                            Layout.preferredHeight: 34
                            radius: 11
                            color: root.segmentTrackBg
                            border.width: 1
                            border.color: root.borderControl

                            RowLayout {
                                anchors.fill: parent
                                anchors.margins: 3
                                spacing: 4

                                Repeater {
                                    model: [
                                        { idx: 0, label: "Hệ thống" },
                                        { idx: 1, label: "Giao diện" },
                                        { idx: 2, label: "Prompt" },
                                        { idx: 3, label: "Bảo mật" }
                                    ]

                                    Rectangle {
                                        required property var modelData
                                        property bool active: root.settingsStep === modelData.idx
                                        Layout.fillWidth: true
                                        Layout.fillHeight: true
                                        radius: 8
                                        color: active
                                            ? root.segmentActiveBg
                                            : (tabMouse.containsMouse ? root.surfaceHover : "transparent")
                                        border.width: active ? 1 : 0
                                        border.color: root.borderSubtle

                                        Behavior on color { ColorAnimation { duration: 130 } }

                                        Text {
                                            anchors.centerIn: parent
                                            text: modelData.label
                                            font.pixelSize: 12
                                            font.family: "Noto Sans"
                                            font.weight: active ? Font.DemiBold : Font.Normal
                                            color: active ? root.textPrimary : root.textMuted
                                        }

                                        MouseArea {
                                            id: tabMouse
                                            anchors.fill: parent
                                            hoverEnabled: true
                                            cursorShape: Qt.PointingHandCursor
                                            onClicked: root.settingsStep = modelData.idx
                                        }
                                    }
                                }
                            }
                        }

                        // Nội dung từng Tab
                        Item {
                            Layout.fillWidth: true
                            Layout.fillHeight: true

                            // ── TAB 0: KIỂM TRA HỆ THỐNG ──
                            ColumnLayout {
                                anchors.fill: parent
                                visible: root.settingsStep === 0
                                spacing: 8

                                Repeater {
                                    model: [
                                        {
                                            ok: !!root.systemChecks.mic_ok,
                                            title: "Micro thu âm (PipeWire / ALSA)",
                                            detail: root.systemChecks.mic_ok ? "Đã nhận nguồn thu mặc định" : "Kiểm tra lại micro đầu vào"
                                        },
                                        {
                                            ok: !!root.systemChecks.tts_ok,
                                            title: "Giọng đọc ngoại tuyến (Piper TTS)",
                                            detail: root.systemChecks.tts_ok ? "Sẵn sàng phát âm thanh tiếng Việt" : "Chạy ./setup.sh để cài Piper TTS"
                                        },
                                        {
                                            ok: !!root.systemChecks.ollama_ok,
                                            title: "Mô hình suy luận cục bộ (Ollama)",
                                            detail: root.systemChecks.ollama_ok
                                                ? ("Đang kết nối (" + (root.systemChecks.ollama_model || "qwen3.8:2b") + ")")
                                                : "Chưa chạy Ollama tại localhost:11434"
                                        },
                                        {
                                            ok: !!root.systemChecks.whisper_gpu,
                                            title: "Nhận diện giọng nói (Whisper.cpp)",
                                            detail: root.systemChecks.whisper_gpu ? "Tăng tốc GPU Vulkan đang bật" : "Đang chạy ở chế độ CPU"
                                        }
                                    ]

                                    Rectangle {
                                        required property var modelData
                                        Layout.fillWidth: true
                                        Layout.preferredHeight: 50
                                        radius: 12
                                        color: root.surfaceButton
                                        border.width: 1
                                        border.color: root.borderControl

                                        RowLayout {
                                            anchors.fill: parent
                                            anchors.leftMargin: 12
                                            anchors.rightMargin: 12
                                            spacing: 11

                                            Rectangle {
                                                width: 22
                                                height: 22
                                                radius: 11
                                                color: modelData.ok ? root.enrollBg : (root.isDark ? "#78350f" : "#fef3c7")

                                                Text {
                                                    anchors.centerIn: parent
                                                    text: modelData.ok ? "✓" : "!"
                                                    font.pixelSize: 12
                                                    font.weight: Font.Bold
                                                    color: modelData.ok ? root.enrollText : (root.isDark ? "#fbbf24" : "#d97706")
                                                }
                                            }

                                            ColumnLayout {
                                                Layout.fillWidth: true
                                                spacing: 2

                                                Text {
                                                    text: modelData.title
                                                    font.pixelSize: 13
                                                    font.family: "Noto Sans"
                                                    font.weight: Font.Medium
                                                    color: root.textPrimary
                                                }
                                                Text {
                                                    text: modelData.detail
                                                    font.pixelSize: 11
                                                    font.family: "Noto Sans"
                                                    color: root.textMuted
                                                    elide: Text.ElideRight
                                                    Layout.fillWidth: true
                                                }
                                            }
                                        }
                                    }
                                }

                                Item { Layout.fillHeight: true }
                            }

                            // ── TAB 1: THEME & GIỌNG ĐỌC + TỐC ĐỘ ──
                            ColumnLayout {
                                anchors.fill: parent
                                visible: root.settingsStep === 1
                                spacing: 9

                                Text {
                                    text: "Giao diện hiển thị"
                                    font.pixelSize: 12
                                    font.family: "Noto Sans"
                                    font.weight: Font.Medium
                                    color: root.textSecondary
                                }

                                // Theme Segmented Control
                                Rectangle {
                                    Layout.fillWidth: true
                                    Layout.preferredHeight: 36
                                    radius: 10
                                    color: root.segmentTrackBg
                                    border.width: 1
                                    border.color: root.borderControl

                                    RowLayout {
                                        anchors.fill: parent
                                        anchors.margins: 3
                                        spacing: 4

                                        Repeater {
                                            model: [
                                                { id: "auto", label: "Tự động" },
                                                { id: "light", label: "Sáng" },
                                                { id: "dark", label: "Tối" }
                                            ]

                                            Rectangle {
                                                required property var modelData
                                                property bool selected: root.themeMode === modelData.id
                                                Layout.fillWidth: true
                                                Layout.fillHeight: true
                                                radius: 7
                                                color: selected
                                                    ? root.selectedBg
                                                    : (themeItemMouse.containsMouse ? root.surfaceHover : "transparent")
                                                border.width: selected ? 1 : 0
                                                border.color: root.selectedBorder

                                                Behavior on color { ColorAnimation { duration: 130 } }

                                                Row {
                                                    anchors.centerIn: parent
                                                    spacing: 6

                                                    // Mini vector theme icon
                                                    Rectangle {
                                                        width: 10
                                                        height: 10
                                                        radius: 5
                                                        anchors.verticalCenter: parent.verticalCenter
                                                        color: modelData.id === "light"
                                                            ? "#f59e0b"
                                                            : (modelData.id === "dark" ? "#3b82f6" : "transparent")
                                                        border.width: modelData.id === "auto" ? 1.5 : 0
                                                        border.color: selected ? root.selectedText : root.textMuted

                                                        Rectangle {
                                                            visible: modelData.id === "auto"
                                                            anchors.left: parent.left
                                                            anchors.top: parent.top
                                                            anchors.bottom: parent.bottom
                                                            width: 5
                                                            radius: 4
                                                            color: selected ? root.selectedText : root.textMuted
                                                        }
                                                    }

                                                    Text {
                                                        text: modelData.label
                                                        font.pixelSize: 12
                                                        font.family: "Noto Sans"
                                                        font.weight: selected ? Font.DemiBold : Font.Normal
                                                        color: selected ? root.selectedText : root.textMuted
                                                        anchors.verticalCenter: parent.verticalCenter
                                                    }
                                                }

                                                MouseArea {
                                                    id: themeItemMouse
                                                    anchors.fill: parent
                                                    hoverEnabled: true
                                                    cursorShape: Qt.PointingHandCursor
                                                    onClicked: root.setThemeModeExplicit(modelData.id)
                                                }
                                            }
                                        }
                                    }
                                }

                                RowLayout {
                                    Layout.fillWidth: true
                                    Layout.topMargin: 2

                                    Text {
                                        Layout.fillWidth: true
                                        text: "Giọng đọc tiếng Việt"
                                        font.pixelSize: 12
                                        font.family: "Noto Sans"
                                        font.weight: Font.Medium
                                        color: root.textSecondary
                                    }

                                    Rectangle {
                                        Layout.preferredWidth: previewVoiceRow.implicitWidth + 18
                                        Layout.preferredHeight: 26
                                        radius: 13
                                        color: previewMouse.containsMouse ? root.selectedBg : root.surfaceButton
                                        border.width: 1
                                        border.color: previewMouse.containsMouse ? root.selectedBorder : root.borderControl

                                        Behavior on color { ColorAnimation { duration: 130 } }

                                        Row {
                                            id: previewVoiceRow
                                            anchors.centerIn: parent
                                            spacing: 5

                                            Text {
                                                text: "▶"
                                                font.pixelSize: 9
                                                color: "#3b82f6"
                                                anchors.verticalCenter: parent.verticalCenter
                                            }
                                            Text {
                                                text: "Nghe thử"
                                                font.pixelSize: 11
                                                font.family: "Noto Sans"
                                                font.weight: Font.Medium
                                                color: root.textPrimary
                                                anchors.verticalCenter: parent.verticalCenter
                                            }
                                        }

                                        MouseArea {
                                            id: previewMouse
                                            anchors.fill: parent
                                            hoverEnabled: true
                                            cursorShape: Qt.PointingHandCursor
                                            onClicked: root.previewVoiceSpeech()
                                        }
                                    }
                                }

                                // 2-column symmetrical grid cho các giọng đọc
                                GridLayout {
                                    Layout.fillWidth: true
                                    columns: 2
                                    columnSpacing: 8
                                    rowSpacing: 6

                                    Repeater {
                                        model: root.voiceOptions

                                        Rectangle {
                                            required property var modelData
                                            property bool selected: root.activeVoiceId === modelData.id
                                            property string cleanName: (modelData.name || "").replace(/\s*\((?:Nữ|Nam)\)\s*$/i, "")
                                            property string genderTag: (modelData.name || "").indexOf("(Nam)") >= 0 ? "Nam" : "Nữ"
                                            Layout.fillWidth: true
                                            Layout.preferredHeight: 30
                                            radius: 9
                                            color: selected
                                                ? root.selectedBg
                                                : (voiceMouse.containsMouse ? root.surfaceHover : root.surfaceButton)
                                            border.width: 1
                                            border.color: selected
                                                ? root.selectedBorder
                                                : (voiceMouse.containsMouse ? root.borderControlHover : root.borderControl)

                                            Behavior on color { ColorAnimation { duration: 130 } }

                                            RowLayout {
                                                anchors.fill: parent
                                                anchors.leftMargin: 10
                                                anchors.rightMargin: 10
                                                spacing: 6

                                                Rectangle {
                                                    width: 6
                                                    height: 6
                                                    radius: 3
                                                    color: selected ? "#3b82f6" : root.textDim
                                                }

                                                Text {
                                                    Layout.fillWidth: true
                                                    text: cleanName
                                                    font.pixelSize: 12
                                                    font.family: "Noto Sans"
                                                    font.weight: selected ? Font.DemiBold : Font.Normal
                                                    color: selected ? root.selectedText : root.textPrimary
                                                    elide: Text.ElideRight
                                                }

                                                Text {
                                                    text: genderTag
                                                    font.pixelSize: 10
                                                    font.family: "Noto Sans"
                                                    color: selected ? root.selectedText : root.textDim
                                                    opacity: 0.8
                                                }
                                            }

                                            MouseArea {
                                                id: voiceMouse
                                                anchors.fill: parent
                                                hoverEnabled: true
                                                cursorShape: Qt.PointingHandCursor
                                                onClicked: root.selectVoiceProfile(modelData.id)
                                            }
                                        }
                                    }
                                }

                                Text {
                                    Layout.topMargin: 2
                                    text: "Tốc độ đọc"
                                    font.pixelSize: 12
                                    font.family: "Noto Sans"
                                    font.weight: Font.Medium
                                    color: root.textSecondary
                                }

                                // Speed Segmented Control
                                Rectangle {
                                    Layout.fillWidth: true
                                    Layout.preferredHeight: 34
                                    radius: 10
                                    color: root.segmentTrackBg
                                    border.width: 1
                                    border.color: root.borderControl

                                    RowLayout {
                                        anchors.fill: parent
                                        anchors.margins: 3
                                        spacing: 4

                                        Repeater {
                                            model: [
                                                { val: 0.95, label: "Chậm · 0.95x" },
                                                { val: 1.15, label: "Vừa · 1.15x" },
                                                { val: 1.35, label: "Nhanh · 1.35x" }
                                            ]

                                            Rectangle {
                                                required property var modelData
                                                property bool selected: Math.abs(root.activeVoiceSpeed - modelData.val) < 0.08
                                                Layout.fillWidth: true
                                                Layout.fillHeight: true
                                                radius: 7
                                                color: selected
                                                    ? root.selectedBg
                                                    : (speedMouse.containsMouse ? root.surfaceHover : "transparent")
                                                border.width: selected ? 1 : 0
                                                border.color: root.selectedBorder

                                                Behavior on color { ColorAnimation { duration: 130 } }

                                                Text {
                                                    anchors.centerIn: parent
                                                    text: modelData.label
                                                    font.pixelSize: 12
                                                    font.family: "Noto Sans"
                                                    font.weight: selected ? Font.DemiBold : Font.Normal
                                                    color: selected ? root.selectedText : root.textMuted
                                                }

                                                MouseArea {
                                                    id: speedMouse
                                                    anchors.fill: parent
                                                    hoverEnabled: true
                                                    cursorShape: Qt.PointingHandCursor
                                                    onClicked: root.selectVoiceSpeed(modelData.val)
                                                }
                                            }
                                        }
                                    }
                                }

                                Item { Layout.fillHeight: true }
                            }

                            // ── TAB 2: FILE SYSTEM PROMPT ──
                            ColumnLayout {
                                anchors.fill: parent
                                visible: root.settingsStep === 2
                                spacing: 8

                                RowLayout {
                                    Layout.fillWidth: true

                                    Text {
                                        Layout.fillWidth: true
                                        text: "Tệp System Prompt (" + root.systemPromptPath + ")"
                                        font.pixelSize: 11
                                        font.family: "Noto Sans"
                                        color: root.textMuted
                                        elide: Text.ElideMiddle
                                    }
                                }

                                Rectangle {
                                    Layout.fillWidth: true
                                    Layout.fillHeight: true
                                    radius: 12
                                    color: root.segmentTrackBg
                                    border.width: 1
                                    border.color: systemPromptInput.activeFocus ? root.selectedBorder : root.borderControl
                                    clip: true

                                    Flickable {
                                        id: promptFlick
                                        anchors.fill: parent
                                        anchors.margins: 10
                                        contentWidth: width
                                        contentHeight: Math.max(height, systemPromptInput.implicitHeight + 8)
                                        clip: true
                                        boundsBehavior: Flickable.StopAtBounds

                                        TextEdit {
                                            id: systemPromptInput
                                            width: promptFlick.width
                                            text: root.systemPromptText
                                            color: root.textBody
                                            font.pixelSize: 12
                                            font.family: "Noto Sans"
                                            wrapMode: TextEdit.Wrap
                                            selectByMouse: true
                                            selectionColor: "#3b82f6"

                                            MouseArea {
                                                anchors.fill: parent
                                                cursorShape: Qt.IBeamCursor
                                                onPressed: (mouse) => {
                                                    systemPromptInput.forceActiveFocus();
                                                    root.requestWindowFocus();
                                                    mouse.accepted = false;
                                                }
                                            }
                                        }
                                    }
                                }

                                RowLayout {
                                    Layout.fillWidth: true
                                    spacing: 8

                                    Rectangle {
                                        Layout.preferredWidth: resetPromptLbl.implicitWidth + 20
                                        Layout.preferredHeight: 30
                                        radius: 10
                                        color: resetPromptMouse.containsMouse ? root.surfaceHover : root.surfaceButton
                                        border.width: 1
                                        border.color: root.borderControl

                                        Text {
                                            id: resetPromptLbl
                                            anchors.centerIn: parent
                                            text: "↺ Mặc định"
                                            font.pixelSize: 12
                                            font.family: "Noto Sans"
                                            color: root.textSecondary
                                        }

                                        MouseArea {
                                            id: resetPromptMouse
                                            anchors.fill: parent
                                            hoverEnabled: true
                                            cursorShape: Qt.PointingHandCursor
                                            onClicked: root.resetSystemPromptText()
                                        }
                                    }

                                    Item { Layout.fillWidth: true }

                                    Rectangle {
                                        Layout.preferredWidth: savePromptLbl.implicitWidth + 22
                                        Layout.preferredHeight: 30
                                        radius: 10
                                        color: savePromptMouse.containsMouse ? root.selectedBg : root.surfaceButton
                                        border.width: 1
                                        border.color: savePromptMouse.containsMouse ? root.selectedBorder : root.borderControl

                                        Text {
                                            id: savePromptLbl
                                            anchors.centerIn: parent
                                            text: "💾 Lưu System Prompt"
                                            font.pixelSize: 12
                                            font.family: "Noto Sans"
                                            font.weight: Font.Medium
                                            color: root.selectedText
                                        }

                                        MouseArea {
                                            id: savePromptMouse
                                            anchors.fill: parent
                                            hoverEnabled: true
                                            cursorShape: Qt.PointingHandCursor
                                            onClicked: root.saveSystemPromptText(systemPromptInput.text)
                                        }
                                    }
                                }
                            }

                            // ── TAB 3: BẢO MẬT GIỌNG & NGHE LIÊN TỤC ──
                            ColumnLayout {
                                anchors.fill: parent
                                visible: root.settingsStep === 3
                                spacing: 9

                                // Bật/tắt chế độ Không tự tắt khi im lặng
                                Rectangle {
                                    Layout.fillWidth: true
                                    Layout.preferredHeight: 54
                                    radius: 12
                                    color: root.surfaceButton
                                    border.width: 1
                                    border.color: root.alwaysListenFollowup ? root.selectedBorder : root.borderControl

                                    RowLayout {
                                        anchors.fill: parent
                                        anchors.leftMargin: 14
                                        anchors.rightMargin: 14
                                        spacing: 12

                                        ColumnLayout {
                                            Layout.fillWidth: true
                                            spacing: 2

                                            Text {
                                                text: "Giữ mic nghe liên tục"
                                                font.pixelSize: 13
                                                font.family: "Noto Sans"
                                                font.weight: Font.Medium
                                                color: root.textPrimary
                                            }
                                            Text {
                                                text: root.alwaysListenFollowup
                                                    ? "Không tự tắt sau 5.5s im lặng (chỉ dừng khi nói 'tạm biệt')"
                                                    : "Tự đóng phiên nghe nếu im lặng quá 5.5 giây"
                                                font.pixelSize: 11
                                                font.family: "Noto Sans"
                                                color: root.textMuted
                                                elide: Text.ElideRight
                                                Layout.fillWidth: true
                                            }
                                        }

                                        // Switch pill
                                        Rectangle {
                                            width: 42
                                            height: 24
                                            radius: 12
                                            color: root.alwaysListenFollowup ? "#3b82f6" : root.segmentTrackBg
                                            border.width: 1
                                            border.color: root.alwaysListenFollowup ? "#3b82f6" : root.borderControl

                                            Behavior on color { ColorAnimation { duration: 150 } }

                                            Rectangle {
                                                width: 18
                                                height: 18
                                                radius: 9
                                                y: 2
                                                x: root.alwaysListenFollowup ? 21 : 3
                                                color: "#ffffff"

                                                Behavior on x { NumberAnimation { duration: 150; easing.type: Easing.OutCubic } }
                                            }

                                            MouseArea {
                                                anchors.fill: parent
                                                cursorShape: Qt.PointingHandCursor
                                                onClicked: root.toggleAlwaysListenFollowup()
                                            }
                                        }
                                    }
                                }

                                Rectangle {
                                    Layout.fillWidth: true
                                    Layout.preferredHeight: 74
                                    radius: 12
                                    color: root.ownerEnrolled ? root.enrollBg : root.surfaceButton
                                    border.width: 1
                                    border.color: root.ownerEnrolled ? "#10b981" : root.borderControl

                                    RowLayout {
                                        anchors.fill: parent
                                        anchors.leftMargin: 14
                                        anchors.rightMargin: 14
                                        spacing: 12

                                        ColumnLayout {
                                            Layout.fillWidth: true
                                            spacing: 3

                                            Text {
                                                text: root.ownerEnrolled
                                                    ? "✓ Đã xác minh giọng chủ nhân"
                                                    : "Chưa đăng ký giọng chủ nhân"
                                                font.pixelSize: 13
                                                font.family: "Noto Sans"
                                                font.weight: Font.DemiBold
                                                color: root.ownerEnrolled ? root.enrollText : root.textPrimary
                                            }
                                            Text {
                                                text: "Gọi 'Alexa' 5 lần ở khoảng cách ngồi bình thường để trợ lý nhận đúng giọng của bạn."
                                                font.pixelSize: 11
                                                font.family: "Noto Sans"
                                                color: root.textMuted
                                                wrapMode: Text.WordWrap
                                                Layout.fillWidth: true
                                            }
                                        }

                                        Rectangle {
                                            Layout.preferredWidth: startEnrollTxt.implicitWidth + 20
                                            Layout.preferredHeight: 32
                                            radius: 16
                                            color: startEnrollMouse.containsMouse ? "#059669" : "#10b981"

                                            Text {
                                                id: startEnrollTxt
                                                anchors.centerIn: parent
                                                text: root.ownerEnrolled ? "Đăng ký lại" : "Bắt đầu ngay"
                                                font.pixelSize: 12
                                                font.family: "Noto Sans"
                                                font.weight: Font.Medium
                                                color: "#ffffff"
                                            }

                                            MouseArea {
                                                id: startEnrollMouse
                                                anchors.fill: parent
                                                hoverEnabled: true
                                                cursorShape: Qt.PointingHandCursor
                                                onClicked: {
                                                    root.isSettingsMode = false;
                                                    root.startVoiceEnrollment();
                                                }
                                            }
                                        }
                                    }
                                }

                                Text {
                                    text: "Một số câu lệnh bạn có thể thử ngay:"
                                    font.pixelSize: 12
                                    font.family: "Noto Sans"
                                    font.weight: Font.Medium
                                    color: root.textSecondary
                                }

                                GridLayout {
                                    Layout.fillWidth: true
                                    columns: 2
                                    columnSpacing: 8
                                    rowSpacing: 8

                                    Repeater {
                                        model: [
                                            "\"Bây giờ là mấy giờ?\"",
                                            "\"Thông tin máy tính của tôi\"",
                                            "\"Đặt báo thức 5 phút\"",
                                            "\"Giao diện sáng / tối\""
                                        ]

                                        Rectangle {
                                            required property string modelData
                                            Layout.fillWidth: true
                                            Layout.preferredHeight: 34
                                            radius: 10
                                            color: root.surfaceButton
                                            border.width: 1
                                            border.color: root.borderControl

                                            Text {
                                                anchors.centerIn: parent
                                                text: modelData
                                                font.pixelSize: 12
                                                font.family: "Noto Sans"
                                                color: root.textSecondary
                                            }
                                        }
                                    }
                                }

                                Item { Layout.fillHeight: true }
                            }
                        }

                        // Footer điều hướng (Quay lại / Tiếp tục / Hoàn tất)
                        RowLayout {
                            Layout.fillWidth: true
                            spacing: 8

                            Rectangle {
                                Layout.preferredWidth: 88
                                Layout.preferredHeight: 32
                                radius: 16
                                visible: root.settingsStep > 0
                                color: backMouse.containsMouse ? root.surfaceHover : root.surfaceButton
                                border.width: 1
                                border.color: root.borderControl

                                Text {
                                    anchors.centerIn: parent
                                    text: "← Quay lại"
                                    font.pixelSize: 12
                                    font.family: "Noto Sans"
                                    color: root.textSecondary
                                }

                                MouseArea {
                                    id: backMouse
                                    anchors.fill: parent
                                    hoverEnabled: true
                                    cursorShape: Qt.PointingHandCursor
                                    onClicked: root.settingsStep = Math.max(0, root.settingsStep - 1)
                                }
                            }

                            Item { Layout.fillWidth: true }

                            Rectangle {
                                Layout.preferredWidth: nextBtnTxt.implicitWidth + 26
                                Layout.preferredHeight: 32
                                radius: 16
                                color: nextBtnMouse.containsMouse ? "#2563eb" : "#3b82f6"

                                Text {
                                    id: nextBtnTxt
                                    anchors.centerIn: parent
                                    text: root.settingsStep < 3
                                        ? "Tiếp tục →"
                                        : (root.isOnboardingFlow ? "Bắt đầu sử dụng" : "Hoàn tất")
                                    font.pixelSize: 12
                                    font.family: "Noto Sans"
                                    font.weight: Font.Medium
                                    color: "#ffffff"
                                }

                                MouseArea {
                                    id: nextBtnMouse
                                    anchors.fill: parent
                                    hoverEnabled: true
                                    cursorShape: Qt.PointingHandCursor
                                    onClicked: {
                                        if (root.settingsStep < 3) {
                                            root.settingsStep += 1;
                                        } else {
                                            root.closeSettingsOverlay(true);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // ==========================================================
            // COMPONENT 2: SLEEK CAPSULE PILL (430x44 -> 470x80 enroll -> 500x94 chat)
            // ==========================================================
            Item {
                id: pillContainer
                anchors.bottom: parent.bottom
                anchors.horizontalCenter: parent.horizontalCenter

                width: root.isTextMode ? 500 : (root.currentStatus === "enrolling" ? 470 : 430)
                height: root.isTextMode ? 94 : (root.currentStatus === "enrolling" ? 80 : 44)

                HoverHandler {
                    id: pillHover
                    onHoveredChanged: {
                        if (hovered) {
                            autoCollapseTimer.stop();
                            hideTimer.stop();
                        } else if (!root.isSettingsMode && !root.isTextMode && !textInput.activeFocus && textInput.text.trim().length === 0 && root.currentStatus === "idle") {
                            if (root.isLongAnswer && !root.isCardDismissed) {
                                autoCollapseTimer.interval = 900;
                                autoCollapseTimer.restart();
                            } else if (root.isVisible) {
                                hideTimer.restart();
                            }
                        }
                    }
                }

                Behavior on width {
                    NumberAnimation { duration: 220; easing.type: Easing.OutBack; easing.overshoot: 0.7 }
                }
                Behavior on height {
                    NumberAnimation { duration: 220; easing.type: Easing.OutBack; easing.overshoot: 0.7 }
                }

                // Viền bóng mảnh ôm khít bo góc
                Rectangle {
                    anchors.fill: parent
                    anchors.margins: -1
                    radius: root.isTextMode ? 21 : 23
                    color: "transparent"
                    border.width: 1
                    border.color: root.outerRingColor

                    Behavior on radius {
                        NumberAnimation { duration: 200 }
                    }
                }

                // Viền chính tối giản, đổi màu nhẹ theo trạng thái
                Rectangle {
                    id: mainBg
                    anchors.fill: parent
                    radius: root.isTextMode ? 20 : 22
                    color: root.surfaceBg
                    border.width: 1
                    border.color: {
                        if (root.currentStatus === "enrolling") return root.isDark ? "#10b981" : "#059669";
                        if (root.currentStatus === "listening") return root.isDark ? "#e11d74" : "#db2777";
                        if (root.currentStatus === "thinking") return root.isDark ? "#8b5cf6" : "#7c3aed";
                        if (root.currentStatus === "speaking") return root.isDark ? "#0ea5e9" : "#0284c7";
                        return root.borderSubtle;
                    }
                    clip: true

                    Behavior on color { ColorAnimation { duration: 180 } }

                    Behavior on radius {
                        NumberAnimation { duration: 200 }
                    }
                    Behavior on border.color {
                        ColorAnimation { duration: 220 }
                    }

                    // Viền phản sáng kính mờ phía cạnh trên
                    Rectangle {
                        anchors.top: parent.top
                        anchors.left: parent.left
                        anchors.right: parent.right
                        anchors.leftMargin: 18
                        anchors.rightMargin: 18
                        height: 1
                        color: root.glassHighlight
                    }

                    // Chuột phải ẩn nhanh
                    MouseArea {
                        anchors.fill: parent
                        acceptedButtons: Qt.RightButton
                        cursorShape: Qt.PointingHandCursor
                        onClicked: {
                            root.currentStatus = "idle";
                            root.closeChat();
                        }
                    }

                    // ==========================================================
                    // VIEW 1: SLIM VOICE CAPSULE (430x44)
                    // ==========================================================
                    Item {
                        id: pillView
                        anchors.fill: parent
                        anchors.leftMargin: 12
                        anchors.rightMargin: 10
                        visible: opacity > 0.01
                        opacity: (root.isTextMode || root.currentStatus === "enrolling") ? 0.0 : 1.0

                        Behavior on opacity {
                            NumberAnimation { duration: 150; easing.type: Easing.OutCubic }
                        }

                        RowLayout {
                            anchors.fill: parent
                            spacing: 10

                            // Camera vector nhỏ gọn
                            Item {
                                Layout.preferredWidth: 28
                                Layout.preferredHeight: 28
                                Layout.alignment: Qt.AlignVCenter

                                Rectangle {
                                    anchors.fill: parent
                                    radius: 14
                                    color: camMouse.containsMouse ? root.surfaceActionHover : "transparent"

                                    Rectangle {
                                        anchors.centerIn: parent
                                        width: 16
                                        height: 12
                                        radius: 2.5
                                        color: "transparent"
                                        border.width: 1.4
                                        border.color: camMouse.containsMouse ? root.textPrimary : root.textMuted

                                        Rectangle {
                                            anchors.centerIn: parent
                                            width: 5
                                            height: 5
                                            radius: 2.5
                                            color: "transparent"
                                            border.width: 1.3
                                            border.color: camMouse.containsMouse ? root.textPrimary : root.textMuted
                                        }

                                        Rectangle {
                                            x: 2.5
                                            y: -2.5
                                            width: 4
                                            height: 2
                                            radius: 0.8
                                            color: camMouse.containsMouse ? root.textPrimary : root.textMuted
                                        }
                                    }
                                }

                                MouseArea {
                                    id: camMouse
                                    anchors.fill: parent
                                    hoverEnabled: true
                                    cursorShape: Qt.PointingHandCursor
                                    onClicked: root.takeScreenshot()
                                }
                            }

                            // Văn bản trạng thái giữa thanh
                            Item {
                                Layout.fillWidth: true
                                Layout.fillHeight: true

                                MouseArea {
                                    anchors.fill: parent
                                    cursorShape: Qt.PointingHandCursor
                                    onClicked: {
                                        if (root.currentStatus === "listening") {
                                            if (cmdRunner.running) cmdRunner.running = false;
                                            cmdRunner.commandList = [root.assistantBin, "--stop"];
                                            cmdRunner.running = true;
                                        }
                                        root.isTextMode = true;
                                        textInput.forceActiveFocus();
                                        root.requestWindowFocus();
                                    }
                                }

                                Text {
                                    anchors.verticalCenter: parent.verticalCenter
                                    width: parent.width
                                    text: {
                                        if (root.toastMessage) return root.toastMessage;
                                        if (root.isLongAnswer && root.currentStatus === "speaking") return "Đang trả lời...";
                                        if (root.statusText && root.statusText.length > 0) return root.statusText.replace(/\s+/g, " ").trim();
                                        if (root.currentStatus === "listening") return "Đang nghe...";
                                        if (root.currentStatus === "thinking") return "Đang nghĩ...";
                                        if (root.currentStatus === "speaking") return "Đang trả lời...";
                                        return "Sẵn sàng";
                                    }
                                    color: (root.currentStatus === "idle" && !root.statusText) ? root.textMuted : root.textPrimary
                                    font.pixelSize: 14
                                    font.family: "Noto Sans"
                                    font.weight: Font.Medium
                                    elide: Text.ElideRight
                                    maximumLineCount: 1
                                }
                            }

                            // 4 thanh sóng mảnh (chỉ 1 animation khi hoạt động, không xung đột Behavior)
                            Row {
                                Layout.alignment: Qt.AlignVCenter
                                spacing: 3

                                Repeater {
                                    model: [
                                        { color: "#818cf8", baseH: 7,  activeH: 16, dur: 240 },
                                        { color: "#c084fc", baseH: 12, activeH: 22, dur: 280 },
                                        { color: "#f472b6", baseH: 15, activeH: 19, dur: 260 },
                                        { color: "#38bdf8", baseH: 9,  activeH: 15, dur: 300 }
                                    ]

                                    Rectangle {
                                        id: waveBar
                                        required property var modelData
                                        required property int index
                                        property bool animating: root.currentStatus === "listening" || root.currentStatus === "speaking"
                                        width: 3
                                        radius: 1.5
                                        height: modelData.baseH
                                        color: modelData.color
                                        anchors.verticalCenter: parent ? parent.verticalCenter : undefined
                                        opacity: animating ? 0.95 : 0.45

                                        Behavior on opacity {
                                            NumberAnimation { duration: 180 }
                                        }

                                        onAnimatingChanged: {
                                            if (!animating) {
                                                height = modelData.baseH;
                                            }
                                        }

                                        SequentialAnimation on height {
                                            running: waveBar.animating
                                            loops: Animation.Infinite
                                            PauseAnimation { duration: waveBar.index * 55 }
                                            NumberAnimation { to: waveBar.modelData.activeH; duration: waveBar.modelData.dur; easing.type: Easing.InOutSine }
                                            NumberAnimation { to: 5; duration: waveBar.modelData.dur - 30; easing.type: Easing.InOutSine }
                                        }
                                    }
                                }
                            }

                            // Nút Dừng & Hỏi lại (chỉ hiện khi đang nghĩ / nói)
                            Item {
                                Layout.preferredWidth: 26
                                Layout.preferredHeight: 26
                                Layout.alignment: Qt.AlignVCenter
                                visible: root.currentStatus === "thinking" || root.currentStatus === "speaking"

                                Rectangle {
                                    anchors.fill: parent
                                    radius: 13
                                    color: stopMouse.containsMouse ? root.stopBgHover : root.stopBg
                                    border.width: 1
                                    border.color: root.isDark ? "#ccef4444" : "#99dc2626"

                                    Rectangle {
                                        anchors.centerIn: parent
                                        width: 8
                                        height: 8
                                        radius: 1.5
                                        color: root.stopText
                                    }
                                }

                                MouseArea {
                                    id: stopMouse
                                    anchors.fill: parent
                                    hoverEnabled: true
                                    cursorShape: Qt.PointingHandCursor
                                    onClicked: root.interruptAndListen()
                                }
                            }

                            // Nút chuyển sang chế độ gõ (+)
                            Item {
                                Layout.preferredWidth: 26
                                Layout.preferredHeight: 26
                                Layout.alignment: Qt.AlignVCenter

                                Rectangle {
                                    anchors.fill: parent
                                    radius: 13
                                    color: plusMouse.containsMouse ? root.surfaceHover : "transparent"
                                    border.width: 1
                                    border.color: plusMouse.containsMouse ? root.borderControlHover : root.borderControl

                                    Text {
                                        anchors.centerIn: parent
                                        text: "+"
                                        font.pixelSize: 16
                                        font.family: "Noto Sans"
                                        color: plusMouse.containsMouse ? root.textPrimary : root.textSecondary
                                        y: -1
                                    }
                                }

                                MouseArea {
                                    id: plusMouse
                                    anchors.fill: parent
                                    hoverEnabled: true
                                    cursorShape: Qt.PointingHandCursor
                                    onClicked: {
                                        if (root.currentStatus === "listening") {
                                            if (cmdRunner.running) cmdRunner.running = false;
                                            cmdRunner.commandList = [root.assistantBin, "--stop"];
                                            cmdRunner.running = true;
                                        }
                                        root.isTextMode = true;
                                        textInput.forceActiveFocus();
                                        root.requestWindowFocus();
                                    }
                                }
                            }
                        }
                    }

                    // ==========================================================
                    // VIEW 2: COMPACT TEXT INPUT MODE (500x94)
                    // ==========================================================
                    Item {
                        id: textModeView
                        anchors.fill: parent
                        anchors.leftMargin: 14
                        anchors.rightMargin: 12
                        anchors.topMargin: 10
                        anchors.bottomMargin: 10
                        visible: opacity > 0.01
                        opacity: root.isTextMode ? 1.0 : 0.0

                        Behavior on opacity {
                            NumberAnimation { duration: 150; easing.type: Easing.OutCubic }
                        }

                        ColumnLayout {
                            anchors.fill: parent
                            spacing: 6

                            Item {
                                Layout.fillWidth: true
                                Layout.fillHeight: true

                                TextInput {
                                    id: textInput
                                    anchors.fill: parent
                                    anchors.leftMargin: 2
                                    anchors.rightMargin: 2
                                    verticalAlignment: TextInput.AlignVCenter
                                    color: root.textPrimary
                                    font.pixelSize: 14
                                    font.family: "Noto Sans"
                                    selectionColor: "#3b82f6"
                                    cursorVisible: true
                                    focus: root.isTextMode
                                    activeFocusOnPress: true

                                    MouseArea {
                                        anchors.fill: parent
                                        cursorShape: Qt.IBeamCursor
                                        onPressed: (mouse) => {
                                            textInput.forceActiveFocus();
                                            root.requestWindowFocus();
                                            mouse.accepted = false;
                                        }
                                    }

                                    Text {
                                        anchors.verticalCenter: parent.verticalCenter
                                        width: parent.width
                                        text: "Nhập câu hỏi hoặc yêu cầu..."
                                        color: "#64748b"
                                        font.pixelSize: 14
                                        font.family: "Noto Sans"
                                        visible: !textInput.text && !textInput.inputMethodComposing
                                    }

                                    onActiveFocusChanged: {
                                        if (activeFocus) {
                                            if (textInput.text.trim().length > 0 || root.userIsTyping) {
                                                autoCollapseTimer.stop();
                                                hideTimer.stop();
                                            }
                                        } else if (textInput.text.trim().length === 0 && !root.isLongAnswer) {
                                            autoCollapseTimer.interval = 6000;
                                            autoCollapseTimer.restart();
                                        }
                                    }

                                    onTextChanged: {
                                        if (textInput.text.trim().length > 0 || textInput.inputMethodComposing) {
                                            root.userIsTyping = true;
                                            autoCollapseTimer.stop();
                                            hideTimer.stop();
                                        } else {
                                            root.userIsTyping = false;
                                            if (root.currentStatus === "idle" || root.currentStatus === "listening") {
                                                autoCollapseTimer.interval = 6000;
                                                autoCollapseTimer.restart();
                                            }
                                        }
                                    }

                                    Keys.onReturnPressed: {
                                        if (textInput.text.trim().length > 0) {
                                            root.sendTextQuery(textInput.text, root.isDeepThinking);
                                            textInput.text = "";
                                        }
                                    }

                                    Keys.onEscapePressed: root.closeChat()

                                    Keys.onPressed: (event) => {
                                        if (event.key === Qt.Key_L && (event.modifiers & Qt.ControlModifier)) {
                                            textInput.text = "";
                                            event.accepted = true;
                                        }
                                    }
                                }
                            }

                            RowLayout {
                                Layout.fillWidth: true
                                Layout.preferredHeight: 30
                                spacing: 8

                                // Nút bật/tắt Suy luận sâu
                                Rectangle {
                                    Layout.preferredHeight: 28
                                    Layout.preferredWidth: deepRow.implicitWidth + 18
                                    radius: 14
                                    color: root.isDeepThinking ? root.deepBg : root.surfaceButton
                                    border.width: 1
                                    border.color: root.isDeepThinking ? root.deepBorder : (deepMouse.containsMouse ? root.borderControlHover : root.borderControl)

                                    Behavior on color { ColorAnimation { duration: 150 } }

                                    Row {
                                        id: deepRow
                                        anchors.centerIn: parent
                                        spacing: 5

                                        Rectangle {
                                            width: 6
                                            height: 6
                                            radius: 3
                                            anchors.verticalCenter: parent.verticalCenter
                                            color: root.isDeepThinking ? root.deepDot : root.textDim
                                        }

                                        Text {
                                            text: "Suy luận sâu"
                                            font.pixelSize: 12
                                            font.family: "Noto Sans"
                                            font.weight: root.isDeepThinking ? Font.Medium : Font.Normal
                                            color: root.isDeepThinking ? root.deepText : root.textMuted
                                        }
                                    }

                                    MouseArea {
                                        id: deepMouse
                                        anchors.fill: parent
                                        hoverEnabled: true
                                        cursorShape: Qt.PointingHandCursor
                                        onClicked: root.isDeepThinking = !root.isDeepThinking
                                    }
                                }

                                // Chụp màn hình nhanh (vector)
                                Rectangle {
                                    Layout.preferredHeight: 28
                                    Layout.preferredWidth: 28
                                    radius: 14
                                    color: snapMouse.containsMouse ? root.surfaceHover : root.surfaceButton
                                    border.width: 1
                                    border.color: snapMouse.containsMouse ? root.borderControlHover : root.borderControl

                                    Rectangle {
                                        anchors.centerIn: parent
                                        width: 13
                                        height: 10
                                        radius: 2
                                        color: "transparent"
                                        border.width: 1.3
                                        border.color: snapMouse.containsMouse ? root.textPrimary : root.textMuted

                                        Rectangle {
                                            anchors.centerIn: parent
                                            width: 4
                                            height: 4
                                            radius: 2
                                            color: "transparent"
                                            border.width: 1.2
                                            border.color: snapMouse.containsMouse ? root.textPrimary : root.textMuted
                                        }
                                    }

                                    MouseArea {
                                        id: snapMouse
                                        anchors.fill: parent
                                        hoverEnabled: true
                                        cursorShape: Qt.PointingHandCursor
                                        onClicked: root.takeScreenshot()
                                    }
                                }

                                // Đăng ký / cập nhật giọng chủ nhân (5 lần Alexa)
                                Rectangle {
                                    Layout.preferredHeight: 28
                                    Layout.preferredWidth: enrollBtnRow.implicitWidth + 16
                                    radius: 14
                                    color: enrollBtnMouse.containsMouse
                                        ? (root.ownerEnrolled ? root.enrollBgHover : root.surfaceHover)
                                        : (root.ownerEnrolled ? root.enrollBg : root.surfaceButton)
                                    border.width: 1
                                    border.color: root.ownerEnrolled ? "#10b981" : (enrollBtnMouse.containsMouse ? root.borderControlHover : root.borderControl)

                                    Row {
                                        id: enrollBtnRow
                                        anchors.centerIn: parent
                                        spacing: 5

                                        Rectangle {
                                            width: 6
                                            height: 6
                                            radius: 3
                                            anchors.verticalCenter: parent.verticalCenter
                                            color: root.ownerEnrolled ? (root.isDark ? "#34d399" : "#059669") : root.textMuted
                                        }

                                        Text {
                                            text: root.ownerEnrolled ? "Giọng chủ nhân" : "Đăng ký giọng"
                                            font.pixelSize: 12
                                            font.family: "Noto Sans"
                                            font.weight: root.ownerEnrolled ? Font.Medium : Font.Normal
                                            color: root.ownerEnrolled ? root.enrollText : root.textMuted
                                        }
                                    }

                                    MouseArea {
                                        id: enrollBtnMouse
                                        anchors.fill: parent
                                        hoverEnabled: true
                                        cursorShape: Qt.PointingHandCursor
                                        onClicked: root.startVoiceEnrollment()
                                    }
                                }

                                // Nút chuyển theme Sáng / Tối / Tự động
                                Rectangle {
                                    Layout.preferredHeight: 28
                                    Layout.preferredWidth: themeChipRow.implicitWidth + 14
                                    radius: 14
                                    color: themeChipMouse.containsMouse ? root.surfaceHover : root.surfaceButton
                                    border.width: 1
                                    border.color: themeChipMouse.containsMouse ? root.borderControlHover : root.borderControl

                                    Row {
                                        id: themeChipRow
                                        anchors.centerIn: parent
                                        spacing: 4

                                        Text {
                                            text: root.themeMode === "light" ? "☀" : (root.themeMode === "dark" ? "☾" : "◐")
                                            font.pixelSize: 11
                                            font.family: "Noto Sans"
                                            color: root.textPrimary
                                            anchors.verticalCenter: parent.verticalCenter
                                        }

                                        Text {
                                            text: root.themeMode === "light" ? "Sáng" : (root.themeMode === "dark" ? "Tối" : "Tự động")
                                            font.pixelSize: 11
                                            font.family: "Noto Sans"
                                            color: root.textMuted
                                            anchors.verticalCenter: parent.verticalCenter
                                        }
                                    }

                                    MouseArea {
                                        id: themeChipMouse
                                        anchors.fill: parent
                                        hoverEnabled: true
                                        cursorShape: Qt.PointingHandCursor
                                        onClicked: root.cycleThemeMode()
                                    }
                                }

                                Item { Layout.fillWidth: true }

                                // Mở bảng Cài đặt / Tinh chỉnh nhanh
                                Rectangle {
                                    Layout.preferredWidth: 26
                                    Layout.preferredHeight: 26
                                    radius: 13
                                    color: openGearMouse.containsMouse ? root.surfaceHover : "transparent"

                                    Text {
                                        anchors.centerIn: parent
                                        text: "⚙"
                                        font.pixelSize: 13
                                        font.family: "Noto Sans"
                                        color: openGearMouse.containsMouse ? root.textPrimary : root.textMuted
                                    }

                                    MouseArea {
                                        id: openGearMouse
                                        anchors.fill: parent
                                        hoverEnabled: true
                                        cursorShape: Qt.PointingHandCursor
                                        onClicked: root.openSettingsOverlay(false)
                                    }
                                }

                                // Đóng ô nhập
                                Rectangle {
                                    Layout.preferredWidth: 26
                                    Layout.preferredHeight: 26
                                    radius: 13
                                    color: closeMouse.containsMouse ? root.surfaceHover : "transparent"

                                    Text {
                                        anchors.centerIn: parent
                                        text: "✕"
                                        font.pixelSize: 12
                                        font.family: "Noto Sans"
                                        color: closeMouse.containsMouse ? root.textPrimary : root.textDim
                                    }

                                    MouseArea {
                                        id: closeMouse
                                        anchors.fill: parent
                                        hoverEnabled: true
                                        cursorShape: Qt.PointingHandCursor
                                        onClicked: root.closeChat()
                                    }
                                }

                                // Nút Gửi
                                Rectangle {
                                    id: sendBtn
                                    Layout.preferredWidth: 28
                                    Layout.preferredHeight: 28
                                    radius: 14
                                    property bool canSend: textInput.text.trim().length > 0
                                    color: canSend ? (sendMouse.containsMouse ? "#2563eb" : "#3b82f6") : root.sendDisabledBg

                                    Behavior on color { ColorAnimation { duration: 150 } }

                                    Text {
                                        anchors.centerIn: parent
                                        text: "↑"
                                        font.pixelSize: 15
                                        font.family: "Noto Sans"
                                        font.weight: Font.Bold
                                        color: sendBtn.canSend ? "#ffffff" : root.textDim
                                    }

                                    MouseArea {
                                        id: sendMouse
                                        anchors.fill: parent
                                        hoverEnabled: true
                                        cursorShape: sendBtn.canSend ? Qt.PointingHandCursor : Qt.ArrowCursor
                                        onClicked: {
                                            if (textInput.text.trim().length > 0) {
                                                root.sendTextQuery(textInput.text, root.isDeepThinking);
                                                textInput.text = "";
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }

                    // ==========================================================
                    // VIEW 3: VOICE ENROLLMENT WIZARD (5 LẦN GỌI ALEXA)
                    // ==========================================================
                    Item {
                        id: enrollView
                        anchors.fill: parent
                        anchors.leftMargin: 15
                        anchors.rightMargin: 12
                        anchors.topMargin: 10
                        anchors.bottomMargin: 10
                        visible: opacity > 0.01
                        opacity: (!root.isTextMode && root.currentStatus === "enrolling") ? 1.0 : 0.0

                        Behavior on opacity {
                            NumberAnimation { duration: 150; easing.type: Easing.OutCubic }
                        }

                        ColumnLayout {
                            anchors.fill: parent
                            spacing: 4

                            RowLayout {
                                Layout.fillWidth: true
                                spacing: 8

                                Rectangle {
                                    width: 8
                                    height: 8
                                    radius: 4
                                    color: "#34d399"
                                    Layout.alignment: Qt.AlignVCenter
                                }

                                Text {
                                    Layout.fillWidth: true
                                    text: root.statusText && root.statusText.length > 0 ? root.statusText : "Đăng ký giọng chủ nhân"
                                    color: root.textPrimary
                                    font.pixelSize: 14
                                    font.family: "Noto Sans"
                                    font.weight: Font.Medium
                                    elide: Text.ElideRight
                                }

                                Rectangle {
                                    Layout.preferredWidth: 22
                                    Layout.preferredHeight: 22
                                    radius: 11
                                    color: cancelEnrollMouse.containsMouse ? root.surfaceHover : "transparent"

                                    Text {
                                        anchors.centerIn: parent
                                        text: "✕"
                                        font.pixelSize: 11
                                        font.family: "Noto Sans"
                                        color: cancelEnrollMouse.containsMouse ? root.textPrimary : root.textDim
                                    }

                                    MouseArea {
                                        id: cancelEnrollMouse
                                        anchors.fill: parent
                                        hoverEnabled: true
                                        cursorShape: Qt.PointingHandCursor
                                        onClicked: root.cancelVoiceEnrollment()
                                    }
                                }
                            }

                            Text {
                                Layout.fillWidth: true
                                text: root.subText && root.subText.length > 0 ? root.subText : "Hãy gọi 'Alexa' rõ ràng ở khoảng cách ngồi bình thường"
                                color: root.textMuted
                                font.pixelSize: 12
                                font.family: "Noto Sans"
                                elide: Text.ElideRight
                            }

                            RowLayout {
                                Layout.fillWidth: true
                                Layout.topMargin: 2
                                spacing: 6

                                Repeater {
                                    model: Math.max(1, root.enrollTotal)

                                    Rectangle {
                                        required property int index
                                        property bool isDone: index < (root.enrollStep - 1)
                                        property bool isActive: index === (root.enrollStep - 1)

                                        Layout.fillWidth: true
                                        Layout.preferredHeight: 6
                                        radius: 3
                                        color: isDone ? "#10b981" : (isActive ? "#34d399" : root.borderControl)
                                        opacity: isActive ? 0.92 : (isDone ? 1.0 : 0.65)

                                        Behavior on color {
                                            ColorAnimation { duration: 180 }
                                        }
                                    }
                                }

                                Text {
                                    text: Math.min(root.enrollTotal, Math.max(0, root.enrollStep - 1)) + "/" + root.enrollTotal
                                    color: root.enrollText
                                    font.pixelSize: 11
                                    font.family: "Noto Sans"
                                    font.weight: Font.Medium
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
