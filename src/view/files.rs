use super::*;

const HIDDEN_FOLDER: &str = r##"
    <path d="M7 23 Q7 17 13 17 H31 L38 24 H65 Q71 24 71 30 V60
             Q71 66 65 66 H13 Q7 66 7 60Z"
          fill="#f7faff" stroke="#a4b8d2" stroke-width="2" stroke-dasharray="4 4"/>
    <path d="M27 43 Q39 28 51 43 Q39 58 27 43 M28 32 L50 54"
          fill="none" stroke="#7d96b7" stroke-width="3" stroke-linecap="round"/>
"##;
const DOCUMENT: &str = r##"
    <path d="M18 10 Q18 5 24 5 H50 L64 19 V59 Q64 65 58 65 H24 Q18 65 18 59Z"
          fill="#fff" stroke="#9abbf8" stroke-width="2"/>
    <path d="M50 5 V16 Q50 19 53 19 H64" fill="#d6e7ff" stroke="#9abbf8" stroke-width="2"/>
    <path d="M28 25 H48 M28 32 H55 M28 39 H48" stroke="#a2c3fa" stroke-width="3" stroke-linecap="round"/>
    <rect x="9" y="44" width="43" height="21" rx="5" fill="#3679ed"/>
"##;

impl View {
    pub(super) fn files_page(&mut self, files: &Result<Settings, String>) {
        self.heading(
            "文件显示管理",
            "选择在文件资源管理器中显示的内容。文件名和文件属性保持不变。",
        );
        self.card([36, 126, 728, 290], false);
        let settings = match files {
            Ok(value) => value,
            Err(e) => return self.error_panel(e),
        };
        self.canvas.panel([60, 270, 680, 1], 0, "#e8edf5", "none");
        for (y, setting, on, title, description, note) in [
            (
                198,
                Setting::Hidden,
                settings.show_hidden,
                "显示隐藏文件",
                "显示带有隐藏属性的文件和文件夹。",
                "受保护的系统文件仍按原有设置显示。",
            ),
            (
                343,
                Setting::Extensions,
                settings.show_extensions,
                "显示文件扩展名",
                "在文件名后显示 .txt、.jpg 等后缀。",
                "关闭后会隐藏已知文件类型的扩展名。",
            ),
        ] {
            self.canvas
                .panel([60, y - 52, 128, 104], 14, "#eff5ff", "none");
            let caption = match setting {
                Setting::Hidden if on => {
                    self.canvas.illustration(
                        [88, y - 40, 100, 80],
                        0.72,
                        include_str!("../../assets/folder.svg"),
                    );
                    "隐藏文件夹"
                }
                Setting::Hidden => {
                    self.canvas
                        .illustration([85, y - 51, 78, 70], 1.0, HIDDEN_FOLDER);
                    "不显示"
                }
                Setting::Extensions => {
                    self.canvas
                        .illustration([83, y - 47, 80, 70], 1.0, DOCUMENT);
                    self.canvas
                        .center([92, y - 3, 43, 21], "TXT", -12, 0xffffff);
                    if on {
                        "工作笔记.txt"
                    } else {
                        "工作笔记"
                    }
                }
            };
            self.canvas.center([76, y + 21, 96, 24], caption, 13, MUTED);
            self.canvas.label([214, y - 45, 380, 32], title, -19, INK);
            self.canvas
                .label([214, y - 5, 390, 24], description, 14, MUTED);
            self.canvas.label([214, y + 20, 390, 24], note, 14, MUTED);
            let state = if on { "已开启" } else { "已关闭" };
            let hot = self.control(
                [617, y - 21, 129, 42],
                &format!("{title}，{state}"),
                Action::SetDisplay(setting, !on),
                true,
            );
            self.switch(y, state, on, hot);
        }
    }
}
