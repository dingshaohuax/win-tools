//! Win32 host. Keep mutable application state in the message loop, outside the
//! reentrant window procedure. Native child buttons own focus and click handling.
use crate::{
    actions::{self, Outcome, Request, Target},
    arrows::{self, ArrowState},
    render::{DisplayList, Frame, HEIGHT, Scale, WIDTH},
    view::{Action, Button, Interaction, Model, Page, View},
};
use std::{
    cell::{Cell, RefCell},
    io,
    ptr::{null, null_mut},
    sync::mpsc,
};
use win_tools::{explorer, namespace, network, running, startup};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::{DRAWITEMSTRUCT, WM_MOUSELEAVE},
            HiDpi::*,
            Input::KeyboardAndMouse::*,
            WindowsAndMessaging::*,
        },
    },
    core::w,
};

const CLICK: u32 = WM_APP + 1;
const DONE: u32 = WM_APP + 2;
const RESCALE: u32 = WM_APP + 3;
const RESTARTING: u32 = WM_APP + 4;
const STYLE: u32 = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;

thread_local! {
    static FRAME: RefCell<Option<Frame>> = const { RefCell::new(None) };
    static BUSY: Cell<bool> = const { Cell::new(false) };
}

pub fn alert(owner: HWND, message: &str) {
    let text: Vec<_> = message.encode_utf16().chain([0]).collect();
    unsafe {
        MessageBoxW(owner, text.as_ptr(), w!("WinTools"), MB_OK | MB_ICONWARNING);
    }
}

// SAFETY: Win32 provides the matching lParam structure for each system message.
// All application windows and their backing bitmap live on the UI thread.
unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_COMMAND if (wp >> 16) as u32 == BN_CLICKED && lp != 0 && !BUSY.get() => {
                PostMessageW(hwnd, CLICK, wp, lp);
                0
            }
            WM_PAINT => {
                let mut paint = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut paint);
                FRAME.with_borrow(|frame| {
                    if let Some(frame) = frame {
                        frame.paint(dc, paint.rcPaint, paint.rcPaint.left, paint.rcPaint.top);
                    }
                });
                EndPaint(hwnd, &paint);
                0
            }
            WM_PRINTCLIENT => {
                let mut rect = RECT::default();
                GetClientRect(hwnd, &mut rect);
                FRAME.with_borrow(|frame| {
                    if let Some(frame) = frame {
                        frame.paint(wp as HDC, rect, 0, 0);
                    }
                });
                0
            }
            WM_DRAWITEM => {
                let draw = &*(lp as *const DRAWITEMSTRUCT);
                let mut origin = POINT::default();
                MapWindowPoints(draw.hwndItem, hwnd, &mut origin, 1);
                FRAME.with_borrow(|frame| {
                    if let Some(frame) = frame {
                        frame.paint(draw.hDC, draw.rcItem, origin.x, origin.y);
                    }
                });
                1
            }
            WM_SETCURSOR if wp as HWND != hwnd && IsWindowEnabled(wp as HWND) != 0 => {
                SetCursor(LoadCursorW(null_mut(), IDC_HAND));
                1
            }
            WM_DPICHANGED => {
                let rect = *(lp as *const RECT);
                SetWindowPos(
                    hwnd,
                    null_mut(),
                    rect.left,
                    rect.top,
                    rect.right - rect.left,
                    rect.bottom - rect.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                PostMessageW(hwnd, RESCALE, wp, 0);
                0
            }
            WM_CLOSE if BUSY.get() => 0,
            WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

fn create_window() -> Result<HWND, String> {
    static REGISTERED: std::sync::OnceLock<Result<(), String>> = std::sync::OnceLock::new();
    let class = w!("WinTools.Desktop");
    unsafe {
        let instance = GetModuleHandleW(null());
        // DPI awareness and class registration belong to the process. Each
        // window can then use its own message loop and thread-local frame.
        REGISTERED
            .get_or_init(|| {
                SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(procedure),
                    hInstance: instance,
                    hIcon: LoadIconW(instance, std::ptr::without_provenance(1)),
                    hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                    lpszClassName: class,
                    ..Default::default()
                };
                if RegisterClassW(&wc) == 0 {
                    return Err(io::Error::last_os_error().to_string());
                }
                Ok(())
            })
            .clone()?;
        let title: Vec<_> = concat!("WinTools  ", env!("CARGO_PKG_VERSION"), "\0")
            .encode_utf16()
            .collect();
        let hwnd = CreateWindowExW(
            0,
            class,
            title.as_ptr(),
            STYLE,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            WIDTH,
            HEIGHT,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if hwnd.is_null() {
            return Err(io::Error::last_os_error().to_string());
        }
        Ok(hwnd)
    }
}

// Fit the compact fixed layout even on a small display with enlarged text.
fn position(hwnd: HWND, center: bool) -> Scale {
    unsafe {
        let dpi = GetDpiForWindow(hwnd);
        let mut bounds = RECT::default();
        AdjustWindowRectExForDpi(&mut bounds, STYLE, 0, 0, dpi);
        let border = (bounds.right - bounds.left, bounds.bottom - bounds.top);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut info);
        let work = info.rcWork;
        let (width, height) = (work.right - work.left, work.bottom - work.top);
        let scale = Scale(
            (dpi as f32 / 96.0)
                .min((width - border.0 - 12) as f32 / WIDTH as f32)
                .min((height - border.1 - 12) as f32 / HEIGHT as f32)
                .max(0.5),
        );
        let (w, h) = (scale.px(WIDTH) + border.0, scale.px(HEIGHT) + border.1);
        let flags = SWP_NOACTIVATE | SWP_NOZORDER | if center { 0 } else { SWP_NOMOVE };
        SetWindowPos(
            hwnd,
            null_mut(),
            work.left + (width - w) / 2,
            work.top + (height - h) / 2,
            w,
            h,
            flags,
        );
        scale
    }
}

