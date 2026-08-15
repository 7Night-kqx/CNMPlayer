import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import St from 'gi://St';
import Clutter from 'gi://Clutter';
import GObject from 'gi://GObject';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import * as PanelMenu from 'resource:///org/gnome/shell/ui/panelMenu.js';
import * as PopupMenu from 'resource:///org/gnome/shell/ui/popupMenu.js';

// ───── IPC ─────
const STATE_FILE = '/tmp/cnmplayer-state.json';
const CMD_FILE = '/tmp/cnmplayer-cmd';

function readState() {
    try {
        const [ok, content] = GLib.file_get_contents(STATE_FILE);
        if (ok) return JSON.parse(content.toString());
    } catch (_) {}
    return null;
}

function writeCommand(cmd) {
    try {
        GLib.file_set_contents(CMD_FILE, cmd);
    } catch (e) {
        logError(e, 'CNMPlayer: write command');
    }
}

function formatTime(secs) {
    if (!secs || secs <= 0) return '0:00';
    const m = Math.floor(secs / 60);
    const s = Math.floor(secs % 60);
    return `${m}:${String(s).padStart(2, '0')}`;
}

const MENU_STRINGS = {
    en: {
        prev: 'Previous',
        next: 'Next',
        play: 'Play / Pause',
        pause: 'Play / Pause',
        like: '🤍  Like',
        liked: '❤️  Liked',
        mode: '🎵  Mode: ',
        seq: 'Sequence',
        shuffle: 'Shuffle',
        loopOne: 'Loop One  1️⃣',
        loopAll: 'Loop All  🔁',
        showLyrics: '📝  Show Lyrics',
        hideLyrics: '📝  Hide Lyrics',
        lyricsHeader: 'Lyrics',
        notRunning: 'not running',
    },
    zh: {
        prev: '上一首',
        next: '下一首',
        play: '播放 / 暂停',
        pause: '播放 / 暂停',
        like: '🤍  收藏',
        liked: '❤️  已收藏',
        mode: '🎵  播放模式: ',
        seq: '顺序播放',
        shuffle: '随机播放',
        loopOne: '单曲循环  1️⃣',
        loopAll: '列表循环  🔁',
        showLyrics: '📝  显示歌词',
        hideLyrics: '📝  关闭歌词',
        lyricsHeader: '歌词',
        notRunning: '未运行',
    },
};

