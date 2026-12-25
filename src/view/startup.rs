use super::*;
use win_tools::startup::Entry as App;

const ROWS: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    All,
    Enabled,
    Disabled,
}

impl Filter {
    fn accepts(self, app: &App) -> bool {
        match self {
            Self::All => true,
            Self::Enabled => app.enabled == Some(true),
            Self::Disabled => app.enabled == Some(false),
        }
    }

    fn count(self, apps: &[App]) -> usize {
        apps.iter().filter(|app| self.accepts(app)).count()
    }
}

impl Model {
    // The writer (including the UAC helper) reads the committed values back
    // before reporting success. Apply just that verified update to the list.
    pub fn commit_startup(&mut self, request: &Request) {
        let Ok(items) = &mut self.startup else { return };
        for app in items {
            let selected = match &request.target {
                Target::Startup(id) => id == &app.id,
                Target::DisableAllStartup(ids) => ids.contains(&app.id),
                _ => false,
            };
            if selected {
                app.enabled = Some(!request.hide);
            }
        }
        if let Page::Startup(filter, index) = self.page {
            self.select_startup(filter, index);
        }
    }

    pub fn select_startup(&mut self, filter: Filter, index: usize) {
        let count = self.startup.as_ref().map_or(0, |apps| filter.count(apps));
        self.page = Page::Startup(filter, index.min(count.saturating_sub(1) / ROWS));
        self.notice = None;
    }
}

impl View {
    pub(super) fn startup_page(
        &mut self,
        list: &Result<Vec<App>, String>,
        filter: Filter,
        index: usize,
    ) {
        self.heading(
            "第三方软件自启",
            "「全部禁用」下次登录生效。「退出应用」立即关闭列表中正在运行的软件，保留自启设置。",
        );
        self.card([36, 114, 728, 308], false);
        let items = match list {
            Ok(items) => items,
            Err(e) => return self.error_panel(e),
        };
        // Take the full inventory here, before applying the selected tab and page.
        let enabled = items.iter().filter(|e| e.enabled == Some(true));
        let admin = enabled.clone().any(|e| e.source.machine());
        let ids: Vec<_> = enabled.map(|e| e.id.clone()).collect();
        let count = ids.len();
        self.button(
            [500, 33, 136, 40],
            &format!("全部禁用 ({count})"),
            Action::Apply(
                Request {
                    target: Target::DisableAllStartup(ids),
                    hide: true,
                },
                admin,
            ),
            true,
            count != 0,
        );
        // Disabled startup entries may still have live instances, especially
        // right after a successful bulk disable.
        self.button(
            [648, 33, 116, 40],
            "退出应用",
            Action::CloseStartup,
            false,
            items.iter().any(|e| e.enabled.is_some()),
        );
        for (x, mode, label) in [
            (54, Filter::All, "全部"),
            (155, Filter::Enabled, "已启用"),
            (256, Filter::Disabled, "已禁用"),
        ] {
            let rect = [x, 126, 96, 32];
            let name = format!("{label}  {}", mode.count(items));
            let hot = self.control(rect, &name, Action::Open(Page::Startup(mode, 0)), true);
            let active = mode == filter;
            if active || hot {
                self.canvas
                    .panel(rect, 9, if active { "#e5efff" } else { "#f2f6fe" }, "none");
            }
            self.canvas.center(
                rect,
                &name,
                if active { -14 } else { 14 },
                if active { BLUE } else { MUTED },
            );
        }
        let pages = filter.count(items).div_ceil(ROWS);
        if pages == 0 {
            self.canvas.illustration([355, 199, 104, 92], 0.86, STARTUP);
            let empty = match filter {
                Filter::All => "没有找到可管理的第三方自启项",
                Filter::Enabled => "没有已启用的自启项",
                Filter::Disabled => "没有已禁用的自启项",
            };
            self.canvas.center([50, 293, 700, 36], empty, -18, INK);
            return;
        }
        if pages > 1 {
            for (x, target, name, enabled) in [
                (538, index.saturating_sub(1), "上一页", index > 0),
                (674, index + 1, "下一页", index + 1 < pages),
            ] {
                self.button(
                    [x, 126, 68, 32],
                    name,
                    Action::Open(Page::Startup(filter, target)),
                    false,
                    enabled,
                );
            }
            self.canvas.center(
                [606, 126, 68, 32],
                &format!("{} / {pages}", index + 1),
                13,
                MUTED,
            );
        }
        for (i, app) in items
            .iter()
            .filter(|app| filter.accepts(app))
            .skip(index * ROWS)
            .take(ROWS)
            .enumerate()
        {
            let y = 168 + i as i32 * 49;
            self.canvas.panel([57, y, 685, 1], 0, "#e8edf5", "none");
            let info = format!(
                "{}\n{}\n\n{}\n{}\n\n程序路径\n{}",
                app.name,
                app.publisher,
                app.source.label(),
                app.key_name,
                app.path.display()
            );
            let hover = self.control(
                [55, y + 2, 312, 46],
                &format!("查看 {} 的详细信息", app.name),
                Action::Details(info),
                true,
            );
            self.canvas.app_icon([63, y + 9, 32, 32], &app.path);
            self.canvas.label(
                [108, y + 3, 252, 23],
                &app.name,
                -14,
                if hover { BLUE } else { INK },
            );
            self.canvas
                .label([108, y + 24, 252, 20], &app.publisher, 12, MUTED);
            self.canvas
                .label([385, y, 190, 49], app.source.label(), 13, MUTED);
            let Some(enabled) = app.enabled else {
                self.canvas
                    .center([611, y, 131, 49], "状态未知 · 只读", 13, MUTED);
                continue;
            };
            let (state, verb) = if enabled {
                ("已启用", "禁用")
            } else {
                ("已禁用", "启用")
            };
            let hot = self.control(
                [617, y + 5, 129, 40],
                &format!(
                    "{verb} {} 的自启，{state}，{}",
                    app.name,
                    app.source.label()
                ),
                Action::Apply(
                    Request {
                        target: Target::Startup(app.id.clone()),
                        hide: enabled,
                    },
                    app.source.machine(),
                ),
                true,
            );
            let fill = match (enabled, hot) {
                (true, true) => "#134cbb",
                (true, false) => "#2269eb",
                (false, true) => "#8496af",
                (false, false) => "#b1bfd2",
            };
            self.canvas.center(
                [618, y, 66, 49],
                state,
                14,
                if enabled { BLUE } else { MUTED },
            );
            self.canvas.panel([693, y + 13, 46, 24], 12, fill, "none");
            self.canvas.panel(
                [if enabled { 718 } else { 696 }, y + 16, 18, 18],
                9,
                "white",
                "none",
            );
        }
    }
}
