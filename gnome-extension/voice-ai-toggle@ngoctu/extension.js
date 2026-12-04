import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import GObject from 'gi://GObject';

import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import * as PopupMenu from 'resource:///org/gnome/shell/ui/popupMenu.js';
import * as QuickSettings from 'resource:///org/gnome/shell/ui/quickSettings.js';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';

const SERVICE_NAME = 'voice-ai';
const AI_BIN_CANDIDATES = [
    GLib.build_filenamev([GLib.get_home_dir(), '.local', 'bin', 'ai-assistant-rs']),
    '/usr/bin/ai-assistant-rs',
    '/usr/local/bin/ai-assistant-rs',
];

function resolveAiBinPath() {
    for (const candidate of AI_BIN_CANDIDATES) {
        if (GLib.file_test(candidate, GLib.FileTest.IS_EXECUTABLE)) {
            return candidate;
        }
    }
    return 'ai-assistant-rs';
}

const VoiceAIToggle = GObject.registerClass(
class VoiceAIToggle extends QuickSettings.QuickMenuToggle {
    _init() {
        super._init({
            title: 'Voice AI',
            subtitle: 'Đã tắt (Nghỉ)',
            iconName: 'microphone-disabled-symbolic',
            toggleMode: true,
        });

        this.add_style_class_name('voice-ai-toggle');
        this._syncTimeoutId = null;
        this._actionTimeoutId = null;
        this._cancellable = new Gio.Cancellable();

        this.menu.setHeader(
            'audio-input-microphone-symbolic',
            'Voice AI Assistant',
            'Bật/Tắt dịch vụ nền Voice AI'
        );

        this.menu.addAction('Mở khung Chat (--chat)', () => {
            this._runCommandAfterEnsureRunning(['--chat']);
        }, 'chat-message-new-symbolic');

        this.menu.addAction('Nghe lệnh ngay (--trigger)', () => {
            this._runCommandAfterEnsureRunning(['--trigger']);
        }, 'audio-input-microphone-symbolic');

        this.menu.addAction('Đăng ký giọng chủ nhân (--enroll)', () => {
            this._runCommandAfterEnsureRunning(['--enroll']);
        }, 'avatar-default-symbolic');

        this.menu.addAction('Đổi giao diện (Sáng / Tối / Tự động)', () => {
            this._runCommandAfterEnsureRunning(['--theme', 'toggle']);
        }, 'weather-clear-night-symbolic');

        this.menu.addAction('Cài đặt & Tinh chỉnh (--settings)', () => {
            this._runCommandAfterEnsureRunning(['--settings']);
        }, 'emblem-system-symbolic');

        this.menu.addAction('Khởi động lại dịch vụ', () => {
            this._runSystemctl('restart');
        }, 'view-refresh-symbolic');

        this.connect('clicked', () => this._onClicked());
        this.connect('destroy', () => this._onDestroy());
    }

    _onDestroy() {
        this._cancellable?.cancel();
        this._cancellable = null;

        if (this._syncTimeoutId) {
            GLib.source_remove(this._syncTimeoutId);
            this._syncTimeoutId = null;
        }
        if (this._actionTimeoutId) {
            GLib.source_remove(this._actionTimeoutId);
            this._actionTimeoutId = null;
        }
        if (this.menu) {
            this.menu.destroy();
            this.menu = null;
        }
    }

    syncState() {
        if (!this._cancellable || this._cancellable.is_cancelled())
            return;

        try {
            const proc = Gio.Subprocess.new(
                ['systemctl', '--user', 'is-active', SERVICE_NAME],
                Gio.SubprocessFlags.STDOUT_PIPE | Gio.SubprocessFlags.STDERR_PIPE
            );
            proc.communicate_utf8_async(null, this._cancellable, (obj, res) => {
                if (!this._cancellable || this._cancellable.is_cancelled())
                    return;

                try {
                    const [, stdout] = obj.communicate_utf8_finish(res);
                    const state = (stdout ?? '').trim();
                    const active = state === 'active';
                    const activating = state === 'activating';

                    if (activating) {
                        this.set({
                            checked: true,
                            iconName: 'audio-input-microphone-symbolic',
                            subtitle: 'Đang nạp mô hình...',
                        });
                    } else if (active) {
                        this.set({
                            checked: true,
                            iconName: 'audio-input-microphone-symbolic',
                            subtitle: 'Đang chạy nền',
                        });
                    } else {
                        this.set({
                            checked: false,
                            iconName: 'microphone-disabled-symbolic',
                            subtitle: 'Đã tắt (Nghỉ)',
                        });
                    }
                } catch {
                    // Bỏ qua nếu cancellable bị hủy
                }
            });
        } catch (err) {
            console.error('[voice-ai-toggle] syncState error:', err);
        }
    }

    _onClicked() {
        const action = this.checked ? 'start' : 'stop';
        this._runSystemctl(action);
    }

    _runSystemctl(action) {
        if (this._syncTimeoutId) {
            GLib.source_remove(this._syncTimeoutId);
            this._syncTimeoutId = null;
        }

        const isStarting = action === 'start' || action === 'restart';
        const statusText = action === 'start'
            ? 'Đang khởi động...'
            : action === 'restart'
                ? 'Đang khởi động lại...'
                : 'Đang tắt dịch vụ...';

        this.set({
            checked: isStarting,
            iconName: isStarting
                ? 'audio-input-microphone-symbolic'
                : 'microphone-disabled-symbolic',
            subtitle: statusText,
        });

        try {
            const proc = Gio.Subprocess.new(
                ['systemctl', '--user', action, SERVICE_NAME],
                Gio.SubprocessFlags.NONE
            );
            proc.wait_async(this._cancellable, (obj, res) => {
                try {
                    obj.wait_finish(res);
                } catch {
                    // ignore
                }
                if (this._cancellable && !this._cancellable.is_cancelled()) {
                    this.syncState();
                    this._syncTimeoutId = GLib.timeout_add_seconds(
                        GLib.PRIORITY_DEFAULT,
                        2,
                        () => {
                            this._syncTimeoutId = null;
                            this.syncState();
                            return GLib.SOURCE_REMOVE;
                        }
                    );
                }
            });
        } catch (err) {
            console.error('[voice-ai-toggle] systemctl error:', err);
            this.syncState();
        }
    }

    _runCommandAfterEnsureRunning(args) {
        Main.panel.closeQuickSettings();

        const launchCli = () => {
            try {
                const binPath = resolveAiBinPath();
                Gio.Subprocess.new(
                    [binPath, ...args],
                    Gio.SubprocessFlags.NONE
                );
            } catch (err) {
                console.error('[voice-ai-toggle] CLI launch error:', err);
            }
        };

        if (this.checked) {
            launchCli();
            return;
        }

        this._runSystemctl('start');
        if (this._actionTimeoutId) {
            GLib.source_remove(this._actionTimeoutId);
        }
        this._actionTimeoutId = GLib.timeout_add(
            GLib.PRIORITY_DEFAULT,
            2200,
            () => {
                this._actionTimeoutId = null;
                launchCli();
                return GLib.SOURCE_REMOVE;
            }
        );
    }
});