type Report = (Result<Outcome, String>, &'static str);
type Completion = (Report, Option<Patch>);

enum Patch {
    Entries {
        ids: Vec<String>,
        rows: Vec<namespace::Entry>,
    },
    Network(Result<Vec<network::Adapter>, String>),
}

// A batch can partially succeed. Read affected IDs on the interactive
// user's worker even if the elevated helper already reported an error.
fn entry_result(ids: Vec<String>, report: Report) -> Completion {
    if matches!(report.0, Ok(Outcome::Cancelled | Outcome::Unchanged)) {
        return (report, None);
    }
    actions::refresh_computer();
    match namespace::scan_selected(&ids) {
        Ok(rows) => (report, Some(Patch::Entries { ids, rows })),
        Err(error) => {
            let message = match report.0 {
                Err(original) => format!("{original}\n\n{error}"),
                _ => format!("未能核实入口状态，请按 F5 重新读取。\n{error}"),
            };
            ((Err(message), ""), None)
        }
    }
}

fn confirm_disconnect(hwnd: HWND, kind: network::Kind, count: usize) -> bool {
    let name = kind.name();
    let body = format!(
        "确定要关闭{name}网络吗？\n\n这会禁用 {count} 块{name}网卡，断开所有用户在这些网卡上的连接。远程桌面和正在进行的下载可能会中断。"
    );
    let text: Vec<_> = body.encode_utf16().chain([0]).collect();
    unsafe {
        MessageBoxW(
            hwnd,
            text.as_ptr(),
            w!("关闭网络连接"),
            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
        ) == IDYES
    }
}

fn confirm_exit(hwnd: HWND, names: &[String], force: bool) -> bool {
    let list = names.join("、");
    let body = if force {
        format!(
            "以下应用仍在运行\n\n{list}\n\n强制结束可能丢失未保存的内容或中断同步。要强制结束这些应用吗？"
        )
    } else {
        format!(
            "即将退出 {} 个应用\n\n{list}\n\n包括手动打开或已禁用自启的应用。请先保存文件。此次操作不更改自启设置。\n\n现在退出这些应用吗？",
            names.len()
        )
    };
    let text: Vec<_> = body.encode_utf16().chain([0]).collect();
    let (title, icon) = if force {
        (w!("强制结束剩余应用"), MB_ICONWARNING)
    } else {
        (w!("退出自启应用"), MB_ICONINFORMATION)
    };
    unsafe { MessageBoxW(hwnd, text.as_ptr(), title, MB_YESNO | MB_DEFBUTTON2 | icon) == IDYES }
}

// Runs on the worker, never through the elevated settings helper.
fn close_startup(hwnd: HWND, ids: &[String]) -> Result<&'static str, String> {
    let mut apps = startup::scan()?;
    apps.retain(|app| ids.contains(&app.id) && app.enabled.is_some());
    if apps.len() != ids.len() {
        return Err("自启项已变化，请检查刷新后的列表再操作。".into());
    }
    let mut plan = running::Plan::discover(&apps)?;
    let names = plan.names();
    if names.is_empty() {
        return Ok("没有找到当前账户下正在运行的自启应用。");
    }
    if !confirm_exit(hwnd, &names, false) {
        return Ok("已取消退出应用。");
    }
    plan.request_close();
    let remaining = plan.names();
    if !remaining.is_empty() {
        if !confirm_exit(hwnd, &remaining, true) {
            return Ok("已跳过强制结束，部分应用可能仍在运行。");
        }
        plan.force_remaining();
        let failed = plan.names();
        if !failed.is_empty() {
            return Err(format!(
                "以下应用仍在运行，请在应用中手动退出。\n\n{}",
                failed.join("、")
            ));
        }
    }
    Ok("选中的应用已退出，自启设置未更改。")
}

