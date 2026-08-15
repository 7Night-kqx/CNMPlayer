import Adw from 'gi://Adw';
import Gtk from 'gi://Gtk';
import Gdk from 'gi://Gdk';
import Gio from 'gi://Gio';
import Pango from 'gi://Pango';
import {ExtensionPreferences} from 'resource:///org/gnome/Shell/Extensions/js/extensions/prefs.js';

const SCHEMA = 'org.gnome.shell.extensions.cnmplayer';

const STRINGS = {
    en: {
        page: 'General',
        langGroup: 'Language',
        langDescription: 'Language of the extension menu and settings',
        langEn: 'English',
        langZh: '中文',
        iconGroup: 'Panel Icon',
        iconDescription: 'Position of the CNMPlayer Controller button in the top bar',
        posRow: 'Icon on Left Side',
        posSub: 'Place the panel button on the left side instead of the right',
        mainGroup: 'Panel Lyrics',
        mainDescription: 'Control the independent lyrics label in the top panel',
        showRow: 'Show Lyrics',
        showSub: 'Display the lyrics label independently in the top panel',
        coverRow: 'Show Cover',
        coverSub: 'Display the current song cover art in the panel menu',
        titleRow: 'Show Song Title',
        titleSub: 'Prepend the song title before the current lyric line',
        lyricsPosRow: 'Show on Left Side',
        lyricsPosSub: 'Place the lyrics label on the left side of the panel instead of the right',
        fontGroup: 'Font',
        fontDescription: 'Customize the lyrics label font and color',
        fontRow: 'Font Family',
        fontSub: 'Pick from installed system fonts',
        sizeRow: 'Font Size',
        sizeSub: 'In points',
        letterRow: 'Letter Spacing',
        letterSub: 'Pixels between letters (negative = tighter). Default 1.',
        autoColorRow: 'Auto Color from Cover',
        autoColorSub: 'Automatically set lyrics color to the average color of the current cover art',
        colorRow: 'Font Color',
        colorSub: 'Custom text color for the lyrics label',
        sizeGroup: 'Layout',
        sizeDescription: 'Control the lyrics label width and timing offset',
        widthRow: 'Max Width',
        widthSub: 'Pixels; maximum width of the lyrics label',
        adaptiveRow: 'Adaptive Width',
        adaptiveSub: 'Auto-fill available panel space up to the center clock',
        offsetRow: 'Lyrics Offset',
        offsetSub: 'Seconds; positive = earlier, negative = later. Fix out-of-sync lyrics.',
    },
    zh: {
        page: '通用',
        langGroup: '语言',
        langDescription: '扩展菜单与设置界面的语言',
        langEn: 'English',
        langZh: '中文',
        iconGroup: '面板图标',
        iconDescription: '顶栏中 CNMPlayer 控制按钮的位置',
        posRow: '图标靠左',
        posSub: '将面板按钮放在左侧而不是右侧',
        mainGroup: '面板歌词',
        mainDescription: '控制顶栏中独立的歌词标签',
        showRow: '显示歌词',
        showSub: '在顶栏独立显示歌词标签',
        coverRow: '显示封面',
        coverSub: '在面板菜单中显示当前歌曲封面',
        titleRow: '显示歌曲标题',
        titleSub: '在歌词前显示歌曲标题',
        lyricsPosRow: '靠左显示',
        lyricsPosSub: '将歌词标签放在面板左侧而不是右侧',
        fontGroup: '字体',
        fontDescription: '自定义歌词标签的字体与颜色',
        fontRow: '字体族',
        fontSub: '从已安装系统字体中选择',
        sizeRow: '字号',
        sizeSub: '以磅为单位',
        letterRow: '字间距',
        letterSub: '字符间的像素（负值更紧凑）。默认 1。',
        autoColorRow: '自动取封面颜色',
        autoColorSub: '自动将歌词颜色设为当前封面主色',
        colorRow: '字体颜色',
        colorSub: '歌词标签的自定义文本颜色',
        sizeGroup: '布局',
        sizeDescription: '控制歌词标签的宽度与时间偏移',
        widthRow: '最大宽度',
        widthSub: '像素；歌词标签的最大宽度',
        adaptiveRow: '自适应宽度',
        adaptiveSub: '自动填满可用面板空间直到中央时钟',
        offsetRow: '歌词偏移',
        offsetSub: '秒；正数更早，负数更晚。修正歌词不同步。',
    },
};

