# WinTools

WinTools 是用 Rust 编写的 Windows 桌面工具箱。你可以在一个窗口里整理「此电脑」入口、隐藏快捷方式小箭头、管理软件自启、调整文件显示选项，以及分别启用或禁用有线和无线网卡。

[下载最新版 WinTools.exe](https://github.com/dingshaohuax/win-tools/releases/latest/download/WinTools.exe) · [查看所有版本](https://github.com/dingshaohuax/win-tools/releases) · [从源码构建](#build)

适用于 **Windows 10 / 11 64 位系统**。下载后双击 `WinTools.exe` 即可运行，无需安装。程序使用 Windows 原生窗口，图标和插画均已内嵌。启动时只读取设置，需要管理员权限的更改会在操作时请求授权。

![WinTools 首页，展示五个工具的入口](docs/home.png)

## 功能一览

| 工具 | 用途 | 权限与范围 |
| --- | --- | --- |
| [网络管理](#network) | 分别控制有线和 Wi-Fi 网卡，查看连接状态 | 需要管理员权限，影响所有用户 |
| [文件显示管理](#files) | 显示隐藏文件和文件扩展名 | 仅当前用户，无需管理员权限 |
| [第三方软件自启](#startup) | 选择登录时启动的应用，或退出正在运行的应用 | 按自启项区分，退出应用无需提权 |
| [此电脑快捷入口](#entries) | 隐藏或恢复网盘、下载工具等软件入口 | 按入口区分当前用户和所有用户 |
| [快捷方式小箭头](#arrows) | 隐藏小箭头，或恢复原来的图标 | 需要管理员权限，影响所有用户 |

快捷入口和自启项旁会标注「当前用户」或「所有用户」。前者通常无需提权，后者需要管理员权限。出现授权提示时，请使用当前登录的账户授权。

按 `Tab` 或 `Shift+Tab` 切换焦点，按回车或空格执行操作。按 `Esc` 或退格键返回首页，按 `F5` 或点击「刷新状态」重新读取当前页面。

<a name="network"></a>

## 网络管理

从 **v0.1.10** 起，在首页打开「网络管理」，点击「有线」或「无线」右侧的开关。两者可以同时开启。每个开关控制同一类型的所有物理网卡，跳过虚拟网卡、VPN 隧道和蓝牙网络。

> **关闭前请确认连接方式。** 禁用网卡会断开所有用户通过它建立的连接，可能中断下载或远程桌面。WinTools 会先弹出确认框。远程操作时，请确保还有其他方式连接这台电脑。

![有线网卡已连接，无线网卡已开启但未连接](docs/network.png)

开关显示网卡是否启用，型号下方显示连接状态。图中的无线网卡已经开启，但还没有连接 Wi-Fi。连接后可按 `F5` 更新显示。

| 开关状态 | 含义和操作 |
| --- | --- |
| 已开启 | 该类型的网卡均已启用。点击开关并确认后可全部禁用。 |
| 已关闭 | 该类型的网卡均已禁用。点击开关可全部启用。 |
| 部分开启 | 同类网卡中只有一部分已启用。点击开关会关闭已启用的网卡，再次开启会启用全部同类网卡。 |
| 不可用 | 未检测到对应类型的网卡。接入设备后按 `F5` 刷新。 |
| 状态未知 | 无法确认网卡的启用状态。开关暂时不可操作，请稍后刷新。 |

更改后，WinTools 会重新读取网卡状态。多块网卡中若有一块操作失败，之前的更改可能已经生效，请按 `F5` 核对。

<a name="files"></a>

## 文件显示管理

![文件显示管理的两个独立开关](docs/files.png)

- **显示隐藏文件**　显示带隐藏属性的文件和文件夹。受保护的系统文件沿用 Windows 原有设置。
- **显示文件扩展名**　显示 `工作笔记.txt` 等完整文件名。关闭后，Windows 会隐藏已知文件类型的后缀。

两个开关只影响当前用户看到的内容，文件名和文件属性保持不变。若已打开的文件夹没有更新，请在资源管理器中按 `F5`。

<a name="startup"></a>

## 第三方软件自启

![自启项的状态、来源和开关](docs/startup.png)

按「全部」「已启用」「已禁用」筛选，使用鼠标滚轮或 `Page Up`、`Page Down` 翻页。点击应用名称可查看发布者、启动项名称和程序路径。右侧开关控制下次登录时是否启动应用，当前运行的应用不受影响。

页面顶部的两个按钮作用于**所有分类和分页**。

- **全部禁用**　按钮上的数字是当前可禁用的自启项数量。若列表发生变化或某项写入失败，整批更改会撤销。需要恢复时，逐项打开开关即可。
- **退出应用**　列出当前账户和桌面会话中程序路径匹配的应用，包括手动启动或已禁用自启的应用。确认后请求正常退出，自启设置保持不变。若仍有应用在运行，可再次确认强制结束。**强制结束可能丢失未保存的内容或中断同步。**

退出时会跳过无法核实身份、受保护或状态未知的项目。使用不同程序路径的子进程和由服务重新启动的应用可能继续运行。

**扫描范围**包括当前用户和所有用户的 Run 项（含 32 位注册表视图），以及个人和公共启动文件夹中的 EXE 和快捷方式。只列出能定位到本地程序的项目，按文件位置、文件名和版本信息过滤 Windows 组件及 Microsoft 应用。发布者来自文件版本信息，未经数字签名验证。

计划任务、系统服务、RunOnce、商店应用的独立启动任务、脚本和网络路径不在管理范围内。状态未知的项目仅供查看。在任务管理器中修改设置后，可按 `F5` 同步。

<a name="entries"></a>

## 此电脑快捷入口

![百度网盘、迅雷下载和 iCloud 照片的快捷入口](docs/entries.png)

列表包含 WinTools 能识别的「此电脑」软件入口，以及此前用本工具隐藏、仍可恢复的入口。设备、盘符和系统文件夹不在管理范围内。

点击「隐藏」可移除对应入口，文件和应用都会保留。点击「恢复」可重新显示有备份的入口。「全部隐藏」和「全部恢复」作用于所有分页。批量操作后，列表会显示各项的实际结果。

软件更新后可能重新添加入口。若原项与备份同时存在，WinTools 会保留两者并提示冲突。若「此电脑」窗口没有更新，请在该窗口按 `F5` 或重新打开窗口。

<a name="arrows"></a>

## 快捷方式小箭头

> **请先完成文件复制或移动。** 去除、恢复或修复小箭头后，WinTools 会在确认设置已变化时自动请求重启当前桌面的资源管理器。任务栏和桌面会短暂消失，文件夹窗口可能关闭。

![快捷方式小箭头已隐藏，可一键恢复原有设置](docs/arrows.png)

点击「一键去除小箭头」会先备份原设置。再次进入此页，点击「一键恢复小箭头」即可还原，包括此前使用的自定义图标。

页面展示的是已保存的设置和效果示意。若自动重启失败，WinTools 会保留已保存的设置，避免强制结束资源管理器。请保存工作，注销 Windows 后重新登录。

**从 0.1.0 升级**时，如果曾用旧版隐藏箭头，请关闭旧版并在新版中选择「修复并隐藏小箭头」。程序会更换透明图标并保留原备份。若想撤销旧版的更改，选择「恢复原有箭头设置」即可。

## 备份与范围

| 功能 | 保存方式 |
| --- | --- |
| 网络管理 | 通过 Windows 的 `MSFT_NetAdapter` 启用或禁用选中的物理网卡。保留 Wi-Fi 配置，不备份此前的开关组合。 |
| 文件显示管理 | 只修改 `HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced` 中所选的 `Hidden` 或 `HideFileExt`，保留 `ShowSuperHidden` 和其他设置。 |
| 第三方软件自启 | 只更新 HKCU 或 HKLM 的 `Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved` 下对应的 Run、Run32 或 StartupFolder 状态。保留原始启动命令和快捷方式。 |
| 快捷方式小箭头 | 使用 64 位视图的 `HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\Shell Icons` 下的值 `29`。原始类型、数据或原本不存在的状态保存在 `HKLM\SOFTWARE\WinTools` 下的 `ShortcutArrow29.v1`，用注册表事务一起提交。 |
| 透明图标 | 写入系统程序文件目录下的 `WinTools Cache\blank-arrow-v2.ico`。旧图标和恢复后的缓存均予以保留，供尚未刷新的资源管理器读取。 |
| 此电脑快捷入口 | 在 HKCU 和 HKLM 的 `Software\Microsoft\Windows\CurrentVersion\Explorer\MyComputer\NameSpace` 下，按需将已识别的 `{CLSID}` 重命名为 `WinTools.Disabled.{CLSID}`。恢复时改回原名，保留原有子键和值。 |

删除 `WinTools.exe` 后，已应用的设置仍会保留。若要撤销更改，请先恢复小箭头和快捷入口，再按需调整自启、文件显示和网卡开关。

<a name="build"></a>

## 开发和验证

安装 stable Rust 的 `x86_64-pc-windows-msvc` 工具链、Visual Studio C++ 构建工具和 Windows SDK。在项目根目录运行以下命令，生成的 `target\release\win-tools.exe` 可单独复制运行。

```powershell
cargo build --release --locked
```

用 `cargo run --release --locked` 启动应用。提交前可运行以下检查。

```powershell
cargo fmt --all -- --check
cargo clippy --all-targets --release --locked -- -D warnings
cargo test --release --locked
```

- **网络测试**　使用模拟网卡验证启停逻辑。页面渲染和导航测试只读取本机网卡状态，不会切换真实网卡。
- **注册表测试**　在独立进程中将 HKCU 和 HKLM 映射到临时测试键，核验映射后才写入，结束时清理测试数据。
- **界面预览**　将环境变量 `WIN_TOOLS_PREVIEWS` 设为已有目录，再运行渲染测试，即可生成各页面在 100%、125% 和 150% 缩放下的预览图。

## 发布新版本

先更新 `Cargo.toml` 的版本号并运行 `cargo check` 同步 `Cargo.lock`。将改动提交并推送到 `main` 后，在要发布的提交上创建并推送标签。

```powershell
$version = (cargo metadata --locked --no-deps --format-version 1 | ConvertFrom-Json).packages[0].version
git tag -a "v$version" -m "WinTools v$version"
git push origin "refs/tags/v$version"
```

[发布工作流](https://github.com/dingshaohuax/win-tools/actions/workflows/release.yml)仅由推送 `v` 开头的标签触发。它会核对标签与项目版本，在 Windows x64 上运行测试、编译并校验 EXE 版本。全部通过后，GitHub Release 会提供可直接下载的 `WinTools.exe`。