// The GUI owns the restart. An elevated helper only writes settings, so it
// cannot restart Explorer a second time or in another user's session.
fn apply_settings(
    request: &Request,
    save: impl FnOnce() -> Result<Outcome, String>,
    mut read_arrow: impl FnMut() -> Result<ArrowState, String>,
    restart: impl FnOnce() -> Result<(), String>,
) -> Report {
    if let Target::Network(kind, _) = request.target {
        let notice = match (kind, request.hide) {
            (network::Kind::Wired, true) => "已关闭有线网络。",
            (network::Kind::Wired, false) => "已开启有线网卡。可稍后按 F5 查看连接状态。",
            (network::Kind::Wireless, true) => "已关闭无线网络。",
            (network::Kind::Wireless, false) => "已开启无线网卡。可稍后按 F5 查看连接状态。",
        };
        return (save(), notice);
    }
    if matches!(request.target, Target::DisableAllStartup(_)) {
        return (save(), "已禁用全部可管理的自启项。当前运行的应用不受影响。");
    }
    if matches!(request.target, Target::Startup(_)) {
        return (
            save(),
            if request.hide {
                "已禁用自启，下次登录时生效。"
            } else {
                "已启用自启，下次登录时生效。"
            },
        );
    }
    if matches!(request.target, Target::Entries(_)) {
        return (
            save(),
            "入口设置已更新。若未生效，请重新打开“此电脑”或注销后重新登录。",
        );
    }
    let apply = || -> Result<Outcome, String> {
        let before = read_arrow()?;
        let outcome = save()?;
        if !matches!(outcome, Outcome::Completed) {
            return Ok(outcome);
        }
        let after = read_arrow()
            .map_err(|e| format!("设置已保存，但无法核实结果，未重启资源管理器。\n{e}"))?;
        let expected = if request.hide {
            after == ArrowState::Hidden
        } else {
            matches!(after, ArrowState::Default | ArrowState::Custom)
        };
        if !expected {
            return Err("当前箭头设置与预期不符，未重启资源管理器。请刷新后重试。".into());
        }
        if before == after {
            return Ok(Outcome::Unchanged);
        }
        restart()
            .map_err(|e| format!("箭头设置已保存，但未能确认资源管理器自动重启成功。\n\n{e}"))?;
        Ok(Outcome::Completed)
    };
    (apply(), "箭头设置已保存，资源管理器已自动重启。")
}

struct Window {
    hwnd: HWND,
    scale: Scale,
    model: Model,
    buttons: Vec<(HWND, Button)>,
    display: DisplayList,
    pending: Option<Request>,
    input: Interaction,
    sender: mpsc::Sender<Completion>,
}

impl Window {
    fn new(sender: mpsc::Sender<Completion>) -> Result<Self, String> {
        let hwnd = create_window()?;
        let mut window = Self {
            hwnd,
            scale: position(hwnd, true),
            buttons: vec![],
            display: DisplayList::default(),
            pending: None,
            input: Interaction::default(),
            model: Model::read(Page::Home),
            sender,
        };
        window.repaint(true)?;
        Ok(window)
    }

    fn repaint(&mut self, rebuild: bool) -> Result<(), String> {
        if rebuild {
            self.input = Interaction::default();
        }
        let mut view = View::build(&self.model, self.input);
        if !rebuild {
            // A partially hidden entry has two actions. Adding or removing one
            // can shift the indices of otherwise unchanged controls.
            let retained = |i: usize| {
                let (_, old) = self.buttons.get(i)?;
                view.buttons
                    .iter()
                    .position(|new| new.enabled && old.same_slot(new))
            };
            let previous = self.input;
            self.input.focused = self.input.focused.and_then(retained);
            self.input.hovered = self.input.hovered.and_then(retained);
            if self.input != previous {
                view = View::build(&self.model, self.input);
            }
        }
        let display = std::mem::take(&mut view.canvas.display);
        let dirty = if rebuild {
            let buffer = view.canvas.finish(self.scale)?;
            FRAME.replace(Some(buffer));
            vec![[0, 0, WIDTH, HEIGHT]]
        } else {
            let dirty = self.display.changes(&display);
            if !dirty.is_empty() {
                FRAME.with_borrow(|frame| {
                    let dest = frame.as_ref().ok_or("无法读取窗口图像。")?;
                    view.canvas.patch(dest, self.scale, &dirty)
                })?;
            }
            dirty
        };
        self.display = display;
        self.sync_buttons(view.buttons, rebuild)?;
        for area in dirty {
            let rect = self.scale.rect(area);
            unsafe {
                RedrawWindow(
                    self.hwnd,
                    &rect,
                    null_mut(),
                    RDW_INVALIDATE | RDW_ALLCHILDREN,
                );
            }
        }
        Ok(())
    }