// ───── Panel Button (controls + popup menu) ─────
const CnmplayerIndicator = GObject.registerClass(
class CnmplayerIndicator extends PanelMenu.Button {
    _init(settings) {
        super._init(0.0, 'CNMPlayer', false);
        this._settings = settings;
        this._lastCoverVersion = 0;
        this._lastCoverHeight = 0;
        this._lang = this._settings.get_string('language') === 'zh' ? 'zh' : 'en';

        this._icon = new St.Icon({
            icon_name: 'media-playback-start-symbolic',
            style_class: 'system-status-icon',
        });
        this.add_child(this._icon);

        const menu = this.menu;

        this._titleItem = new PopupMenu.PopupBaseMenuItem({ reactive: false, can_focus: false });
        const infoRow = this._titleItem.actor;
        this._coverActor = new St.Icon({
            icon_name: 'image-missing-symbolic',
            icon_size: 16,
            visible: false,
        });
        infoRow.add_child(this._coverActor);
        this._infoBox = new St.BoxLayout({ vertical: true, x_expand: true, y_expand: false, y_align: Clutter.ActorAlign.CENTER });
        this._titleLabel = new St.Label({ text: '', x_expand: true, y_align: Clutter.ActorAlign.CENTER });
        this._titleLabel.clutter_text.ellipsize = 3;
        this._artistLabel = new St.Label({ text: '', style_class: 'dim-label', x_expand: true, y_align: Clutter.ActorAlign.CENTER });
        this._artistLabel.clutter_text.ellipsize = 3;
        this._albumLabel = new St.Label({ text: '', style_class: 'dim-label', x_expand: true, y_align: Clutter.ActorAlign.CENTER });
        this._albumLabel.clutter_text.ellipsize = 3;
        this._infoBox.add_child(this._titleLabel);
        this._infoBox.add_child(this._artistLabel);
        this._infoBox.add_child(this._albumLabel);
        infoRow.add_child(this._infoBox);
        menu.addMenuItem(this._titleItem);

        menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());

        const mkControl = (iconName, text, cmd) => {
            const item = new PopupMenu.PopupBaseMenuItem();
            item.actor.spacing = 8;
            const icon = new St.Icon({ icon_name: iconName, style_class: 'popup-menu-icon' });
            item.actor.add_child(icon);
            const label = new St.Label({ text, x_expand: true });
            item.actor.add_child(label);
            item.connect('activate', () => writeCommand(cmd));
            menu.addMenuItem(item);
            return { item, icon, label };
        };

        this._prev = mkControl('media-skip-backward-symbolic', MENU_STRINGS[this._lang].prev, 'prev');
        this._play = mkControl('media-playback-start-symbolic', MENU_STRINGS[this._lang].play, 'play_pause');
        this._next = mkControl('media-skip-forward-symbolic', MENU_STRINGS[this._lang].next, 'next');

        this._modeItem = new PopupMenu.PopupMenuItem(MENU_STRINGS[this._lang].mode + MENU_STRINGS[this._lang].seq);
        this._modeItem.connect('activate', () => writeCommand('mode'));
        menu.addMenuItem(this._modeItem);

        this._likeItem = new PopupMenu.PopupMenuItem(MENU_STRINGS[this._lang].like);
        this._likeItem.connect('activate', () => writeCommand('like'));
        menu.addMenuItem(this._likeItem);

        menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());

        this._lyricsToggleItem = new PopupMenu.PopupMenuItem(
            this._settings.get_boolean('show-lyrics')
                ? MENU_STRINGS[this._lang].showLyrics
                : MENU_STRINGS[this._lang].hideLyrics
        );
        this._lyricsToggleItem.connect('activate', () => {
            const settings = this._settings;
            const current = settings.get_boolean('show-lyrics');
            settings.set_boolean('show-lyrics', !current);
        });
        menu.addMenuItem(this._lyricsToggleItem);

        this._lyricHeader = new PopupMenu.PopupMenuItem(MENU_STRINGS[this._lang].lyricsHeader, { reactive: false, can_focus: false });
        menu.addMenuItem(this._lyricHeader);

        this._lyricsItem = new PopupMenu.PopupMenuItem('', { reactive: false, can_focus: false });
        menu.addMenuItem(this._lyricsItem);

        this._nextLyricsItem = new PopupMenu.PopupMenuItem('', { reactive: false, can_focus: false });
        menu.addMenuItem(this._nextLyricsItem);
    }

    update(s) {
        if (!s) {
            this._icon.icon_name = 'media-playback-start-symbolic';
            this._titleLabel.text = 'CNMPlayer';
            this._artistLabel.text = MENU_STRINGS[this._lang].notRunning;
            this._albumLabel.visible = false;
            this._coverActor.visible = false;
            this._lyricsItem.visible = false;
            this._nextLyricsItem.visible = false;
            this._lyricHeader.visible = false;
            return;
        }

        this._icon.icon_name = s.state === 'Playing'
            ? 'media-playback-pause-symbolic'
            : 'media-playback-start-symbolic';

        this._play.icon.icon_name = s.state === 'Playing'
            ? 'media-playback-pause-symbolic'
            : 'media-playback-start-symbolic';
        this._play.label.text = MENU_STRINGS[this._lang].play;

        this._titleLabel.text = s.song_title || '—';
        this._artistLabel.text = s.song_artist || '';
        this._albumLabel.text = s.song_album || '';
        this._artistLabel.visible = !!s.song_artist;
        this._albumLabel.visible = !!s.song_album;

        this._updateCover(s);

        this._likeItem.label.text = s.liked ? MENU_STRINGS[this._lang].liked : MENU_STRINGS[this._lang].like;

        let mode = MENU_STRINGS[this._lang].seq;
        if (s.shuffle) {
            mode = MENU_STRINGS[this._lang].shuffle;
        } else if (s.repeat === 'One') {
            mode = MENU_STRINGS[this._lang].loopOne;
        } else if (s.repeat === 'All') {
            mode = MENU_STRINGS[this._lang].loopAll;
        }
        this._modeItem.label.text = MENU_STRINGS[this._lang].mode + mode;

        this._lyricsToggleItem.label.text = this._settings.get_boolean('show-lyrics')
            ? MENU_STRINGS[this._lang].showLyrics
            : MENU_STRINGS[this._lang].hideLyrics;

        if (s.has_lyrics && s.lyrics && s.lyrics.length) {
            const pos = s.position_secs || 0;
            let current = '';
            let next = '';
            for (let i = 0; i < s.lyrics.length; i++) {
                const [time, text] = s.lyrics[i];
                if (time <= pos && text.trim()) {
                    current = text;
                }
                if (time > pos && text.trim()) {
                    if (!next) next = text;
                    break;
                }
            }
            this._lyricsItem.label.text = current;
            this._nextLyricsItem.label.text = next;
            this._lyricHeader.visible = true;
            this._lyricsItem.visible = !!current;
            this._nextLyricsItem.visible = !!next;
        } else {
            this._lyricsItem.visible = false;
            this._nextLyricsItem.visible = false;
            this._lyricHeader.visible = false;
        }

        if (s.state !== 'Stopped' && s.song_title) {
            this.tooltip_text = `${s.song_title} — ${formatTime(s.position_secs)} / ${formatTime(s.duration_secs)}`;
        } else {
            this.tooltip_text = 'CNMPlayer';
        }
    }

    _updateCover(s) {
        if (!this._settings.get_boolean('show-cover')) {
            this._coverActor.visible = false;
            return;
        }
        const version = s.cover_version || 0;
        if (version && version !== this._lastCoverVersion) {
            this._lastCoverVersion = version;
            this._loadCover();
        } else if (!version) {
            this._coverActor.visible = false;
        }
        if (this._coverActor.visible) {
            const h = this._infoBox.height;
            if (h > 0 && h !== this._lastCoverHeight) {
                this._lastCoverHeight = h;
                this._coverActor.icon_size = h;
            }
        }
    }

    _loadCover() {
        const fallback = 3 * Main.panel.height;
        const n = this._infoBox.height > 0 ? this._infoBox.height : fallback;
        try {
            const file = Gio.File.new_for_path('/tmp/cnmplayer-cover');
            const [ok, bytes] = file.load_contents(null);
            if (!ok)
                throw new Error('cannot read cover file');
            this._coverActor.gicon = Gio.BytesIcon.new(GLib.Bytes.new(bytes));
            this._coverActor.icon_size = n;
            this._lastCoverHeight = n;
            this._coverActor.visible = true;
            this._coverActor.queue_relayout();
        } catch (e) {
            logError(e, 'CNMPlayer cover load failed');
            this._coverActor.visible = false;
        }
    }
});