export default class VoiceAIToggleExtension extends Extension {
    enable() {
        this._quickSettings = Main.panel.statusArea.quickSettings;
        if (!this._quickSettings)
            return;

        this._waitSourceId = null;
        this._menuOpenId = null;

        this._indicator = new QuickSettings.SystemIndicator();
        this._panelIcon = this._indicator._addIndicator();
        this._panelIcon.icon_name = 'audio-input-microphone-symbolic';

        this._toggle = new VoiceAIToggle();
        this._toggle.bind_property(
            'checked',
            this._panelIcon,
            'visible',
            GObject.BindingFlags.SYNC_CREATE
        );
        this._indicator.quickSettingsItems.push(this._toggle);

        this._setupIntoQuickSettings();
    }

    _setupIntoQuickSettings() {
        const qs = this._quickSettings;
        if (!qs)
            return;

        // QuickSettings._setupIndicators() chạy async lúc khởi động shell
        if (!qs.menu || !qs._indicators) {
            this._waitSourceId = GLib.timeout_add(
                GLib.PRIORITY_DEFAULT,
                100,
                () => {
                    this._waitSourceId = null;
                    this._setupIntoQuickSettings();
                    return GLib.SOURCE_REMOVE;
                }
            );
            return;
        }

        // 1. Chèn icon chỉ báo vào thanh top bar (chỉ hiện khi Voice AI đang bật)
        if (qs._brightness?.get_parent())
            qs._indicators.insert_child_below(this._indicator, qs._brightness);
        else
            qs._indicators.add_child(this._indicator);

        // 2. Chèn nút Voice AI gọn 1 cột trong lưới Quick Settings, KHÔNG ẩn thanh độ sáng màn hình
        const sibling = qs._backgroundApps?.quickSettingsItems?.at(-1) ?? null;
        if (sibling && typeof qs.menu.insertItemBefore === 'function')
            qs.menu.insertItemBefore(this._toggle, sibling, 1);
        else
            qs.menu.addItem(this._toggle, 1);

        // 3. Đồng bộ trạng thái dịch vụ mỗi khi người dùng mở bảng Quick Settings
        this._menuOpenId = qs.menu.connect(
            'open-state-changed',
            (_menu, isOpen) => {
                if (isOpen)
                    this._toggle?.syncState();
            }
        );

        this._toggle.syncState();
    }

    disable() {
        if (this._waitSourceId) {
            GLib.source_remove(this._waitSourceId);
            this._waitSourceId = null;
        }

        if (this._menuOpenId && this._quickSettings?.menu) {
            this._quickSettings.menu.disconnect(this._menuOpenId);
            this._menuOpenId = null;
        }

        if (this._toggle) {
            this._toggle.destroy();
            this._toggle = null;
        }

        if (this._indicator) {
            this._indicator.destroy();
            this._indicator = null;
        }

        this._panelIcon = null;
        this._quickSettings = null;
    }
}