    fn sync_buttons(&mut self, next: Vec<Button>, rebuild: bool) -> Result<(), String> {
        let mut old = std::mem::take(&mut self.buttons);
        for (i, button) in next.into_iter().enumerate() {
            let child = if !rebuild
                && let Some(slot) = old.iter().position(|(_, prev)| prev.same_slot(&button))
            {
                let (hwnd, prev) = old.swap_remove(slot);
                unsafe {
                    if GetDlgCtrlID(hwnd) != (i + 1) as i32 {
                        SetWindowLongPtrW(hwnd, GWLP_ID, (i + 1) as isize);
                    }
                    if prev.name != button.name {
                        let text: Vec<_> = button.name.encode_utf16().chain([0]).collect();
                        SetWindowTextW(hwnd, text.as_ptr());
                    }
                    if prev.enabled != button.enabled {
                        EnableWindow(hwnd, i32::from(button.enabled));
                    }
                }
                hwnd
            } else {
                let child = self.create_button(i, &button)?;
                // A partial list replacement must retain the visual Tab order.
                if !rebuild {
                    let after = self.buttons.last().map_or(HWND_TOP, |(hwnd, _)| *hwnd);
                    unsafe {
                        SetWindowPos(
                            child,
                            after,
                            0,
                            0,
                            0,
                            0,
                            SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOREDRAW,
                        );
                    }
                }
                child
            };
            // Update the action even if the label and pixels stayed identical.
            self.buttons.push((child, button));
        }
        for (hwnd, _) in old {
            unsafe {
                DestroyWindow(hwnd);
            }
        }
        Ok(())
    }

    fn create_button(&self, i: usize, button: &Button) -> Result<HWND, String> {
        let label: Vec<_> = button.name.encode_utf16().chain([0]).collect();
        let rect = self.scale.rect(button.rect);
        let style = WS_CHILD
            | WS_VISIBLE
            | WS_TABSTOP
            | BS_OWNERDRAW as u32
            | if button.enabled { 0 } else { WS_DISABLED };
        let child = unsafe {
            CreateWindowExW(
                0,
                w!("BUTTON"),
                label.as_ptr(),
                style,
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                self.hwnd,
                (i + 1) as HMENU,
                GetModuleHandleW(null()),
                null(),
            )
        };
        if child.is_null() {
            return Err(io::Error::last_os_error().to_string());
        }
        Ok(child)
    }

    fn open(&mut self, page: Page, notice: Option<&'static str>) -> Result<(), String> {
        if page == Page::Network {
            let entering = self.model.page != page;
            if entering {
                self.model.page = page;
                self.model.network = Ok(vec![]);
            }
            self.model.busy = true;
            self.model.notice = Some("正在读取网卡状态…");
            self.repaint(entering)?;
            return self.work(move |_| {
                (
                    (Ok(Outcome::Completed), notice.unwrap_or_default()),
                    Some(Patch::Network(network::scan())),
                )
            });
        }
        let update_in_place = matches!(
            (self.model.page, page),
            (Page::Startup(..), Page::Startup(..))
                | (Page::Entries(_), Page::Entries(_))
                | (Page::Files, Page::Files)
        );
        self.model = Model::read(page);
        self.model.notice = notice;
        self.repaint(!update_in_place)
    }

    fn navigate_startup(
        &mut self,
        filter: crate::view::Filter,
        index: usize,
    ) -> Result<(), String> {
        self.model.select_startup(filter, index);
        self.repaint(false)
    }

    fn work(
        &mut self,
        operation: impl FnOnce(usize) -> Completion + Send + 'static,
    ) -> Result<(), String> {
        BUSY.set(true);
        // Serialize writes without disabling or recreating the page
        // during a short operation. The final state is painted once on DONE.
        if !self.model.page.updates_in_place() {
            self.model.busy = true;
            self.model.notice = None;
            self.repaint(false)?;
        }
        let sender = self.sender.clone();
        let hwnd = self.hwnd as usize;
        std::thread::spawn(move || {
            if sender.send(operation(hwnd)).is_ok() {
                unsafe {
                    PostMessageW(hwnd as HWND, DONE, 0, 0);
                }
            }
        });
        Ok(())
    }