// ───── Lyrics Label in panel bar ─────
const CnmplayerLyrics = GObject.registerClass(
class CnmplayerLyrics extends St.Label {
    _init() {
        super._init({
            text: '',
            y_align: Clutter.ActorAlign.CENTER,
            x_expand: false,
        });
        this.clutter_text.ellipsize = 0;
        this._lastText = '';
        this._maxWidth = 600;
    }

    update(s, showTitle) {
        let display = '';
        if (s && s.song_title && showTitle) {
            display = s.song_title;
            if (s.current_lyric) display += ' — ' + s.current_lyric;
        } else if (s && s.current_lyric) {
            display = s.current_lyric;
        }
        if (display !== this._lastText) {
            this.text = display;
            this._lastText = display;
        }
        this.opacity = display ? 255 : 100;
    }
});

// ───── Extension ─────
const SCHEMA = 'org.gnome.shell.extensions.cnmplayer';

export default class CnmplayerExtension extends Extension {
    enable() {
        this._settings = this.getSettings(SCHEMA);

        this._indicator = new CnmplayerIndicator(this._settings);
        this._applyPanelPosition();

        this._lyricsLabel = new CnmplayerLyrics();
        this._applyLyricsVisibility();
        this._applyLyricsPosition();
        this._applyLyricsStyle('');

        const settingKeys = [
            'panel-position-left',
            'show-lyrics',
            'show-cover',
            'lyrics-position-left',
            'lyrics-width',
            'lyrics-adaptive-width',
            'lyrics-font',
            'lyrics-font-size',
            'lyrics-letter-spacing',
            'lyrics-offset',
            'lyrics-show-title',
            'lyrics-color',
            'lyrics-auto-color',
        ];
        for (const key of settingKeys) {
            this._settings.connect(`changed::${key}`, () => {
                if (key === 'panel-position-left') {
                    this._applyPanelPosition();
                }
                if (key === 'lyrics-position-left') {
                    this._lyricsLabel.get_parent()?.remove_child(this._lyricsLabel);
                    this._applyLyricsPosition();
                }
                if (key === 'show-lyrics') {
                    this._applyLyricsVisibility();
                }
                if (key === 'show-cover') {
                    this._indicator._lastCoverVersion = 0;
                    this._indicator._coverActor.visible = false;
                }
                if (['lyrics-width', 'lyrics-adaptive-width', 'lyrics-font', 'lyrics-font-size', 'lyrics-letter-spacing', 'lyrics-color', 'lyrics-auto-color'].includes(key)) {
                    this._applyLyricsStyle();
                }
            });
        }

        this._settings.connect('changed::language', () => {
            const lang = this._settings.get_string('language') === 'zh' ? 'zh' : 'en';
            this._indicator._lang = lang;
            this._indicator._prev.label.text = MENU_STRINGS[lang].prev;
            this._indicator._next.label.text = MENU_STRINGS[lang].next;
            this._indicator._lyricHeader.label.text = MENU_STRINGS[lang].lyricsHeader;
            this._indicator._artistLabel.text = this._indicator._artistLabel.text === MENU_STRINGS.en.notRunning
                || this._indicator._artistLabel.text === MENU_STRINGS.zh.notRunning
                ? MENU_STRINGS[lang].notRunning : this._indicator._artistLabel.text;
        });

        this._poll();
    }

