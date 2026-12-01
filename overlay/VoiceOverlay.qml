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
        let home = Quickshell.env("HOME") || "/home/ngoctu";
        return home + "/.local/bin/ai-assistant-rs";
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

    // Bảng màu nhấn dịu nhẹ theo trạng thái
    readonly property color accentColor: {
        if (currentStatus === "enrolling") return "#34d399";
        if (currentStatus === "listening") return "#f472b6";
        if (currentStatus === "thinking") return "#a78bfa";
        if (currentStatus === "speaking") return "#38bdf8";
        return "#6366f1";
    }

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

            if (st === "chat") {
                if (!root.isTextMode) {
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
                root.isTextMode = false;
                root.userIsTyping = false;
                root.isCardDismissed = true;
                root.isLongAnswer = false;
                autoCollapseTimer.stop();
                hideTimer.stop();
                root.isVisible = true;
            } else if (st === "thinking" || st === "speaking") {
                if (!root.userIsTyping && textInput.text.trim().length === 0) {
                    root.isTextMode = false;
                }
                autoCollapseTimer.stop();
                hideTimer.stop();
                root.isVisible = true;
            } else if (st === "listening") {
                hideTimer.stop();
                autoCollapseTimer.stop();
                root.isVisible = true;
            } else if (st === "idle") {
                if (root.isTextMode) {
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
        implicitHeight: 560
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
            height: 516

            // Chỉ trượt nhẹ + mờ dần (không scale chữ -> hiển thị sắc nét tuyệt đối 60 FPS)
            opacity: root.isVisible ? 1.0 : 0.0
            property real slideY: root.isVisible ? 0.0 : 10.0

            transform: Translate {
                y: mainContent.slideY
            }

            Behavior on opacity {
                NumberAnimation { duration: 170; easing.type: Easing.OutCubic }
            }
            Behavior on slideY {
                NumberAnimation { duration: 190; easing.type: Easing.OutCubic }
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
                property real stableH: responseCard.shouldShowCard ? responseCard.targetHeight : 0
                x: responseCard.x - 10
                y: pillContainer.y - 10 - stableH - 10
                width: responseCard.shouldShowCard ? (responseCard.width + 20) : 0
                height: responseCard.shouldShowCard ? (stableH + 20) : 0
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
                        } else if (!root.isTextMode && !textInput.activeFocus && textInput.text.trim().length === 0 && root.currentStatus === "idle") {
                            if (root.isLongAnswer && !root.isCardDismissed) {
                                autoCollapseTimer.interval = 900;
                                autoCollapseTimer.restart();
                            } else if (root.isVisible) {
                                hideTimer.restart();
                            }
                        }
                    }
                }

                property bool shouldShowCard: !root.isCardDismissed && (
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
                    NumberAnimation { duration: 200; easing.type: Easing.OutCubic }
                }
                Behavior on opacity {
                    NumberAnimation { duration: 160; easing.type: Easing.OutCubic }
                }

                // Hào quang mảnh, dịu mắt thay vì viền cầu vồng rực
                Rectangle {
                    anchors.fill: parent
                    anchors.margins: -2
                    radius: 20
                    opacity: 0.24
                    gradient: Gradient {
                        orientation: Gradient.Horizontal
                        GradientStop { position: 0.00; color: "#6366f1" }
                        GradientStop { position: 0.50; color: "#a855f7" }
                        GradientStop { position: 1.00; color: "#38bdf8" }
                    }
                }

                Rectangle {
                    id: cardBg
                    anchors.fill: parent
                    radius: 18
                    color: "#12141c"
                    border.width: 1
                    border.color: root.currentStatus === "thinking" ? "#3b325c" : "#262a3a"
                    clip: true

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
                                        color: "#94a3b8"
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

                            // Nút đóng mảnh (✕)
                            Rectangle {
                                Layout.preferredWidth: 22
                                Layout.preferredHeight: 22
                                radius: 11
                                color: closeCardMouse.containsMouse ? "#252938" : "transparent"
                                Layout.alignment: Qt.AlignVCenter

                                Text {
                                    anchors.centerIn: parent
                                    text: "✕"
                                    font.pixelSize: 11
                                    font.family: "Noto Sans"
                                    color: closeCardMouse.containsMouse ? "#f8fafc" : "#64748b"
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
                            color: "#1e2230"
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
                                        color: "#cbd5e1"
                                        font.pixelSize: 13
                                        font.family: "Noto Sans"
                                        elide: Text.ElideRight
                                        Layout.fillWidth: true
                                    }

                                    Rectangle {
                                        Layout.fillWidth: true
                                        Layout.preferredHeight: 9
                                        radius: 4.5
                                        color: "#272b3d"
                                        opacity: thinkingSkeleton.shimmerOpacity
                                    }

                                    Rectangle {
                                        Layout.preferredWidth: parent.width * 0.68
                                        Layout.preferredHeight: 9
                                        radius: 4.5
                                        color: "#222638"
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
                                    text: root.longAnswerText
                                    color: "#e8ecf4"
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
                                color: copyMouse.containsMouse ? "#222638" : "transparent"

                                Item {
                                    anchors.centerIn: parent
                                    width: 13
                                    height: 13

                                    Rectangle {
                                        x: 3; y: 0
                                        width: 9; height: 9; radius: 1.5
                                        color: "transparent"
                                        border.width: 1.3
                                        border.color: copyMouse.containsMouse ? "#c4b5fd" : "#94a3b8"
                                    }
                                    Rectangle {
                                        x: 0; y: 3
                                        width: 9; height: 9; radius: 1.5
                                        color: "#12141c"
                                        border.width: 1.3
                                        border.color: copyMouse.containsMouse ? "#c4b5fd" : "#94a3b8"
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
                                color: regenMouse.containsMouse ? "#222638" : "transparent"

                                Text {
                                    anchors.centerIn: parent
                                    text: "↻"
                                    font.pixelSize: 14
                                    font.family: "Noto Sans"
                                    color: regenMouse.containsMouse ? "#93c5fd" : "#94a3b8"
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
                                color: speakerMouse.containsMouse ? "#222638" : "transparent"

                                Text {
                                    anchors.centerIn: parent
                                    text: root.currentStatus === "speaking" ? "❚❚" : "▶"
                                    font.pixelSize: root.currentStatus === "speaking" ? 9 : 10
                                    font.family: "Noto Sans"
                                    color: root.currentStatus === "speaking" ? "#38bdf8" : (speakerMouse.containsMouse ? "#e2e8f0" : "#94a3b8")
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
                        } else if (!root.isTextMode && !textInput.activeFocus && textInput.text.trim().length === 0 && root.currentStatus === "idle") {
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
                    NumberAnimation { duration: 200; easing.type: Easing.OutCubic }
                }
                Behavior on height {
                    NumberAnimation { duration: 200; easing.type: Easing.OutCubic }
                }

                // Hào quang viền cực mảnh dịu mắt
                Rectangle {
                    id: ambientGlow
                    anchors.fill: parent
                    anchors.margins: -2
                    radius: root.isTextMode ? 22 : 24
                    opacity: (root.currentStatus === "listening" || root.isTextMode) ? 0.38 : (root.currentStatus === "idle" ? 0.14 : 0.28)

                    gradient: Gradient {
                        orientation: Gradient.Horizontal
                        GradientStop { position: 0.00; color: "#6366f1" }
                        GradientStop { position: 0.45; color: "#a855f7" }
                        GradientStop { position: 1.00; color: "#38bdf8" }
                    }

                    Behavior on opacity {
                        NumberAnimation { duration: 220 }
                    }
                    Behavior on radius {
                        NumberAnimation { duration: 200 }
                    }
                }

                // Viền chính tối giản, đổi màu nhẹ theo trạng thái
                Rectangle {
                    id: mainBg
                    anchors.fill: parent
                    radius: root.isTextMode ? 20 : 22
                    color: "#12141c"
                    border.width: 1
                    border.color: {
                        if (root.currentStatus === "enrolling") return "#10b981";
                        if (root.currentStatus === "listening") return "#b8558c";
                        if (root.currentStatus === "thinking") return "#6e55b8";
                        if (root.currentStatus === "speaking") return "#2d89b8";
                        return "#2a2e40";
                    }
                    clip: true

                    Behavior on radius {
                        NumberAnimation { duration: 200 }
                    }
                    Behavior on border.color {
                        ColorAnimation { duration: 220 }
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
                                    color: camMouse.containsMouse ? "#222638" : "transparent"

                                    Rectangle {
                                        anchors.centerIn: parent
                                        width: 16
                                        height: 12
                                        radius: 2.5
                                        color: "transparent"
                                        border.width: 1.4
                                        border.color: camMouse.containsMouse ? "#f8fafc" : "#94a3b8"

                                        Rectangle {
                                            anchors.centerIn: parent
                                            width: 5
                                            height: 5
                                            radius: 2.5
                                            color: "transparent"
                                            border.width: 1.3
                                            border.color: camMouse.containsMouse ? "#f8fafc" : "#94a3b8"
                                        }

                                        Rectangle {
                                            x: 2.5
                                            y: -2.5
                                            width: 4
                                            height: 2
                                            radius: 0.8
                                            color: camMouse.containsMouse ? "#f8fafc" : "#94a3b8"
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
                                    color: (root.currentStatus === "idle" && !root.statusText) ? "#94a3b8" : "#e2e8f0"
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
                                    color: stopMouse.containsMouse ? "#33ef4444" : "#1aef4444"
                                    border.width: 1
                                    border.color: "#ccef4444"

                                    Rectangle {
                                        anchors.centerIn: parent
                                        width: 8
                                        height: 8
                                        radius: 1.5
                                        color: "#f87171"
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
                                    color: plusMouse.containsMouse ? "#252938" : "transparent"
                                    border.width: 1
                                    border.color: plusMouse.containsMouse ? "#64748b" : "#32374c"

                                    Text {
                                        anchors.centerIn: parent
                                        text: "+"
                                        font.pixelSize: 16
                                        font.family: "Noto Sans"
                                        color: plusMouse.containsMouse ? "#ffffff" : "#cbd5e1"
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
                                    color: "#f1f5f9"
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
                                    color: root.isDeepThinking ? "#2e2a6e" : "#1c1f2b"
                                    border.width: 1
                                    border.color: root.isDeepThinking ? "#818cf8" : (deepMouse.containsMouse ? "#475569" : "#2a2f42")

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
                                            color: root.isDeepThinking ? "#a5b4fc" : "#64748b"
                                        }

                                        Text {
                                            text: "Suy luận sâu"
                                            font.pixelSize: 12
                                            font.family: "Noto Sans"
                                            font.weight: root.isDeepThinking ? Font.Medium : Font.Normal
                                            color: root.isDeepThinking ? "#e0e7ff" : "#94a3b8"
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
                                    color: snapMouse.containsMouse ? "#252938" : "#1c1f2b"
                                    border.width: 1
                                    border.color: snapMouse.containsMouse ? "#475569" : "#2a2f42"

                                    Rectangle {
                                        anchors.centerIn: parent
                                        width: 13
                                        height: 10
                                        radius: 2
                                        color: "transparent"
                                        border.width: 1.3
                                        border.color: snapMouse.containsMouse ? "#e2e8f0" : "#94a3b8"

                                        Rectangle {
                                            anchors.centerIn: parent
                                            width: 4
                                            height: 4
                                            radius: 2
                                            color: "transparent"
                                            border.width: 1.2
                                            border.color: snapMouse.containsMouse ? "#e2e8f0" : "#94a3b8"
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
                                        ? (root.ownerEnrolled ? "#16382b" : "#252938")
                                        : (root.ownerEnrolled ? "#102820" : "#1c1f2b")
                                    border.width: 1
                                    border.color: root.ownerEnrolled ? "#10b981" : (enrollBtnMouse.containsMouse ? "#475569" : "#2a2f42")

                                    Row {
                                        id: enrollBtnRow
                                        anchors.centerIn: parent
                                        spacing: 5

                                        Rectangle {
                                            width: 6
                                            height: 6
                                            radius: 3
                                            anchors.verticalCenter: parent.verticalCenter
                                            color: root.ownerEnrolled ? "#34d399" : "#94a3b8"
                                        }

                                        Text {
                                            text: root.ownerEnrolled ? "Giọng chủ nhân" : "Đăng ký giọng"
                                            font.pixelSize: 12
                                            font.family: "Noto Sans"
                                            font.weight: root.ownerEnrolled ? Font.Medium : Font.Normal
                                            color: root.ownerEnrolled ? "#a7f3d0" : "#94a3b8"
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

                                Item { Layout.fillWidth: true }

                                // Đóng ô nhập
                                Rectangle {
                                    Layout.preferredWidth: 26
                                    Layout.preferredHeight: 26
                                    radius: 13
                                    color: closeMouse.containsMouse ? "#252938" : "transparent"

                                    Text {
                                        anchors.centerIn: parent
                                        text: "✕"
                                        font.pixelSize: 12
                                        font.family: "Noto Sans"
                                        color: closeMouse.containsMouse ? "#f8fafc" : "#64748b"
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
                                    color: canSend ? (sendMouse.containsMouse ? "#2563eb" : "#3b82f6") : "#1f2433"

                                    Behavior on color { ColorAnimation { duration: 150 } }

                                    Text {
                                        anchors.centerIn: parent
                                        text: "↑"
                                        font.pixelSize: 15
                                        font.family: "Noto Sans"
                                        font.weight: Font.Bold
                                        color: sendBtn.canSend ? "#ffffff" : "#64748b"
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
                                    color: "#f8fafc"
                                    font.pixelSize: 14
                                    font.family: "Noto Sans"
                                    font.weight: Font.Medium
                                    elide: Text.ElideRight
                                }

                                Rectangle {
                                    Layout.preferredWidth: 22
                                    Layout.preferredHeight: 22
                                    radius: 11
                                    color: cancelEnrollMouse.containsMouse ? "#252938" : "transparent"

                                    Text {
                                        anchors.centerIn: parent
                                        text: "✕"
                                        font.pixelSize: 11
                                        font.family: "Noto Sans"
                                        color: cancelEnrollMouse.containsMouse ? "#f8fafc" : "#64748b"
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
                                color: "#94a3b8"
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
                                        color: isDone ? "#10b981" : (isActive ? "#34d399" : "#252a3a")
                                        opacity: isActive ? 0.92 : (isDone ? 1.0 : 0.65)

                                        Behavior on color {
                                            ColorAnimation { duration: 180 }
                                        }
                                    }
                                }

                                Text {
                                    text: Math.min(root.enrollTotal, Math.max(0, root.enrollStep - 1)) + "/" + root.enrollTotal
                                    color: "#a7f3d0"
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