    fn activate(&mut self, source: HWND) -> Result<(), String> {
        if BUSY.get() {
            return Ok(());
        }
        // Stale click messages from a previous page are ignored.
        let Some((_, button)) = self
            .buttons
            .iter()
            .find(|(hwnd, b)| *hwnd == source && b.enabled)
        else {
            return Ok(());
        };
        match button.action.clone() {
            Action::Open(Page::Entries(index)) if matches!(self.model.page, Page::Entries(_)) => {
                self.model.select_entries(index);
                self.repaint(false)?;
            }
            Action::Open(Page::Startup(filter, index))
                if matches!(self.model.page, Page::Startup(..)) =>
            {
                self.navigate_startup(filter, index)?;
            }
            Action::Open(page) => self.open(page, None)?,
            Action::Refresh => self.open(self.model.page, Some("已刷新当前状态"))?,
            Action::Error(error) => alert(self.hwnd, &error),
            Action::SetDisplay(setting, show) => {
                self.work(move |_| {
                    let result = actions::set_file_display(setting, show);
                    (
                        (
                            result,
                            "文件显示设置已保存。若文件夹显示未更新，请在资源管理器中按 F5。",
                        ),
                        None,
                    )
                })?;
            }
            Action::CloseStartup => {
                let ids: Vec<_> = self
                    .model
                    .startup
                    .as_ref()
                    .map_err(Clone::clone)?
                    .iter()
                    .filter(|e| e.enabled.is_some())
                    .map(|e| e.id.clone())
                    .collect();
                self.work(move |hwnd| {
                    (
                        match close_startup(hwnd as HWND, &ids) {
                            Ok(notice) => (Ok(Outcome::Completed), notice),
                            Err(error) => (Err(error), ""),
                        },
                        None,
                    )
                })?;
            }
            Action::Details(details) => {
                let text: Vec<_> = details.encode_utf16().chain([0]).collect();
                unsafe {
                    MessageBoxW(
                        self.hwnd,
                        text.as_ptr(),
                        w!("自启项详情"),
                        MB_OK | MB_ICONINFORMATION,
                    );
                }
            }
            Action::Apply(request, admin) => {
                if let Target::Network(kind, ids) = &request.target {
                    if request.hide && !confirm_disconnect(self.hwnd, *kind, ids.len()) {
                        return Ok(());
                    }
                    self.model.busy = true;
                    self.model.notice = Some("正在更改网卡状态，请稍候…");
                    self.repaint(false)?;
                }
                if matches!(self.model.page, Page::Startup(..)) {
                    self.pending = Some(request.clone());
                }
                self.work(move |hwnd| {
                    let report = apply_settings(
                        &request,
                        || {
                            if request.hide
                                && let Target::Entries(ids) = &request.target
                            {
                                crate::namespace::verify_visible(ids)?;
                            }
                            actions::execute(&request, admin, hwnd)
                        },
                        arrows::status,
                        || {
                            unsafe {
                                PostMessageW(hwnd as HWND, RESTARTING, 0, 0);
                            }
                            explorer::restart()
                        },
                    );
                    match request.target {
                        Target::Entries(ids) => entry_result(ids, report),
                        Target::Network(..) => (report, Some(Patch::Network(network::scan()))),
                        _ => (report, None),
                    }
                })?;
            }
        }
        Ok(())
    }

    fn finish_job(&mut self, (report, patch): Completion) -> Result<(), String> {
        match patch {
            Some(Patch::Entries { ids, rows }) => self.model.merge_entries(&ids, rows),
            Some(Patch::Network(adapters)) => {
                self.model.network = adapters;
                self.model.busy = false;
            }
            None => {}
        }
        self.complete(report)
    }

    fn complete(&mut self, (result, notice): Report) -> Result<(), String> {
        BUSY.set(false);
        if matches!(result, Ok(Outcome::Completed)) && self.model.page == Page::Arrows {
            actions::refresh_shell();
        }
        let tip = match &result {
            _ if self.model.page == Page::Network && self.model.network.is_err() => None,
            Ok(Outcome::Completed) if notice.is_empty() => None,
            Ok(Outcome::Completed) => Some(notice),
            Ok(Outcome::Unchanged) => Some("设置没有变化，无需重启资源管理器。"),
            Ok(Outcome::Cancelled) => Some("操作已取消"),
            _ => None,
        };
        if matches!(self.model.page, Page::Startup(..)) {
            let request = self.pending.take();
            match (&result, request) {
                (Ok(Outcome::Completed), Some(request)) => self.model.commit_startup(&request),
                (Err(_) | Ok(Outcome::Reported), _) => {
                    // A stale command or external change invalidates our snapshot.
                    self.model.startup = startup::scan();
                    if let Page::Startup(filter, index) = self.model.page {
                        self.model.select_startup(filter, index);
                    }
                }
                _ => {}
            }
        }
        if self.model.page == Page::Files {
            self.model.files = win_tools::files::read();
        }
        if self.model.page.updates_in_place() {
            self.model.notice = tip;
            self.repaint(false)?;
        } else {
            self.open(self.model.page, tip)?;
        }
        if let Err(message) = result {
            alert(self.hwnd, &message);
        }
        Ok(())
    }

