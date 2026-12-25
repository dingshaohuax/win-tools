//! Logical layout and user actions. Every interactive area maps to a native
//! button, so keyboard navigation and accessibility names work without a mouse.
mod files;
mod network;
mod startup;
use crate::{
    actions::{Request, Target},
    arrows::{self, ArrowState},
    namespace::{self, Entry},
    render::{Box2D, Canvas, HEIGHT, WIDTH},
};
pub use startup::Filter;
use win_tools::files::{Setting, Settings};

const INK: u32 = 0x172844;
const MUTED: u32 = 0x566982;
const BLUE: u32 = 0x1D64D9;
const GREEN: u32 = 0x087E66;
const PER_PAGE: usize = 4;
const SKY: &str = include_str!("../assets/sky.svg");
const SHORTCUT: &str = include_str!("../assets/shortcut.svg");
const COMPUTER: &str = include_str!("../assets/computer.svg");
const STARTUP: &str = include_str!("../assets/startup.svg");
const FILES: &str = include_str!("../assets/files.svg");
const NETWORK: &str = include_str!("../assets/network.svg");
const NEXT: &str = r##"<path d="M4 12h15m-6-6 6 6-6 6" fill="none" stroke="#286eea" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"##;
const BACK: &str = r##"<path d="M20 12H4m7-7-7 7 7 7" fill="none" stroke="#22446d" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"##;
const REFRESH: &str = r##"<path d="M20 10a8 8 0 1 0-1 7m1-13v6h-6" fill="none" stroke="#356199" stroke-width="2" stroke-linejoin="round" stroke-linecap="round"/>"##;
const SHIELD: &str = r##"<g fill="none" stroke="#5d7ba4" stroke-width="1.8" stroke-linejoin="round" stroke-linecap="round"><path d="M12 2 3.8 5.4v5q0 7 8.2 11.6 8.2-4.6 8.2-11.6v-5Z"/><path d="m8.4 11.5 2.5 2.5 4.8-5"/></g>"##;
const CHECK: &str = r##"<circle cx="12" cy="12" r="10" fill="#109479"/><path d="m7 12 3 3 7-7" fill="none" stroke="white" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"##;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    Home,
    Arrows,
    Entries(usize),
    Startup(Filter, usize),
    Files,
    Network,
}

impl Page {
    pub fn updates_in_place(self) -> bool {
        matches!(
            self,
            Self::Entries(_) | Self::Startup(..) | Self::Files | Self::Network
        )
    }
}

#[derive(Clone, Debug)]
pub enum Action {
    Open(Page),
    Refresh,
    Apply(Request, bool), // whether the operation requires UAC
    Error(String),
    Details(String),
    CloseStartup,
    SetDisplay(Setting, bool),
}

pub struct Model {
    pub page: Page,
    pub arrow: Result<ArrowState, String>,
    pub shell_predates_change: bool,
    pub entries: Result<Vec<Entry>, String>,
    pub startup: Result<Vec<win_tools::startup::Entry>, String>,
    pub files: Result<Settings, String>,
    pub network: Result<Vec<win_tools::network::Adapter>, String>,
    pub notice: Option<&'static str>,
    pub busy: bool,
}

impl Model {
    pub fn read(page: Page) -> Self {
        let mut model = Self {
            page,
            arrow: arrows::status(),
            shell_predates_change: win_tools::explorer::predates_arrow_change(),
            entries: if matches!(page, Page::Home | Page::Entries(_)) {
                namespace::scan()
            } else {
                Ok(vec![])
            },
            startup: if matches!(page, Page::Home | Page::Startup(..)) {
                win_tools::startup::scan()
            } else {
                Ok(vec![])
            },
            files: if matches!(page, Page::Home | Page::Files) {
                win_tools::files::read()
            } else {
                Ok(Settings::default())
            },
            // WMI discovery runs on the worker when the network page opens.
            network: Ok(vec![]),
            notice: None,
            busy: false,
        };
        if let Page::Entries(i) = page {
            model.select_entries(i);
        }
        if let Page::Startup(filter, index) = page {
            model.select_startup(filter, index);
        }
        model
    }

    pub fn select_entries(&mut self, index: usize) {
        let count = self.entries.as_ref().map_or(0, Vec::len);
        self.page = Page::Entries(index.min(count.saturating_sub(1) / PER_PAGE));
        self.notice = None;
    }