    _applyPanelPosition() {
        const onLeft = this._settings.get_boolean('panel-position-left');
        this._indicator.get_parent()?.remove_child(this._indicator);
        const box = onLeft ? Main.panel._leftBox : Main.panel._rightBox;

        // Ensure icon is placed before the lyrics label
        const lyricsBox = this._lyricsLabel?.get_parent();
        if (lyricsBox === box) {
            const idx = box.get_children().indexOf(this._lyricsLabel);
            if (idx >= 0) {
                box.insert_child_at_index(this._indicator, idx);
            } else {
                box.add_child(this._indicator);
            }
        } else {
            box.add_child(this._indicator);
        }
    }

    _applyLyricsVisibility() {
        this._lyricsLabel.visible = this._settings.get_boolean('show-lyrics');
    }

    _applyLyricsPosition() {
        const onLeft = this._settings.get_boolean('lyrics-position-left');
        const box = onLeft ? Main.panel._leftBox : Main.panel._rightBox;

        // Place lyrics after the indicator
        const indicatorBox = this._indicator?.get_parent();
        if (indicatorBox === box) {
            const idx = box.get_children().indexOf(this._indicator);
            if (idx >= 0) {
                box.insert_child_at_index(this._lyricsLabel, idx + 1);
            } else {
                box.add_child(this._lyricsLabel);
            }
        } else {
            box.add_child(this._lyricsLabel);
        }
    }

    _applyLyricsStyle(coverColor) {
        const adaptive = this._settings.get_boolean('lyrics-adaptive-width');
        let w;
        if (adaptive) {
            w = this._getAvailableLyricsWidth();
        } else {
            w = this._settings.get_int('lyrics-width');
        }
        const font = this._settings.get_string('lyrics-font');
        const size = this._settings.get_double('lyrics-font-size');
        const spacing = this._settings.get_double('lyrics-letter-spacing');
        const manualColor = this._settings.get_string('lyrics-color');
        const autoColor = this._settings.get_boolean('lyrics-auto-color');

        const css = [adaptive ? `width: ${w}px` : `max-width: ${w}px`, 'padding: 0 6px'];
        if (font) css.push(`font-family: "${font}"`);
        if (size > 6) css.push(`font-size: ${size}pt`);
        if (spacing !== 0) css.push(`letter-spacing: ${spacing}px`);
        if (autoColor && coverColor) {
            css.push(`color: ${coverColor}`);
        } else if (manualColor) {
            css.push(`color: ${manualColor}`);
        }
        this._lyricsLabel.style = css.join('; ') + ';';
    }

    _getAvailableLyricsWidth() {
        try {
            const [lx] = this._lyricsLabel.get_transformed_position();
            const [cx] = Main.panel._centerBox.get_transformed_position();
            const margin = 30;

            if (!this._settings.get_boolean('lyrics-position-left')) {
                return Math.max(100, 400);
            }
            return Math.max(100, Math.min(cx - lx - margin, 1200));
        } catch (_) {
            return 400;
        }
    }

    _computeLyrics(lines, pos) {
        if (!lines || !lines.length) {
            return { current: '', next: '' };
        }
        let current = '';
        let next = '';
        for (let i = 0; i < lines.length; i++) {
            const [time, text] = lines[i];
            if (time <= pos) {
                current = text;
                next = i + 1 < lines.length ? lines[i + 1][1] : '';
            } else {
                if (!current) next = text;
                break;
            }
        }
        return { current, next };
    }

    _poll() {
        this._tick();
        this._timerId = GLib.timeout_add_seconds(GLib.PRIORITY_DEFAULT, 1, () => {
            this._tick();
            return GLib.SOURCE_CONTINUE;
        });
    }

    _tick() {
        const s = readState();
        if (s) {
            const offset = this._settings.get_double('lyrics-offset');
            if (offset !== 0 && s.lyrics && s.lyrics.length) {
                const pos = (s.position_secs || 0) + offset;
                const {current, next} = this._computeLyrics(s.lyrics, pos);
                s.current_lyric = current;
                s.next_lyric = next;
            }
        }
        this._applyLyricsStyle(s?.cover_color);
        this._indicator.update(s);
        this._lyricsLabel.update(s, this._settings.get_boolean('lyrics-show-title'));
    }

    disable() {
        if (this._timerId) {
            GLib.source_remove(this._timerId);
            this._timerId = 0;
        }
        this._lyricsLabel?.destroy();
        this._lyricsLabel = null;
        this._indicator?.destroy();
        this._indicator = null;
        this._settings = null;
    }
}