    fn input(&mut self, msg: &MSG) -> Result<bool, String> {
        let previous = self.input;
        let mut consumed = false;
        let index = self
            .buttons
            .iter()
            .position(|(hwnd, b)| *hwnd == msg.hwnd && b.enabled);
        match msg.message {
            WM_MOUSEMOVE => {
                if self.input.hovered != index {
                    self.input.hovered = index;
                    if index.is_some() {
                        let mut tracking = TRACKMOUSEEVENT {
                            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: msg.hwnd,
                            dwHoverTime: 0,
                        };
                        unsafe {
                            TrackMouseEvent(&mut tracking);
                        }
                    }
                }
            }
            WM_MOUSELEAVE if self.input.hovered == index => self.input.hovered = None,
            WM_LBUTTONDOWN => {
                self.input.focused = None;
                self.input.pressed = index.is_some();
            }
            WM_LBUTTONUP => self.input.pressed = false,
            WM_MOUSEWHEEL if !BUSY.get() => {
                if let Page::Startup(filter, page) = self.model.page {
                    let delta = (msg.wParam >> 16) as i16;
                    let target = if delta > 0 {
                        page.saturating_sub(1)
                    } else {
                        page + 1
                    };
                    self.navigate_startup(filter, target)?;
                    consumed = true;
                }
            }
            WM_KEYDOWN if !BUSY.get() => {
                consumed = true;
                match msg.wParam as u16 {
                    VK_TAB => unsafe {
                        let next = GetNextDlgTabItem(
                            self.hwnd,
                            if index.is_some() {
                                msg.hwnd
                            } else {
                                null_mut()
                            },
                            (GetKeyState(VK_SHIFT as i32) < 0) as i32,
                        );
                        self.input.focused =
                            self.buttons.iter().position(|(hwnd, _)| *hwnd == next);
                        if self.input.focused.is_some() {
                            SetFocus(next);
                        }
                    },
                    VK_RETURN if index.is_some() => self.activate(msg.hwnd)?,
                    VK_PRIOR | VK_NEXT if matches!(self.model.page, Page::Startup(..)) => {
                        if let Page::Startup(filter, page) = self.model.page {
                            let target = if msg.wParam as u16 == VK_PRIOR {
                                page.saturating_sub(1)
                            } else {
                                page + 1
                            };
                            self.navigate_startup(filter, target)?;
                        }
                    }
                    VK_ESCAPE | VK_BACK if self.model.page != Page::Home => {
                        self.open(Page::Home, None)?
                    }
                    VK_F5 => self.open(self.model.page, Some("已刷新当前状态"))?,
                    _ => consumed = false,
                }
            }
            _ => {}
        }
        if self.input != previous {
            self.repaint(false)?;
        }
        Ok(consumed)
    }
}

