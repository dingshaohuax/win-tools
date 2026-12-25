# WinTools

[下载最新版 WinTools.exe](https://github.com/dingshaohuax/win-tools/releases/latest/download/WinTools.exe) · [查看所有版本](https://github.com/dingshaohuax/win-tools/releases)

用 Rust 编写的 Windows 桌面工具箱。双击 `dist\WinTools.exe` 运行，启动时只读取设置。发布版面向 64 位 Windows 10 及 Windows 11，使用 Windows 原生窗口，图标和插画均已内嵌。

![工具箱首页，显示可管理的软件入口数量](docs/home.png)

## 使用

如果已用 0.1.0 隐藏箭头，请关闭旧版并打开新版。进入「快捷方式小箭头」，选择「修复并隐藏小箭头」。程序会更换透明图标，保留之前备份的设置。若只想撤销旧版的更改，可以直接选择「恢复原有箭头设置」。

- **快捷方式小箭头**　点击「一键去除小箭头」隐藏覆盖图标。再次进入同一页面，点击「一键恢复小箭头」恢复此前的设置。若原来使用了自定义图标，恢复时会保留它。操作影响所有用户，需要管理员权限。
- **此电脑快捷入口**　可隐藏的项目以 Windows 当前在「此电脑」中列出的软件入口为准，例如百度网盘和迅雷下载。列表不含设备、盘符和系统文件夹。点击「隐藏」不会删除文件或卸载软件，点击「恢复」即可重新显示入口。「全部隐藏」和「全部恢复」作用于所有页。
- **第三方软件自启**　按「全部」「已启用」「已禁用」筛选。点击应用名称查看发布者、启动项名称和程序路径，点击右侧开关启用或禁用自启。更改在下次登录时生效，不会立即启动或关闭应用，也不会重启资源管理器。支持鼠标滚轮和 Page Up、Page Down 翻页。
- **权限**　标为「当前用户」的项目通常无需提权。标为「所有用户」的项目会影响其他账户，可能弹出 Windows 管理员授权提示。更改快捷入口或自启项时请使用同一账户授权。
- **刷新**　应用会通知资源管理器更新显示。若入口未更新，在「此电脑」中按 F5 或重新打开窗口。箭头页展示已保存的设置和效果示意，桌面图标可能仍使用旧缓存。
- **自动重启资源管理器**　去除、恢复或修复小箭头前，请先完成文件复制和移动。保存成功并确认设置已变化后，程序会自动请求 Windows 重启当前桌面的资源管理器，无需再次确认。任务栏和桌面会短暂消失，文件夹窗口可能关闭。取消授权、保存失败、刷新状态和管理「此电脑」入口均不会触发重启。
- **若自动重启失败**　程序会保留已保存的箭头设置，不会强制结束进程。请保存手头的工作，注销 Windows 后重新登录。
- **键盘**　Tab 和 Shift+Tab 切换焦点，回车或空格执行按钮，Esc 或退格返回首页，F5 重新读取设置。

「恢复」仅适用于曾用本工具隐藏、且备份仍可用的项目。第三方应用更新时可能重新添加入口。若原项和备份同时存在，程序会保留两者并报告冲突。隐藏或恢复后，工具在后台核对所选入口，局部更新状态、操作按钮和底部提示。批量操作即使只有部分成功，列表也会显示核对后的结果。若其他软件修改了入口，按 F5 可重新扫描全部项目。

## 自启管理范围

![自启项的状态、来源和开关](docs/startup.png)

- **全部禁用**　按钮上的数字表示所有分类和分页中已启用的自启项数量。点击后统一禁用，下次登录时生效，当前应用继续运行。若列表变化或有项目写入失败，整批更改会撤销。可以随后用单项开关重新启用。
- **退出应用**　匹配当前账户和桌面会话中程序路径与列表相符的应用。即使已禁用自启或手动打开，仍会列入确认名单。确认后请求正常退出，保留自启设置。若应用仍在运行，可再次确认强制结束。强制结束可能丢失未保存的内容或中断同步，请先保存文件。

不会按文件名结束同名程序，也不会为退出应用申请管理员权限。无法核实身份、受保护或状态未知的项目会跳过。使用不同程序路径的子进程和由服务重新启动的应用可能继续运行。

扫描当前用户和所有用户的 Run 项（包括 32 位注册表视图），以及个人和公共启动文件夹里的 EXE 与快捷方式。仅列出能定位到本地程序的项目。通过文件位置、文件名和版本信息过滤 Windows 组件及 Microsoft 应用。发布者来自文件版本信息，未做数字签名验证。

不处理计划任务、系统服务、RunOnce、商店应用的独立启动任务、脚本和网络路径。无法识别的状态仅供查看。如果软件在更新后重新注册自启，按 F5 即可重新扫描。

自启开关在保存并核实后局部更新。切换单项时，应用会保留当前分类和页码，更新开关、计数及底部提示。在「已启用」或「已禁用」分类下，不再符合条件的应用会移出列表。如果当前页已空，会自动回到上一页。在任务管理器等其他工具中修改后，可按 F5 同步最新状态。

## 备份与范围

| 功能 | 保存方式 |
| --- | --- |
| 第三方软件自启 | 只更新 HKCU 或 HKLM 的 `Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved` 下对应的 Run、Run32 或 StartupFolder 状态。保留原始启动命令和快捷方式。 |
| 快捷方式小箭头 | 使用 64 位视图的 `HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\Shell Icons` 下的值 `29`。原始类型、数据或原本不存在的状态保存在 `HKLM\SOFTWARE\WinTools` 下的 `ShortcutArrow29.v1`，用注册表事务一起提交。 |
| 透明图标 | 写入系统程序文件目录下的 `WinTools Cache\blank-arrow-v2.ico`。旧图标和恢复后的缓存均予以保留，供尚未刷新的资源管理器读取。 |
| 此电脑快捷入口 | 在 HKCU 和 HKLM 的 `Software\Microsoft\Windows\CurrentVersion\Explorer\MyComputer\NameSpace` 下，按需将已识别的 `{CLSID}` 重命名为 `WinTools.Disabled.{CLSID}`。恢复时改回原名，保留原有子键和值。 |

删除 EXE 不会撤销已应用的设置。若要完全恢复显示，请先在工具内执行恢复。

## 开发和验证

使用 stable Rust 的 `x86_64-pc-windows-msvc` 工具链、Visual Studio C++ 构建工具和 Windows SDK。在项目根目录运行以下命令。

```powershell
cargo run --release --locked
cargo fmt --all -- --check
cargo clippy --all-targets --release --locked -- -D warnings
cargo test --release --locked
cargo build --release --locked
```

构建输出为 `target\release\win-tools.exe`，可单独复制运行。注册表集成测试在独立进程中将 HKCU 和 HKLM 映射到临时测试键，核验映射后才进行写入，结束时清理测试数据。渲染测试可通过环境变量 `WIN_TOOLS_PREVIEWS` 指定已有目录，输出各页面在不同缩放比例下的预览图。

## 发布新版本

先更新 `Cargo.toml` 的版本号并运行 `cargo check` 同步 `Cargo.lock`。将改动提交并推送到 `main` 后，在要发布的提交上创建并推送标签。

```powershell
$version = (cargo metadata --locked --no-deps --format-version 1 | ConvertFrom-Json).packages[0].version
git tag -a "v$version" -m "WinTools v$version"
git push origin "refs/tags/v$version"
```

[发布工作流](https://github.com/dingshaohuax/win-tools/actions/workflows/release.yml)仅由推送 `v` 开头的标签触发。它会核对标签与项目版本，在 Windows x64 上运行测试、编译并校验 EXE 版本。全部通过后，GitHub Release 会提供可直接下载的 `WinTools.exe`。