export default class CnmplayerPreferences extends ExtensionPreferences {
    fillPreferencesWindow(window) {
        const settings = this.getSettings(SCHEMA);
        const lang = settings.get_string('language') === 'zh' ? 'zh' : 'en';
        const t = k => STRINGS[lang][k];

        const page = new Adw.PreferencesPage({
            title: t('page'),
            icon_name: 'applications-multimedia-symbolic',
        });
        window.add(page);

        // ── Language ──
        const langGroup = new Adw.PreferencesGroup({
            title: t('langGroup'),
            description: t('langDescription'),
        });
        page.add(langGroup);

        const langModel = new Gtk.StringList();
        langModel.append('English');
        langModel.append('中文');
        const langRow = new Adw.ComboRow({
            title: t('langGroup'),
            model: langModel,
        });
        langRow.set_selected(settings.get_string('language') === 'zh' ? 1 : 0);
        langRow.connect('notify::selected', () => {
            settings.set_string('language', langRow.get_selected() === 1 ? 'zh' : 'en');
        });
        langGroup.add(langRow);

        // ── Panel Icon ──
        const iconGroup = new Adw.PreferencesGroup({
            title: t('iconGroup'),
            description: t('iconDescription'),
        });
        page.add(iconGroup);

        const posRow = new Adw.SwitchRow({
            title: t('posRow'),
            subtitle: t('posSub'),
        });
        settings.bind('panel-position-left', posRow, 'active', Gio.SettingsBindFlags.DEFAULT);
        iconGroup.add(posRow);

        // ── Position & Visibility ──
        const mainGroup = new Adw.PreferencesGroup({
            title: t('mainGroup'),
            description: t('mainDescription'),
        });
        page.add(mainGroup);

        const showRow = new Adw.SwitchRow({
            title: t('showRow'),
            subtitle: t('showSub'),
        });
        settings.bind('show-lyrics', showRow, 'active', Gio.SettingsBindFlags.DEFAULT);
        mainGroup.add(showRow);

        const coverRow = new Adw.SwitchRow({
            title: t('coverRow'),
            subtitle: t('coverSub'),
        });
        settings.bind('show-cover', coverRow, 'active', Gio.SettingsBindFlags.DEFAULT);
        mainGroup.add(coverRow);

        const titleRow = new Adw.SwitchRow({
            title: t('titleRow'),
            subtitle: t('titleSub'),
        });
        settings.bind('lyrics-show-title', titleRow, 'active', Gio.SettingsBindFlags.DEFAULT);
        mainGroup.add(titleRow);

        const lyricsPosRow = new Adw.SwitchRow({
            title: t('lyricsPosRow'),
            subtitle: t('lyricsPosSub'),
        });
        settings.bind('lyrics-position-left', lyricsPosRow, 'active', Gio.SettingsBindFlags.DEFAULT);
        mainGroup.add(lyricsPosRow);

        // ── Font ──
        const fontGroup = new Adw.PreferencesGroup({
            title: t('fontGroup'),
            description: t('fontDescription'),
        });
        page.add(fontGroup);

        const fontRow = new Adw.ActionRow({
            title: t('fontRow'),
            subtitle: t('fontSub'),
        });
        const fontBtn = new Gtk.FontButton({
            use_font: true,
            valign: Gtk.Align.CENTER,
        });
        const currentFont = settings.get_string('lyrics-font');
        if (currentFont) {
            try {
                fontBtn.font_desc = Pango.FontDescription.from_string(currentFont);
            } catch (_) {}
        }
        fontBtn.connect('font-set', () => {
            const family = fontBtn.font_desc.get_family();
            settings.set_string('lyrics-font', family || '');
        });
        fontRow.add_suffix(fontBtn);
        fontRow.activatable_widget = fontBtn;
        fontGroup.add(fontRow);

        const sizeRow = new Adw.SpinRow({
            title: t('sizeRow'),
            subtitle: t('sizeSub'),
            adjustment: new Gtk.Adjustment({
                value: settings.get_double('lyrics-font-size'),
                lower: 6,
                upper: 72,
                step_increment: 1,
                page_increment: 4,
            }),
            digits: 1,
        });
        settings.bind('lyrics-font-size', sizeRow, 'value', Gio.SettingsBindFlags.DEFAULT);
        fontGroup.add(sizeRow);

        const letterRow = new Adw.SpinRow({
            title: t('letterRow'),
            subtitle: t('letterSub'),
            adjustment: new Gtk.Adjustment({
                value: settings.get_double('lyrics-letter-spacing'),
                lower: -5,
                upper: 20,
                step_increment: 0.5,
                page_increment: 2,
            }),
            digits: 1,
        });
        settings.bind('lyrics-letter-spacing', letterRow, 'value', Gio.SettingsBindFlags.DEFAULT);
        fontGroup.add(letterRow);

        const autoColorRow = new Adw.SwitchRow({
            title: t('autoColorRow'),
            subtitle: t('autoColorSub'),
        });
        settings.bind('lyrics-auto-color', autoColorRow, 'active', Gio.SettingsBindFlags.DEFAULT);
        fontGroup.add(autoColorRow);

        const colorRow = new Adw.ActionRow({
            title: t('colorRow'),
            subtitle: t('colorSub'),
        });
        const colorBtn = new Gtk.ColorButton({
            valign: Gtk.Align.CENTER,
        });
        const currentColor = settings.get_string('lyrics-color');
        if (currentColor) {
            try {
                const rgba = new Gdk.RGBA();
                if (rgba.parse(currentColor)) colorBtn.rgba = rgba;
            } catch (_) {}
        }
        colorBtn.connect('color-set', () => {
            const rgba = colorBtn.rgba;
            const hex = rgba.to_string();
            settings.set_string('lyrics-color', hex || '');
        });
        colorRow.add_suffix(colorBtn);
        colorRow.activatable_widget = colorBtn;
        fontGroup.add(colorRow);

        // ── Width ──
        const sizeGroup = new Adw.PreferencesGroup({
            title: t('sizeGroup'),
            description: t('sizeDescription'),
        });
        page.add(sizeGroup);

        const widthRow = new Adw.SpinRow({
            title: t('widthRow'),
            subtitle: t('widthSub'),
            adjustment: new Gtk.Adjustment({
                value: settings.get_int('lyrics-width'),
                lower: 50,
                upper: 1200,
                step_increment: 10,
                page_increment: 50,
            }),
        });
        settings.bind('lyrics-width', widthRow, 'value', Gio.SettingsBindFlags.DEFAULT);
        sizeGroup.add(widthRow);

        const adaptiveRow = new Adw.SwitchRow({
            title: t('adaptiveRow'),
            subtitle: t('adaptiveSub'),
        });
        settings.bind('lyrics-adaptive-width', adaptiveRow, 'active', Gio.SettingsBindFlags.DEFAULT);
        sizeGroup.add(adaptiveRow);

        const offsetRow = new Adw.SpinRow({
            title: t('offsetRow'),
            subtitle: t('offsetSub'),
            adjustment: new Gtk.Adjustment({
                value: settings.get_double('lyrics-offset'),
                lower: -10,
                upper: 10,
                step_increment: 0.1,
                page_increment: 0.5,
            }),
            digits: 1,
        });
        settings.bind('lyrics-offset', offsetRow, 'value', Gio.SettingsBindFlags.DEFAULT);
        sizeGroup.add(offsetRow);

        // Live language switch: refresh all visible strings
        const refreshStrings = () => {
            const l = settings.get_string('language') === 'zh' ? 'zh' : 'en';
            const tt = k => STRINGS[l][k];
            langGroup.title = tt('langGroup');
            langGroup.description = tt('langDescription');
            langRow.title = tt('langGroup');
            iconGroup.title = tt('iconGroup');
            iconGroup.description = tt('iconDescription');
            posRow.title = tt('posRow');
            posRow.subtitle = tt('posSub');
            mainGroup.title = tt('mainGroup');
            mainGroup.description = tt('mainDescription');
            showRow.title = tt('showRow');
            showRow.subtitle = tt('showSub');
            coverRow.title = tt('coverRow');
            coverRow.subtitle = tt('coverSub');
            titleRow.title = tt('titleRow');
            titleRow.subtitle = tt('titleSub');
            lyricsPosRow.title = tt('lyricsPosRow');
            lyricsPosRow.subtitle = tt('lyricsPosSub');
            fontGroup.title = tt('fontGroup');
            fontGroup.description = tt('fontDescription');
            fontRow.title = tt('fontRow');
            fontRow.subtitle = tt('fontSub');
            sizeRow.title = tt('sizeRow');
            sizeRow.subtitle = tt('sizeSub');
            letterRow.title = tt('letterRow');
            letterRow.subtitle = tt('letterSub');
            autoColorRow.title = tt('autoColorRow');
            autoColorRow.subtitle = tt('autoColorSub');
            colorRow.title = tt('colorRow');
            colorRow.subtitle = tt('colorSub');
            sizeGroup.title = tt('sizeGroup');
            sizeGroup.description = tt('sizeDescription');
            widthRow.title = tt('widthRow');
            widthRow.subtitle = tt('widthSub');
            adaptiveRow.title = tt('adaptiveRow');
            adaptiveRow.subtitle = tt('adaptiveSub');
            offsetRow.title = tt('offsetRow');
            offsetRow.subtitle = tt('offsetSub');
            page.title = tt('page');
        };
        settings.connect('changed::language', refreshStrings);
    }
}