pub fn run() -> Result<(), String> {
    let (sender, receiver) = mpsc::channel();
    let mut window = Window::new(sender)?;
    let hwnd = window.hwnd;
    unsafe {
        ShowWindow(hwnd, SW_SHOW);
    }
    let mut msg = MSG::default();
    loop {
        match unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) } {
            -1 => return Err(io::Error::last_os_error().to_string()),
            0 => break,
            _ => {}
        }
        match msg.message {
            CLICK => window.activate(msg.lParam as HWND)?,
            RESTARTING if window.model.busy => {
                window.model.notice = Some("设置已保存，正在自动重启资源管理器…");
                window.repaint(false)?;
            }
            DONE => {
                if let Ok(completion) = receiver.try_recv() {
                    window.finish_job(completion)?;
                }
            }
            RESCALE => {
                window.scale = position(hwnd, false);
                window.repaint(true)?;
            }
            _ => {
                if !window.input(&msg)? {
                    unsafe {
                        TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
            }
        }
    }
    FRAME.replace(None);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arrow_request(hide: bool) -> Request {
        Request {
            target: Target::Arrow,
            hide,
        }
    }

    #[test]
    fn pc_entries_reuse_controls_and_refresh_the_batch_selection() {
        use namespace::Entry;
        let (tx, rx) = mpsc::channel();
        let mut window = Window::new(tx).unwrap();
        let entry = |i: usize, hidden: bool| Entry {
            id: i.to_string(),
            name: format!("测试{i}"),
            hidden,
            can_restore: hidden,
            requires_admin: i == 4,
        };
        window.model.page = Page::Entries(1);
        window.model.entries = Ok((0..6).map(|i| entry(i, false)).collect());
        window.repaint(true).unwrap();
        let handles = |w: &Window| w.buttons.iter().map(|(hwnd, _)| *hwnd).collect::<Vec<_>>();
        let before = handles(&window);
        let i = window
            .buttons
            .iter()
            .position(|(_, b)| b.name.starts_with("隐藏测试4"))
            .unwrap();
        window.input.focused = Some(i);
        window.repaint(false).unwrap();
        let patch = |rows: Vec<Entry>| Patch::Entries {
            ids: rows.iter().map(|e| e.id.clone()).collect(),
            rows,
        };
        // Return a synthetic readback over the real worker channel. No registry
        // or Shell change notification is made by this test.
        let update = patch(vec![entry(4, true)]);
        window
            .work(move |_| ((Ok(Outcome::Completed), "已隐藏"), Some(update)))
            .unwrap();
        assert_eq!(handles(&window), before);
        assert!(
            window
                .buttons
                .iter()
                .find(|(_, b)| b.name == "全部隐藏")
                .unwrap()
                .1
                .enabled
        );
        window
            .finish_job(rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap())
            .unwrap();
        assert_eq!(window.model.page, Page::Entries(1));
        assert_eq!(handles(&window), before);
        assert_eq!(window.input.focused, Some(i));
        assert!(window.buttons[i].1.name.starts_with("恢复测试4"));
        let selection = |w: &Window, label: &str| {
            let (_, b) = w.buttons.iter().find(|(_, b)| b.name == label).unwrap();
            let Action::Apply(
                Request {
                    target: Target::Entries(ids),
                    ..
                },
                admin,
            ) = &b.action
            else {
                panic!("not an entry request")
            };
            (ids.clone(), *admin, b.enabled)
        };
        assert_eq!(
            selection(&window, "全部恢复"),
            (vec!["4".into()], true, true)
        );
        assert_eq!(
            selection(&window, "全部隐藏"),
            (
                ["0", "1", "2", "3", "5"].map(String::from).to_vec(),
                false,
                true
            )
        );
        window
            .finish_job(entry_result(vec!["4".into()], (Ok(Outcome::Cancelled), "")))
            .unwrap();
        assert_eq!(handles(&window), before);
        assert!(window.buttons[i].1.name.starts_with("恢复测试4"));
        let mut partial = entry(4, false);
        partial.can_restore = true;
        window
            .finish_job(((Ok(Outcome::Reported), ""), Some(patch(vec![partial]))))
            .unwrap();
        assert_eq!(window.buttons[i + 2].0, before[i + 1]);
        window
            .finish_job((
                (Ok(Outcome::Completed), "已恢复"),
                Some(patch(vec![entry(4, false)])),
            ))
            .unwrap();
        assert_eq!(handles(&window), before);
        assert_eq!(selection(&window, "全部恢复"), (vec![], false, false));
        assert!(window.buttons[i].1.name.starts_with("隐藏测试4"));
        let all = (0..6).map(|i| entry(i, true)).collect();
        window
            .finish_job(((Ok(Outcome::Completed), "全部隐藏"), Some(patch(all))))
            .unwrap();
        assert_eq!(handles(&window), before);
        assert_eq!(selection(&window, "全部隐藏"), (vec![], false, false));
        assert_eq!(selection(&window, "全部恢复").0.len(), 6);
        window
            .model
            .merge_entries(&["4".into(), "5".into()], vec![]);
        assert_eq!(window.model.page, Page::Entries(0));
        assert_eq!(window.model.entries.as_ref().unwrap().len(), 4);
        unsafe {
            DestroyWindow(window.hwnd);
        }
        FRAME.replace(None);
    }

    #[test]
    fn startup_completion_preserves_handles_and_rebinds_the_next_click() {
        use crate::view::{Filter, tests::startup_fixture};
        // All data below are synthetic. This window is never shown and none
        // of the button requests are ever passed to the settings writer.
        let (tx, _) = mpsc::channel();
        let mut window = Window::new(tx).unwrap();
        window.model = startup_fixture();
        window.repaint(true).unwrap();
        let handles = |w: &Window| w.buttons.iter().map(|(hwnd, _)| *hwnd).collect::<Vec<_>>();
        let before = handles(&window);
        let i = window
            .buttons
            .iter()
            .position(|(_, b)| {
                matches!(&b.action,
            Action::Apply(Request { target: Target::Startup(id), .. }, _) if id == "app-1")
            })
            .unwrap();
        let toggle = |w: &Window| {
            let Action::Apply(request, _) = &w.buttons[i].1.action else {
                panic!("missing switch")
            };
            request.clone()
        };
        window.input.focused = Some(i);
        window.repaint(false).unwrap();
        window.pending = Some(toggle(&window));
        window.complete((Ok(Outcome::Cancelled), "")).unwrap();
        assert!(toggle(&window).hide);
        window.pending = Some(toggle(&window));
        window.complete((Ok(Outcome::Completed), "已禁用")).unwrap();
        assert_eq!(handles(&window), before);
        assert_eq!(window.input.focused, Some(i));
        assert!(!toggle(&window).hide);
        assert!(window.buttons[i].1.name.starts_with("启用"));
        window.pending = Some(toggle(&window));
        window.complete((Ok(Outcome::Completed), "已启用")).unwrap();
        assert_eq!(handles(&window), before);
        assert!(toggle(&window).hide);

        window.navigate_startup(Filter::Enabled, 0).unwrap();
        window.input.focused = Some(i);
        window.pending = Some(toggle(&window));
        window.complete((Ok(Outcome::Completed), "已禁用")).unwrap();
        assert_ne!(handles(&window)[i], before[i]);
        assert_eq!(window.input.focused, None);
        assert_eq!(toggle(&window).target, Target::Startup("app-2".into()));
        unsafe {
            DestroyWindow(window.hwnd);
        }
        FRAME.replace(None);
    }

    #[test]
    fn network_changes_never_refresh_the_shell_or_restart_explorer() {
        for kind in [network::Kind::Wired, network::Kind::Wireless] {
            for hide in [true, false] {
                let (result, notice) = apply_settings(
                    &Request {
                        target: Target::Network(kind, vec![1.into()]),
                        hide,
                    },
                    || Ok(Outcome::Completed),
                    || panic!("unrelated arrow read"),
                    || panic!("unexpected Explorer restart"),
                );
                assert!(matches!(result, Ok(Outcome::Completed)));
                assert!(notice.contains(kind.name()));
                assert!(notice.contains(if hide { "关闭" } else { "开启" }));
            }
        }
    }

    #[test]
    fn startup_does_not_read_arrow_settings_or_restart_explorer() {
        let batch = Request {
            target: Target::DisableAllStartup(vec!["item".into()]),
            hide: true,
        };
        let (result, notice) = apply_settings(
            &batch,
            || Ok(Outcome::Completed),
            || panic!("unrelated arrow read"),
            || panic!("unexpected Explorer restart"),
        );
        assert!(matches!(result, Ok(Outcome::Completed)));
        assert!(notice.contains("全部"));
        for hide in [false, true] {
            let request = Request {
                target: Target::Startup("example".into()),
                hide,
            };
            let (result, notice) = apply_settings(
                &request,
                || Ok(Outcome::Completed),
                || panic!("unrelated arrow read"),
                || panic!("unexpected Explorer restart"),
            );
            assert!(matches!(result, Ok(Outcome::Completed)));
            assert!(notice.contains(if hide { "已禁用" } else { "已启用" }));
        }
    }

    #[test]
    fn automatic_restart_follows_a_verified_arrow_change_once() {
        use ArrowState::*;
        for (before, after, hide) in [
            (Default, Hidden, true),
            (Custom, Hidden, true),
            (LegacyHidden, Hidden, true),
            (Hidden, Default, false),
            (Hidden, Custom, false),
            (LegacyHidden, Default, false),
        ] {
            let current = Cell::new(before);
            let mut restarts = 0;
            let (result, _) = apply_settings(
                &arrow_request(hide),
                || {
                    current.set(after);
                    Ok(Outcome::Completed)
                },
                || Ok(current.get()),
                || {
                    assert_eq!(current.get(), after);
                    restarts += 1;
                    Ok(())
                },
            );
            assert!(matches!(result, Ok(Outcome::Completed)));
            assert_eq!(restarts, 1);
        }
    }

    #[test]
    fn no_restart_for_cancelled_failed_or_unchanged_operations() {
        let no_restart = || panic!("unexpected Explorer restart");
        for outcome in [
            Ok(Outcome::Cancelled),
            Ok(Outcome::Reported),
            Err("写入失败".into()),
        ] {
            let (result, _) = apply_settings(
                &arrow_request(true),
                || outcome,
                || Ok(ArrowState::Default),
                no_restart,
            );
            assert!(!matches!(result, Ok(Outcome::Completed)));
        }
        let completed = || Ok(Outcome::Completed);
        let (unchanged, _) = apply_settings(
            &arrow_request(true),
            completed,
            || Ok(ArrowState::Hidden),
            no_restart,
        );
        assert!(matches!(unchanged, Ok(Outcome::Unchanged)));
        let (mismatch, _) = apply_settings(
            &arrow_request(true),
            completed,
            || Ok(ArrowState::Default),
            no_restart,
        );
        assert!(mismatch.is_err());
        let entries = Request {
            target: Target::Entries(vec!["test".into()]),
            hide: true,
        };
        let (result, _) = apply_settings(
            &entries,
            completed,
            || panic!("unrelated arrow read"),
            no_restart,
        );
        assert!(matches!(result, Ok(Outcome::Completed)));
    }

    #[test]
    fn restart_failure_preserves_the_saved_choice_and_reports_it() {
        let current = Cell::new(ArrowState::Default);
        let (result, _) = apply_settings(
            &arrow_request(true),
            || {
                current.set(ArrowState::Hidden);
                Ok(Outcome::Completed)
            },
            || Ok(current.get()),
            || Err("重启失败".into()),
        );
        assert_eq!(current.get(), ArrowState::Hidden);
        let error = result.err().unwrap();
        assert!(error.contains("设置已保存") && error.contains("重启失败"));
    }

    #[test]
    fn keyboard_navigates_each_tool_and_returns_home() {
        // Drive only our own key handler with a hidden, process-local window.
        let (tx, rx) = mpsc::channel();
        let mut window = Window::new(tx).unwrap();
        let key = |window: &mut Window, code: u16| {
            let hwnd = window
                .input
                .focused
                .map_or(window.hwnd, |i| window.buttons[i].0);
            let msg = MSG {
                hwnd,
                message: WM_KEYDOWN,
                wParam: code.into(),
                ..Default::default()
            };
            assert!(window.input(&msg).unwrap());
            if BUSY.get() {
                assert_eq!(window.model.page, Page::Network);
                window
                    .finish_job(rx.recv_timeout(std::time::Duration::from_secs(15)).unwrap())
                    .unwrap();
            }
        };
        for (index, page) in [
            Page::Arrows,
            Page::Entries(0),
            Page::Startup(crate::view::Filter::All, 0),
            Page::Files,
            Page::Network,
        ]
        .iter()
        .enumerate()
        {
            for _ in 0..=index {
                key(&mut window, VK_TAB);
            }
            assert_eq!(window.input.focused, Some(index));
            assert!(matches!(window.buttons[index].1.action, Action::Open(_)));
            key(&mut window, VK_RETURN);
            assert_eq!(window.model.page, *page);
            key(&mut window, VK_F5);
            if *page != Page::Network || window.model.network.is_ok() {
                assert!(window.model.notice.is_some());
            }
            key(&mut window, VK_ESCAPE);
            assert_eq!(window.model.page, Page::Home);
        }
        unsafe {
            DestroyWindow(window.hwnd);
        }
        FRAME.replace(None);
    }
}
