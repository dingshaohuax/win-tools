use super::*;
use win_tools::network::{Adapter, Kind, toggle};

impl View {
    pub(super) fn network_page(&mut self, network: &Result<Vec<Adapter>, String>) {
        self.heading(
            "网络管理",
            "有线和无线可以同时开启。每个开关控制同一类型的所有物理网卡。",
        );
        self.card([36, 126, 728, 290], false);
        let adapters = match network {
            Ok(adapters) => adapters,
            Err(e) => return self.error_panel(e),
        };
        self.canvas.panel([60, 270, 680, 1], 0, "#e8edf5", "none");
        for (y, kind, caption, icon) in [
            (
                198,
                Kind::Wired,
                "以太网",
                include_str!("../../assets/ethernet.svg"),
            ),
            (
                343,
                Kind::Wireless,
                "Wi-Fi",
                include_str!("../../assets/wifi.svg"),
            ),
        ] {
            self.canvas
                .panel([60, y - 52, 128, 104], 14, "#eff5ff", "none");
            self.canvas.illustration([88, y - 44, 104, 92], 0.7, icon);
            self.canvas.center([76, y + 21, 96, 24], caption, 13, MUTED);
            self.canvas
                .label([214, y - 45, 380, 32], kind.name(), -19, INK);

            let group: Vec<_> = adapters.iter().filter(|a| a.kind == kind).collect();
            let names = group
                .iter()
                .map(|a| a.name.as_str())
                .collect::<Vec<_>>()
                .join("、");
            let total = group.len();
            let connected = group
                .iter()
                .filter(|a| a.connected && a.enabled == Some(true))
                .count();
            let Some((on, ids)) = toggle(&group) else {
                let (state, note) = if self.busy && adapters.is_empty() {
                    ("读取中", "正在读取网卡状态…".to_string())
                } else if group.is_empty() {
                    ("不可用", format!("未检测到{}网卡。", kind.name()))
                } else {
                    ("状态未知", "无法确认网卡状态，请稍后刷新。".to_string())
                };
                self.canvas.label([214, y - 5, 390, 24], &note, 14, MUTED);
                self.control(
                    [617, y - 21, 129, 42],
                    &format!("{}，{state}", kind.name()),
                    Action::Refresh,
                    false,
                );
                self.switch(y, state, false, false);
                continue;
            };
            self.canvas.label([214, y - 5, 390, 24], &names, 14, MUTED);
            let state = if !on {
                "已关闭"
            } else if ids.len() < total {
                "部分开启"
            } else {
                "已开启"
            };
            let link = if total > 1 {
                let enabled = if on { ids.len() } else { 0 };
                format!("共 {total} 块网卡，已启用 {enabled} 块，已连接 {connected} 块")
            } else if !on {
                "网卡已禁用".into()
            } else if connected > 0 {
                "已连接".into()
            } else {
                "未连接".into()
            };
            let (dot, color) = if connected > 0 {
                ("#15ad8a", GREEN)
            } else {
                ("#9db0c9", MUTED)
            };
            self.canvas.panel([215, y + 28, 8, 8], 4, dot, "none");
            self.canvas.label([231, y + 20, 372, 24], &link, 14, color);
            let hot = self.control(
                [617, y - 21, 129, 42],
                &format!("{}，{state}，{link}，{names}", kind.name()),
                Action::Apply(
                    Request {
                        target: Target::Network(kind, ids),
                        hide: on,
                    },
                    true,
                ),
                true,
            );
            self.switch(y, state, on, hot);
        }
    }
}