    /// Apply the worker's readback in place, including partial batch results.
    /// An entry with neither a visible item nor a backup is no longer listed.
    pub fn merge_entries(&mut self, ids: &[String], mut updated: Vec<Entry>) {
        let (Page::Entries(index), Ok(items)) = (self.page, &mut self.entries) else {
            return;
        };
        items.retain_mut(|entry| {
            if !ids.contains(&entry.id) {
                return true;
            }
            let Some(pos) = updated.iter().position(|new| new.id == entry.id) else {
                return false;
            };
            *entry = updated.swap_remove(pos);
            true
        });
        self.select_entries(index);
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub struct Interaction {
    pub hovered: Option<usize>,
    pub focused: Option<usize>,
    pub pressed: bool,
}

pub struct Button {
    pub rect: Box2D,
    pub name: String,
    pub action: Action,
    pub enabled: bool,
    // Single-row actions keep the entry key. Bulk actions have a stable
    // position even when their selection changes on each toggle.
    entry_id: Option<String>,
}

impl Button {
    pub fn same_slot(&self, next: &Self) -> bool {
        if self.rect != next.rect {
            return false;
        }
        match (&self.action, &next.action) {
            (Action::Apply(a, _), Action::Apply(b, _)) => match (&a.target, &b.target) {
                (Target::Startup(left), Target::Startup(right)) => left == right,
                (Target::Entries(_), Target::Entries(_)) => self.entry_id == next.entry_id,
                (Target::DisableAllStartup(_), Target::DisableAllStartup(_)) => true,
                (Target::Network(a, _), Target::Network(b, _)) => a == b,
                _ => a.target == b.target,
            },
            (Action::Details(a), Action::Details(b)) => a == b,
            (Action::SetDisplay(a, _), Action::SetDisplay(b, _)) => a == b,
            (a, b) => std::mem::discriminant(a) == std::mem::discriminant(b),
        }
    }
}

pub struct View {
    pub canvas: Canvas,
    pub buttons: Vec<Button>,
    input: Interaction,
    busy: bool,
}

impl View {
    pub fn build(model: &Model, input: Interaction) -> Self {
        let mut view = Self {
            canvas: Canvas::default(),
            buttons: vec![],
            input,
            busy: model.busy,
        };
        view.canvas
            .panel([0, 0, WIDTH, HEIGHT], 0, "#f4f7fc", "none");
        let tip = match model.page {
            Page::Home => {
                view.home(model);
                "更改可随时恢复，不会删除文件或卸载应用"
            }
            Page::Arrows => {
                view.arrow_page(&model.arrow, model.shell_predates_change);
                "更改前请先完成文件复制或移动。任务栏会短暂消失，文件夹窗口可能关闭。"
            }
            Page::Entries(index) => {
                view.entries_page(&model.entries, index);
                "列表不含设备和盘符。若显示未更新，请在“此电脑”中按 F5。"
            }
            Page::Startup(filter, index) => {
                view.startup_page(&model.startup, filter, index);
                "两个按钮都适用于全部分类和分页。点击应用名称可查看程序路径。"
            }
            Page::Files => {
                view.files_page(&model.files);
                "设置仅对当前用户生效。若文件夹显示未更新，请在资源管理器中按 F5。"
            }
            Page::Network => {
                view.network_page(&model.network);
                "更改需要管理员权限，对所有用户生效。关闭网卡会断开相应的网络连接。"
            }
        };
        view.footer(model, tip);
        // Paint a keyboard focus ring only after keyboard navigation.
        if let Some(button) = input
            .focused
            .and_then(|i| view.buttons.get(i))
            .filter(|b| b.enabled)
        {
            let [x, y, w, h] = button.rect;
            for inset in [2, 3] {
                view.canvas.panel(
                    [x + inset, y + inset, w - 2 * inset, h - 2 * inset],
                    if h > 100 { 14 } else { 6 },
                    "none",
                    "#0b409c",
                );
            }
        }
        view
    }

    fn control(&mut self, rect: Box2D, name: &str, action: Action, enabled: bool) -> bool {
        let enabled = enabled && !self.busy;
        let hover = enabled && self.input.hovered == Some(self.buttons.len());
        self.buttons.push(Button {
            rect,
            name: name.into(),
            action,
            enabled,
            entry_id: None,
        });
        hover
    }

    fn button(&mut self, rect: Box2D, label: &str, action: Action, primary: bool, enabled: bool) {
        let hot = self.control(rect, label, action, enabled);
        let (fill, border, text) = if !enabled || self.busy {
            ("#f1f4f8", "#e4eaf1", 0x8997ad)
        } else if primary {
            let fill = if hot && self.input.pressed {
                "#1144b2"
            } else if hot {
                "#1455cd"
            } else {
                "#2269eb"
            };
            (fill, fill, 0xffffff)
        } else if hot {
            (
                if self.input.pressed {
                    "#d2e6ff"
                } else {
                    "#edf5ff"
                },
                "#8ebafd",
                BLUE,
            )
        } else {
            ("white", "#cddbeb", BLUE)
        };
        self.canvas.panel(rect, 9, fill, border);
        self.canvas
            .center(rect, label, if rect[3] >= 40 { -15 } else { 14 }, text);
    }

    fn footer(&mut self, model: &Model, tip: &str) {
        let success = model.notice.is_some() && !model.busy;
        self.canvas
            .art(37, 443, 0.84, if success { CHECK } else { SHIELD });
        self.canvas.label(
            [65, 436, 583, 34],
            if model.busy {
                model.notice.unwrap_or("正在应用更改，请稍候…")
            } else {
                model.notice.unwrap_or(tip)
            },
            13,
            if success { GREEN } else { MUTED },
        );
        let area = [658, 435, 106, 36];
        if self.control(area, "刷新状态", Action::Refresh, true) {
            self.canvas.panel(area, 9, "#e3edfb", "none");
        }
        self.canvas.art(672, 444, 0.77, REFRESH);
        self.canvas
            .label([697, 435, 66, 36], "刷新状态", 14, 0x36577e);
    }

    fn switch(&mut self, y: i32, state: &str, on: bool, hot: bool) {
        let fill = match (on, hot) {
            (true, true) => "#134cbb",
            (true, false) => "#2269eb",
            (false, true) => "#8496af",
            (false, false) => "#b1bfd2",
        };
        self.canvas.center(
            [618, y - 25, 66, 49],
            state,
            14,
            if on { BLUE } else { MUTED },
        );
        self.canvas.panel([693, y - 12, 46, 24], 12, fill, "none");
        self.canvas.panel(
            [if on { 718 } else { 696 }, y - 9, 18, 18],
            9,
            "white",
            "none",
        );
    }

    fn home(&mut self, model: &Model) {
        self.canvas.illustration([0, 0, 800, 246], 1.0, SKY);
        self.canvas.label([38, 38, 350, 50], "系统工具箱", -32, INK);
        self.canvas.label(
            [40, 89, 440, 28],
            "管理 Windows 桌面、文件、自启应用和网络",
            15,
            MUTED,
        );
        let (arrow_status, arrow_color) = match model.arrow {
            Ok(ArrowState::LegacyHidden) => ("透明图标需要修复", "#db9222"),
            Ok(_) if model.shell_predates_change => ("等待桌面刷新", "#db9222"),
            Ok(ArrowState::Default) => ("使用默认箭头", "#15ad8a"),
            Ok(ArrowState::Hidden) => ("已设为隐藏箭头", "#7193b9"),
            Ok(ArrowState::Custom) => ("已自定义", "#4085f3"),
            Err(_) => ("读取失败", "#dd823f"),
        };
        let (entry_status, entry_color) = match &model.entries {
            Ok(items) if items.is_empty() => ("未发现可管理的入口".into(), "#7193b9"),
            Ok(items) => {
                let hidden = items.iter().filter(|item| item.hidden).count();
                if hidden == 0 {
                    (format!("可管理 {} 个入口", items.len()), "#4085f3")
                } else {
                    (format!("已隐藏 {hidden} / {} 个", items.len()), "#4085f3")
                }
            }
            Err(_) => ("读取失败".into(), "#dd823f"),
        };
        let (startup_status, startup_color) = match &model.startup {
            Ok(items) if items.is_empty() => ("未发现自启项".into(), "#7193b9"),
            Ok(items) => {
                let enabled = items.iter().filter(|e| e.enabled == Some(true)).count();
                (format!("已启用 {enabled} / {} 项", items.len()), "#15ad8a")
            }
            Err(_) => ("读取失败".into(), "#dd823f"),
        };
        let (file_status, file_color) = match &model.files {
            Ok(settings) => {
                let count = u8::from(settings.show_hidden) + u8::from(settings.show_extensions);
                (format!("已开启 {count} / 2 项"), "#8960e9")
            }
            Err(_) => ("读取失败".into(), "#dd823f"),
        };
        for (x, y, width, page, icon, title, description, status, dot) in [
            (
                36,
                142,
                354,
                Page::Arrows,
                SHORTCUT,
                "快捷方式小箭头",
                "隐藏或恢复快捷方式箭头",
                arrow_status,
                arrow_color,
            ),
            (
                410,
                142,
                354,
                Page::Entries(0),
                COMPUTER,
                "此电脑快捷入口",
                "管理网盘和下载工具等入口",
                &entry_status,
                entry_color,
            ),
            (
                36,
                288,
                230,
                Page::Startup(Filter::All, 0),
                STARTUP,
                "第三方软件自启",
                "选择登录时自动启动的应用",
                &startup_status,
                startup_color,
            ),
            (
                285,
                288,
                230,
                Page::Files,
                FILES,
                "文件显示管理",
                "显示隐藏文件和文件扩展名",
                &file_status,
                file_color,
            ),
            (
                534,
                288,
                230,
                Page::Network,
                NETWORK,
                "网络管理",
                "启用或禁用有线和无线网卡",
                "需管理员权限",
                "#159cff",
            ),
        ] {
            let area = [x, y, width, 128];
            let hot = self.control(
                area,
                &format!("{title}，{status}"),
                Action::Open(page),
                true,
            );
            self.card(area, hot);
            let left = if width == 230 {
                self.canvas
                    .illustration([x + 15, y + 10, 104, 92], 0.48, icon);
                self.canvas
                    .label([x + 73, y + 16, 149, 32], title, -19, INK);
                x + 20
            } else {
                self.canvas
                    .illustration([x + 15, y + 25, 104, 92], 0.82, icon);
                self.canvas
                    .label([x + 114, y + 16, 192, 32], title, -19, INK);
                x + 114
            };
            self.canvas.label(
                [left, y + 52, x + width - left - 12, 25],
                description,
                14,
                MUTED,
            );
            self.canvas.panel([left + 1, y + 92, 8, 8], 4, dot, "none");
            self.canvas.label(
                [left + 17, y + 82, x + width - left - 68, 28],
                status,
                13,
                0x435c7b,
            );
            self.canvas.panel(
                [x + width - 48, y + 81, 30, 30],
                15,
                if hot { "#d9eaff" } else { "#eff5ff" },
                "none",
            );
            self.canvas.art(x + width - 44, y + 85, 0.92, NEXT);
        }
    }

    fn card(&mut self, rect: Box2D, hot: bool) {
        let [x, y, w, h] = rect;
        self.canvas
            .panel([x + 1, y + 6, w - 2, h], 18, "#e9eff8", "none");
        self.canvas.panel([x, y + 3, w, h], 18, "#e4ebf5", "none");
        let border = if hot { "#73abff" } else { "#dce6f2" };
        self.canvas.panel(
            rect,
            18,
            if hot && self.input.pressed {
                "#f3f8ff"
            } else {
                "white"
            },
            border,
        );
    }

    fn heading(&mut self, title: &str, subtitle: &str) {
        let back = [36, 33, 40, 40];
        let hot = self.control(back, "返回工具箱", Action::Open(Page::Home), true);
        self.canvas
            .panel(back, 12, if hot { "#e4efff" } else { "white" }, "#d8e4f0");
        self.canvas.art(44, 41, 1.0, BACK);
        self.canvas.label([92, 30, 365, 44], title, -26, INK);
        self.canvas.label([93, 77, 650, 26], subtitle, 14, MUTED);
    }

    fn arrow_page(&mut self, state: &Result<ArrowState, String>, pending: bool) {
        self.heading(
            "快捷方式小箭头",
            "此设置影响所有用户。保存更改后会自动重启当前桌面的资源管理器。",
        );
        self.card([36, 126, 728, 290], false);
        let state = match state {
            Ok(state) => state,
            Err(e) => return self.error_panel(e),
        };
        let hidden = *state == ArrowState::Hidden;
        let repair = *state == ArrowState::LegacyHidden;
        let (title, description, command) = match state {
            ArrowState::LegacyHidden => (
                "透明图标需要修复",
                "旧版图标可能出现黑块或显示异常。",
                "修复并隐藏小箭头",
            ),
            ArrowState::Default => (
                "已设为显示小箭头",
                "隐藏前会自动备份当前设置。",
                "一键去除小箭头",
            ),
            ArrowState::Hidden => (
                "已设为隐藏小箭头",
                "恢复时会还原操作前的图标。",
                "一键恢复小箭头",
            ),
            ArrowState::Custom => (
                "已使用自定义图标",
                "去除前会备份原设置，方便恢复。",
                "一键去除小箭头",
            ),
        };
        self.canvas
            .panel([60, 150, 310, 242], 14, "#eef5ff", "none");
        self.canvas.center(
            [60, 170, 310, 28],
            if hidden {
                "恢复效果示意"
            } else {
                "隐藏效果示意"
            },
            -15,
            0x3d5f88,
        );
        for (x, with_arrow) in [(91, !hidden), (240, hidden)] {
            self.canvas
                .illustration([x, 226, 100, 80], 1.0, include_str!("../assets/folder.svg"));
            if with_arrow {
                self.canvas.art(x-2,270,1.0,r##"<rect x="1" y="1" width="29" height="29" fill="white" rx="5" stroke="#b6c8dd"/><path d="M6 23q0-13 11-13V5l9 8-9 8v-5q-7-1-11 7" fill="#2866c4"/>"##);
            }
            self.canvas.center(
                [x - 15, 317, 130, 28],
                if with_arrow {
                    "显示箭头"
                } else {
                    "隐藏箭头"
                },
                14,
                MUTED,
            );
        }
        self.canvas.art(203, 254, 1.0, NEXT);
        let top = if repair { 151 } else { 178 };
        self.canvas.label([410, top, 320, 40], title, -22, INK);
        self.canvas
            .label([410, top + 42, 320, 26], description, 15, MUTED);
        self.canvas.label(
            [410, top + 71, 335, 26],
            if repair {
                "修复会保留原有的箭头备份。"
            } else if pending {
                "设置保存后，资源管理器尚未重启。"
            } else {
                "快捷方式的目标和快捷键保持不变。"
            },
            14,
            if pending && !repair { 0x9b5806 } else { MUTED },
        );
        let arrow = |hide| {
            Action::Apply(
                Request {
                    target: Target::Arrow,
                    hide,
                },
                true,
            )
        };
        self.button(
            [410, top + 123, 310, 45],
            command,
            arrow(!hidden),
            true,
            true,
        );
        if repair {
            self.button(
                [410, 333, 310, 45],
                "恢复原有箭头设置",
                arrow(false),
                false,
                true,
            );
        }
    }

    fn error_panel(&mut self, message: &str) {
        self.canvas
            .center([72, 205, 656, 42], "暂时无法读取设置", -19, INK);
        self.canvas.center(
            [72, 248, 656, 32],
            "请查看错误详情，处理后刷新状态。",
            14,
            MUTED,
        );
        self.button(
            [330, 305, 140, 40],
            "查看详情",
            Action::Error(message.to_string()),
            false,
            true,
        );
    }

    fn entries_page(&mut self, entries: &Result<Vec<Entry>, String>, index: usize) {
        self.heading(
            "此电脑快捷入口",
            "可隐藏 Windows 当前在“此电脑”中显示的软件入口，也可恢复用本工具隐藏的入口。",
        );
        self.card([36, 126, 728, 290], false);
        let items = match entries {
            Err(e) => return self.error_panel(e),
            Ok(items) if items.is_empty() => {
                self.canvas
                    .illustration([356, 168, 104, 92], 0.86, COMPUTER);
                self.canvas
                    .center([66, 265, 668, 36], "没有可管理的快捷入口", -19, INK);
                self.canvas.center(
                    [66, 308, 668, 27],
                    "百度网盘、迅雷等软件的入口出现在“此电脑”后，即可在这里管理。",
                    14,
                    MUTED,
                );
                return;
            }
            Ok(items) => items,
        };
        let total = items.len();
        let pages = total.div_ceil(PER_PAGE);
        self.canvas.label(
            [60, 141, 172, 36],
            &format!("快捷入口  ({total})"),
            -16,
            INK,
        );
        if pages > 1 {
            for (x, target, text, enabled) in [
                (215, index.saturating_sub(1), "上一页", index > 0),
                (347, index + 1, "下一页", index + 1 < pages),
            ] {
                self.button(
                    [x, 143, 67, 32],
                    text,
                    Action::Open(Page::Entries(target)),
                    false,
                    enabled,
                );
            }
            self.canvas.center(
                [282, 143, 65, 32],
                &format!("{} / {pages}", index + 1),
                13,
                MUTED,
            );
        }
        for (x, hide, text) in [(521, false, "全部恢复"), (635, true, "全部隐藏")] {
            let list = items
                .iter()
                .filter(|e| if hide { !e.hidden } else { e.can_restore });
            let admin = list.clone().any(|e| e.requires_admin);
            let ids: Vec<_> = list.map(|e| e.id.clone()).collect();
            let enabled = !ids.is_empty();
            self.button(
                [x, 141, 104, 36],
                text,
                Action::Apply(
                    Request {
                        target: Target::Entries(ids),
                        hide,
                    },
                    admin,
                ),
                hide,
                enabled,
            );
        }
        for (i, entry) in items
            .iter()
            .skip(index * PER_PAGE)
            .take(PER_PAGE)
            .enumerate()
        {
            let y = 190 + i as i32 * 55;
            self.canvas.panel([60, y, 680, 1], 0, "#e8edf5", "none");
            self.entry_icon(60, y + 11, &entry.name);
            self.canvas.label([107, y, 208, 55], &entry.name, -15, INK);
            self.canvas.label(
                [322, y, 130, 55],
                if entry.requires_admin {
                    "所有用户"
                } else {
                    "当前用户"
                },
                13,
                MUTED,
            );
            let (label, color) = if entry.hidden {
                ("已隐藏", MUTED)
            } else if entry.can_restore {
                ("部分隐藏", BLUE)
            } else {
                ("已显示", GREEN)
            };
            self.canvas.label([470, y, 98, 55], label, 14, color);
            for (x, hide, cmd, enabled) in [
                (579, true, "隐藏", !entry.hidden),
                (665, false, "恢复", entry.can_restore),
            ] {
                if !enabled {
                    continue;
                }
                let area = [
                    if entry.can_restore && !entry.hidden {
                        x
                    } else {
                        665
                    },
                    y + 11,
                    74,
                    33,
                ];
                self.button(
                    area,
                    cmd,
                    Action::Apply(
                        Request {
                            target: Target::Entries(vec![entry.id.clone()]),
                            hide,
                        },
                        entry.requires_admin,
                    ),
                    false,
                    true,
                );
                let button = self.buttons.last_mut().unwrap();
                button.name = format!("{cmd}{}，{label}", entry.name);
                button.entry_id = Some(entry.id.clone());
            }
        }
    }

    fn entry_icon(&mut self, x: i32, y: i32, name: &str) {
        let (bg, ink, path) = if name.contains("下载") {
            ("#e6f8f6", "#0d9b90", "M17 7v15m-6-6 6 6 6-6M8 24v3h18v-3")
        } else if name.contains("照片") {
            (
                "#f2ebff",
                "#8851de",
                "M9 8h16q2 0 2 2v14q0 2-2 2H9q-2 0-2-2V10q0-2 2-2M8 23l6-6 4 4 4-4 5 5M20 13h1",
            )
        } else {
            (
                if name.contains("123") {
                    "#e2f6ff"
                } else {
                    "#e8f1ff"
                },
                "#2879ee",
                "M10 24a5 5 0 0 1 0-10 7.2 7.2 0 0 1 14 0 5 5 0 0 1 0 10Z",
            )
        };
        self.canvas.panel([x, y, 34, 34], 10, bg, "none");
        self.canvas.art(x,y,1.0,&format!(r#"<path d="{path}" fill="none" stroke="{ink}" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"/>"#));
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn mock(page: Page) -> Model {
        Model {
            page,
            arrow: Ok(ArrowState::Default),
            shell_predates_change: false,
            entries: Ok(Vec::new()),
            startup: Ok(Vec::new()),
            files: Ok(Settings::default()),
            network: Ok(vec![]),
            busy: false,
            notice: None,
        }
    }

    #[test]
    fn file_display_switches_only_toggle_their_own_option() {
        let mut model = mock(Page::Files);
        let switches = |model: &Model| {
            View::build(model, Interaction::default())
                .buttons
                .into_iter()
                .filter_map(|button| match button.action {
                    Action::SetDisplay(setting, show) if button.enabled => Some((setting, show)),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        for show_hidden in [false, true] {
            for show_extensions in [false, true] {
                model.files = Ok(Settings {
                    show_hidden,
                    show_extensions,
                });
                assert_eq!(
                    switches(&model),
                    [
                        (Setting::Hidden, !show_hidden),
                        (Setting::Extensions, !show_extensions),
                    ]
                );
            }
        }
        model.busy = true;
        assert!(switches(&model).is_empty());
        model.busy = false;
        model.files = Err("拒绝访问".into());
        assert!(switches(&model).is_empty());
    }

    pub(crate) fn startup_fixture() -> Model {
        use win_tools::startup::{Entry as App, Source};
        let mut model = mock(Page::Startup(Filter::All, 0));
        model.startup = Ok((0..7)
            .map(|i| App {
                id: format!("app-{i}"),
                source: Source::UserRun,
                key_name: format!("Demo{i}"),
                name: format!("测试应用 {i}"),
                publisher: "示例".into(),
                path: format!(r"C:\WinToolsFixture\app-{i}.exe").into(),
                enabled: Some(true),
            })
            .collect());
        model
    }

    fn requests(model: &Model) -> Vec<(Request, bool)> {
        View::build(model, Interaction::default())
            .buttons
            .into_iter()
            .filter_map(|button| match button.action {
                Action::Apply(request, admin) if button.enabled => Some((request, admin)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn network_switches_follow_administrative_state_and_require_elevation() {
        use win_tools::network::{Adapter, Kind::*};
        let mut model = mock(Page::Network);
        let device = |kind, id: u128, enabled| Adapter {
            kind,
            id: id.into(),
            name: "测试设备".into(),
            enabled,
            connected: false,
        };
        let toggle = |kind, id: u128, hide| {
            (
                Request {
                    target: Target::Network(kind, vec![id.into()]),
                    hide,
                },
                true,
            )
        };
        assert!(requests(&model).is_empty());
        for wired in [false, true] {
            for wireless in [false, true] {
                model.network = Ok(vec![
                    device(Wireless, 2, Some(wireless)),
                    device(Wired, 1, Some(wired)),
                ]);
                assert_eq!(
                    requests(&model),
                    [toggle(Wired, 1, wired), toggle(Wireless, 2, wireless)]
                );
            }
        }
        model.network = Ok(vec![device(Wireless, 2, Some(false))]);
        assert_eq!(requests(&model), [toggle(Wireless, 2, false)]);
        model.busy = true;
        assert!(requests(&model).is_empty());
        model.busy = false;
        model
            .network
            .as_mut()
            .unwrap()
            .push(device(Wireless, 3, None));
        assert!(requests(&model).is_empty());
        model.network = Err("读取失败".into());
        assert!(requests(&model).is_empty());
    }

    #[test]
    fn startup_page_filters_clamps_and_only_toggles_visible_writable_rows() {
        use win_tools::startup::{Entry as App, Source};
        let mut model = mock(Page::Home);
        let mut apps: Vec<_> = (0..8)
            .map(|n| App {
                id: n.to_string(),
                source: if n == 0 {
                    Source::MachineRun32
                } else {
                    Source::UserFolder
                },
                key_name: format!("{n}.lnk"),
                name: format!("测试 {n}"),
                publisher: "示例".into(),
                path: "test.exe".into(),
                enabled: Some(n != 0),
            })
            .collect();
        apps[1].enabled = None;
        model.startup = Ok(apps);
        assert!(
            View::build(&model, Interaction::default())
                .buttons
                .iter()
                .any(
                    |b| matches!(b.action, Action::Open(Page::Startup(Filter::All, 0)))
                        && b.name.contains("6 / 8")
                )
        );
        let toggle = |n: usize| {
            (
                Request {
                    target: Target::Startup(n.to_string()),
                    hide: n != 0,
                },
                n == 0,
            )
        };
        let batch = |last: usize| {
            (
                Request {
                    target: Target::DisableAllStartup((2..=last).map(|n| n.to_string()).collect()),
                    hide: true,
                },
                false,
            )
        };
        let can_exit = |m: &Model| {
            View::build(m, Interaction::default())
                .buttons
                .iter()
                .any(|b| b.enabled && matches!(b.action, Action::CloseStartup))
        };
        model.select_startup(Filter::All, 0);
        assert_eq!(
            requests(&model),
            [batch(7), toggle(0), toggle(2), toggle(3), toggle(4)]
        );
        model.select_startup(Filter::Enabled, usize::MAX);
        assert_eq!(model.page, Page::Startup(Filter::Enabled, 1));
        assert_eq!(requests(&model), [batch(7), toggle(7)]);
        model.startup.as_mut().unwrap()[7].enabled = Some(false);
        model.select_startup(Filter::Enabled, 1);
        assert_eq!(model.page, Page::Startup(Filter::Enabled, 0));
        model.select_startup(Filter::Disabled, 0);
        assert_eq!(
            requests(&model),
            [
                batch(6),
                toggle(0),
                (
                    Request {
                        target: Target::Startup("7".into()),
                        hide: false
                    },
                    false
                )
            ]
        );
        model.startup.as_mut().unwrap()[6].source = Source::MachineRun;
        assert_eq!(requests(&model)[0], (batch(6).0, true));
        for app in model.startup.as_mut().unwrap() {
            app.enabled = Some(false);
        }
        model.select_startup(Filter::Enabled, 0);
        assert!(requests(&model).is_empty());
        assert!(can_exit(&model));
        model.busy = true;
        assert!(!can_exit(&model));
        assert!(requests(&model).is_empty());
        model.busy = false;
        model.startup = Err("拒绝访问".into());
        assert!(!can_exit(&model));
        assert!(requests(&model).is_empty());
    }

    #[test]
    fn unavailable_or_busy_tools_never_offer_a_write() {
        let mut model = mock(Page::Entries(0));
        assert!(requests(&model).is_empty());
        model.entries = Err("拒绝访问".into());
        assert!(requests(&model).is_empty());
        model.page = Page::Arrows;
        model.arrow = Err("拒绝访问".into());
        assert!(requests(&model).is_empty());
        model.arrow = Ok(ArrowState::Default);
        model.busy = true;
        assert!(requests(&model).is_empty());
    }

    #[test]
    fn old_icon_can_be_upgraded_or_restored() {
        let mut model = mock(Page::Arrows);
        model.arrow = Ok(ArrowState::LegacyHidden);
        model.shell_predates_change = true;
        assert_eq!(
            requests(&model),
            [true, false].map(|hide| (
                Request {
                    target: Target::Arrow,
                    hide
                },
                true
            ))
        );
    }

    #[test]
    fn arrow_page_has_only_back_toggle_and_refresh_even_if_restart_is_pending() {
        let mut model = mock(Page::Arrows);
        for pending in [false, true] {
            model.shell_predates_change = pending;
            for state in [ArrowState::Default, ArrowState::Hidden, ArrowState::Custom] {
                model.arrow = Ok(state);
                let buttons = View::build(&model, Interaction::default()).buttons;
                assert_eq!(buttons.len(), 3);
                assert!(matches!(buttons[0].action, Action::Open(Page::Home)));
                assert!(matches!(buttons[1].action, Action::Apply(_, true)));
                assert!(matches!(buttons[2].action, Action::Refresh));
            }
        }
    }

    #[test]
    fn arrow_command_follows_the_current_state() {
        let mut model = mock(Page::Arrows);
        for state in [ArrowState::Default, ArrowState::Custom, ArrowState::Hidden] {
            model.arrow = Ok(state);
            assert_eq!(
                requests(&model),
                vec![(
                    Request {
                        target: Target::Arrow,
                        hide: state != ArrowState::Hidden
                    },
                    true
                )]
            );
        }
    }

    #[test]
    fn bulk_actions_include_other_pages_and_only_eligible_entries() {
        let mut model = mock(Page::Entries(1));
        model.entries = Ok((0..5)
            .map(|n| Entry {
                id: n.to_string(),
                name: format!("测试 {n}"),
                hidden: n == 0,
                can_restore: n == 0 || n == 4,
                requires_admin: n == 3,
            })
            .collect());
        let list = requests(&model);
        let action = |hide: bool, ids: &[&str], admin: bool| {
            (
                Request {
                    hide,
                    target: Target::Entries(ids.iter().map(|s| s.to_string()).collect()),
                },
                admin,
            )
        };
        assert_eq!(
            list,
            vec![
                action(false, &["0", "4"], false),
                action(true, &["1", "2", "3", "4"], true),
                action(true, &["4"], false),
                action(false, &["4"], false),
            ]
        );
    }
}
