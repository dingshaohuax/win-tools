//! Render static vector art into a top-down DIB. GDI draws icons and text last, so
//! labels use the system's Chinese typeface and native ClearType rasterizer.
mod diff;
mod icons;
pub use diff::DisplayList;

use resvg::{tiny_skia, usvg};
use std::{
    fmt::Write,
    path::{Path, PathBuf},
    ptr::null_mut,
    rc::Rc,
};
use windows_sys::{
    Win32::{Foundation::RECT, Graphics::Gdi::*},
    core::w,
};

pub const WIDTH: i32 = 800;
pub const HEIGHT: i32 = 488;
pub type Box2D = [i32; 4]; // x, y, width, height in design units

fn intersection(a: RECT, b: RECT) -> Option<RECT> {
    let r = RECT {
        left: a.left.max(b.left),
        top: a.top.max(b.top),
        right: a.right.min(b.right),
        bottom: a.bottom.min(b.bottom),
    };
    (r.left < r.right && r.top < r.bottom).then_some(r)
}

#[derive(Clone, Copy)]
pub struct Scale(pub f32);

impl Scale {
    pub fn px(self, logical: i32) -> i32 {
        (self.0 * logical as f32).round() as i32
    }

    pub fn rect(self, [x, y, w, h]: Box2D) -> RECT {
        RECT {
            left: self.px(x),
            top: self.px(y),
            right: self.px(x + w),
            bottom: self.px(y + h),
        }
    }
}

struct Label {
    area: Box2D,
    value: String,
    color: u32,
    size: i32,
    centered: bool,
}

#[derive(Default)]
pub struct Canvas {
    pub display: DisplayList,
    svg: String,
    // End offsets keep each self-contained illustration (including its
    // gradient definitions) or panel intact when selecting visible artwork.
    fragments: Vec<(usize, Box2D)>,
    icons: Vec<(Box2D, PathBuf)>,
    labels: Vec<Label>,
}

impl Canvas {
    pub fn art(&mut self, x: i32, y: i32, scale: f32, content: &str) {
        // Small symbols are drawn on grids of up to 34 by 34 units.
        self.illustration([x, y, 34, 34], scale, content);
    }

    pub fn illustration(&mut self, [x, y, w, h]: Box2D, scale: f32, content: &str) {
        let width = (w as f32 * scale).ceil() as i32;
        let height = (h as f32 * scale).ceil() as i32;
        self.display
            .record([x, y, width, height], ("svg", scale.to_bits(), content));
        let _ = write!(
            self.svg,
            r#"<g transform="translate({x} {y}) scale({scale})">{content}</g>"#
        );
        self.fragments.push((self.svg.len(), [x, y, width, height]));
    }

    pub fn panel(&mut self, [x, y, w, h]: Box2D, radius: i32, fill: &str, stroke: &str) {
        self.display
            .record([x, y, w, h], ("panel", radius, fill, stroke));
        let _ = write!(
            self.svg,
            r#"<rect x="{x}" y="{y}" width="{w}" height="{h}" rx="{radius}" fill="{fill}" stroke="{stroke}"/>"#
        );
        self.fragments.push((self.svg.len(), [x, y, w, h]));
    }

    pub fn app_icon(&mut self, area: Box2D, path: &Path) {
        self.display.record(area, ("icon", path));
        self.icons.push((area, path.to_owned()));
    }

    pub fn label(&mut self, area: Box2D, value: &str, size: i32, color: u32) {
        self.text(area, value, size, color, false)
    }

    pub fn center(&mut self, area: Box2D, value: &str, size: i32, color: u32) {
        self.text(area, value, size, color, true)
    }

    // Negative sizes select bold text.
    fn text(&mut self, area: Box2D, value: &str, size: i32, color: u32, centered: bool) {
        self.display
            .record(area, ("text", value, size, color, centered));
        self.labels.push(Label {
            area,
            value: value.into(),
            color,
            size,
            centered,
        });
    }

    pub fn finish(self, scale: Scale) -> Result<Frame, String> {
        let bounds = scale.rect([0, 0, WIDTH, HEIGHT]);
        self.prepare(scale, &[bounds])?.render(bounds)
    }

    pub fn patch(self, dest: &Frame, scale: Scale, dirty: &[Box2D]) -> Result<(), String> {
        let bounds = scale.rect([0, 0, WIDTH, HEIGHT]);
        let regions: Vec<_> = dirty
            .iter()
            .filter_map(|&area| intersection(bounds, scale.rect(area)))
            .collect();
        if regions.is_empty() {
            return Ok(());
        }
        let scene = self.prepare(scale, &regions)?;
        for region in regions {
            let tile = scene.render(region)?;
            if !tile.paint(dest.dc, region, 0, 0) {
                return Err("无法更新窗口图像。".into());
            }
        }
        Ok(())
    }

    fn prepare(mut self, scale: Scale, regions: &[RECT]) -> Result<Scene, String> {
        let visible = |rect| regions.iter().any(|&r| intersection(rect, r).is_some());
        let mut icons = Vec::new();
        for (area @ [x, y, w, h], path) in std::mem::take(&mut self.icons) {
            let rect = scale.rect(area);
            if !visible(rect) {
                continue;
            }
            let size = w.min(h);
            if let Some(icon) = icons::get(path, scale.px(size)) {
                icons.push((rect, icon));
            } else {
                self.art(x, y, size as f32 / 32.0, icons::FALLBACK);
            }
        }
        let mut svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="{WIDTH}" height="{HEIGHT}">"#
        );
        let mut start = 0;
        for (end, [x, y, w, h]) in self.fragments {
            // Include the outer stroke and its antialiased edge.
            if visible(scale.rect([x - 2, y - 2, w + 4, h + 4])) {
                svg.push_str(&self.svg[start..end]);
            }
            start = end;
        }
        svg.push_str("</svg>");
        let tree =
            usvg::Tree::from_str(&svg, &usvg::Options::default()).map_err(|e| e.to_string())?;
        Ok(Scene {
            tree,
            icons,
            labels: self.labels,
            scale,
        })
    }
}

struct Scene {
    tree: usvg::Tree,
    icons: Vec<(RECT, Rc<icons::Icon>)>,
    labels: Vec<Label>,
    scale: Scale,
}

impl Scene {
    fn render(&self, region: RECT) -> Result<Frame, String> {
        let (width, height) = (region.right - region.left, region.bottom - region.top);
        let mut image =
            tiny_skia::Pixmap::new(width as u32, height as u32).ok_or("无法创建画布。")?;
        image.fill(tiny_skia::Color::WHITE);
        // Translate in physical pixels after scaling, preserving the drawing
        // grid and the original text layout even for partially covered labels.
        let transform = tiny_skia::Transform::from_scale(self.scale.0, self.scale.0)
            .post_translate(-region.left as f32, -region.top as f32);
        resvg::render(&self.tree, transform, &mut image.as_mut());
        for pixel in image.data_mut().as_chunks_mut::<4>().0 {
            pixel.swap(0, 2); // RGBA -> BGRA
        }

        let frame = Frame::new(&image)?;
        let local = |rect: RECT| RECT {
            left: rect.left - region.left,
            top: rect.top - region.top,
            right: rect.right - region.left,
            bottom: rect.bottom - region.top,
        };
        for (rect, icon) in &self.icons {
            if intersection(*rect, region).is_some() {
                icon.draw(frame.dc, local(*rect));
            }
        }
        for label in &self.labels {
            let rect = self.scale.rect(label.area);
            if intersection(rect, region).is_some() {
                frame.draw_text(self.scale, label, local(rect));
            }
        }
        Ok(frame)
    }
}

pub struct Frame {
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
}

impl Frame {
    fn new(image: &tiny_skia::Pixmap) -> Result<Self, String> {
        let mut info = BITMAPINFO::default();
        info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = image.width() as i32;
        info.bmiHeader.biHeight = -(image.height() as i32);
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        // A 32-bit DIB has no row padding. The pixel slice is exactly width*height*4.
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            if dc.is_null() {
                return Err("无法创建设备上下文。".into());
            }
            let mut bits = null_mut();
            let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if bitmap.is_null() {
                DeleteDC(dc);
                return Err("无法创建窗口图像。".into());
            }
            std::ptr::copy_nonoverlapping(image.data().as_ptr(), bits.cast(), image.data().len());
            let previous = SelectObject(dc, bitmap);
            SetBkMode(dc, TRANSPARENT as i32);
            Ok(Self {
                dc,
                bitmap,
                previous,
            })
        }
    }

    fn draw_text(&self, scale: Scale, label: &Label, mut rect: RECT) {
        let text = label.value.encode_utf16().collect::<Vec<_>>();
        let flags = DT_SINGLELINE
            | DT_VCENTER
            | DT_NOPREFIX
            | DT_END_ELLIPSIS
            | if label.centered { DT_CENTER } else { DT_LEFT };
        unsafe {
            let font = CreateFontW(
                -scale.px(label.size.abs()),
                0,
                0,
                0,
                if label.size < 0 { 700 } else { 400 },
                0,
                0,
                0,
                DEFAULT_CHARSET.into(),
                0,
                0,
                CLEARTYPE_QUALITY.into(),
                0,
                w!("Microsoft YaHei UI"),
            );
            let previous = SelectObject(self.dc, font);
            SetTextColor(self.dc, label.color.swap_bytes() >> 8);
            DrawTextW(self.dc, text.as_ptr(), text.len() as i32, &mut rect, flags);
            SelectObject(self.dc, previous);
            DeleteObject(font);
        }
    }

    pub fn paint(&self, dest: HDC, rect: RECT, x: i32, y: i32) -> bool {
        unsafe {
            BitBlt(
                dest,
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                self.dc,
                x,
                y,
                SRCCOPY,
            ) != 0
        }
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::{Interaction, Model, Page, View};

    fn snapshot(frame: &Frame, scale: Scale) -> tiny_skia::Pixmap {
        let mut bitmap = BITMAP::default();
        // Copy after flushing queued draws so subsequent patches can reuse the DIB.
        unsafe {
            GdiFlush();
            assert_ne!(
                GetObjectW(
                    frame.bitmap,
                    size_of::<BITMAP>() as i32,
                    (&raw mut bitmap).cast()
                ),
                0
            );
            assert_eq!(bitmap.bmWidth, scale.px(WIDTH));
            assert_eq!(bitmap.bmHeight, scale.px(HEIGHT));
            assert_eq!(bitmap.bmWidthBytes, bitmap.bmWidth * 4);
            let bytes = std::slice::from_raw_parts(
                bitmap.bmBits.cast::<u8>(),
                (bitmap.bmWidthBytes * bitmap.bmHeight) as usize,
            );
            let mut copy =
                tiny_skia::Pixmap::new(bitmap.bmWidth as u32, bitmap.bmHeight as u32).unwrap();
            copy.data_mut().copy_from_slice(bytes);
            copy
        }
    }

    #[test]
    fn network_readback_patches_the_switch_and_link_without_changing_the_other_row() {
        use win_tools::network::{Adapter, Kind};
        let draw = |model: &Model| View::build(model, Interaction::default()).canvas;
        for scale in [Scale(1.0), Scale(1.25), Scale(1.5)] {
            let mut model = crate::view::tests::mock(Page::Network);
            model.network = Ok(vec![
                Adapter {
                    kind: Kind::Wired,
                    id: 1.into(),
                    name: "测试以太网".into(),
                    enabled: Some(true),
                    connected: true,
                },
                Adapter {
                    kind: Kind::Wireless,
                    id: 2.into(),
                    name: "测试 Wi-Fi".into(),
                    enabled: Some(true),
                    connected: false,
                },
            ]);
            let mut original = draw(&model);
            let display = std::mem::take(&mut original.display);
            let frame = original.finish(scale).unwrap();
            let wired = &mut model.network.as_mut().unwrap()[0];
            wired.enabled = Some(false);
            wired.connected = false;
            let next = draw(&model);
            let dirty = display.changes(&next.display);
            assert!(!dirty.is_empty());
            assert!(dirty.iter().all(|[_, y, _, h]| *y >= 126 && y + h <= 270));
            next.patch(&frame, scale, &dirty).unwrap();
            let full = draw(&model).finish(scale).unwrap();
            assert!(
                snapshot(&frame, scale).data() == snapshot(&full, scale).data(),
                "scale {}, dirty {dirty:?}",
                scale.0
            );
        }
    }

    #[test]
    fn file_display_switches_patch_only_their_own_row_at_each_scale() {
        use win_tools::files::Settings;
        let draw = |model: &Model| View::build(model, Interaction::default()).canvas;
        for scale in [Scale(1.0), Scale(1.25), Scale(1.5)] {
            let mut model = crate::view::tests::mock(Page::Files);
            let mut original = draw(&model);
            let mut display = std::mem::take(&mut original.display);
            let frame = original.finish(scale).unwrap();
            for (show_hidden, show_extensions, top) in [
                (true, false, 126),
                (true, true, 271),
                (false, true, 126),
                (false, false, 271),
            ] {
                model.files = Ok(Settings {
                    show_hidden,
                    show_extensions,
                });
                let mut next = draw(&model);
                let dirty = display.changes(&next.display);
                assert!(!dirty.is_empty());
                assert!(
                    dirty
                        .iter()
                        .all(|[_, y, _, h]| *y >= top && y + h <= top + 145),
                    "unrelated area invalidated: {dirty:?}"
                );
                display = std::mem::take(&mut next.display);
                next.patch(&frame, scale, &dirty).unwrap();
                let full = draw(&model).finish(scale).unwrap();
                assert!(
                    snapshot(&frame, scale).data() == snapshot(&full, scale).data(),
                    "scale {}, hidden {show_hidden}, extensions {show_extensions}, dirty {dirty:?}",
                    scale.0
                );
            }
        }
    }

    #[test]
    fn hiding_and_restoring_one_pc_entry_repaints_only_its_controls() {
        use win_tools::{arrows::ArrowState, namespace::Entry};
        let draw = |model: &Model| View::build(model, Interaction::default()).canvas;
        for scale in [Scale(1.0), Scale(1.25), Scale(1.5)] {
            let mut model = Model {
                page: Page::Entries(0),
                arrow: Ok(ArrowState::Default),
                shell_predates_change: false,
                entries: Ok(["百度网盘", "迅雷下载", "iCloud 照片"]
                    .into_iter()
                    .enumerate()
                    .map(|(i, name)| Entry {
                        id: i.to_string(),
                        name: name.into(),
                        hidden: false,
                        can_restore: false,
                        requires_admin: i != 1,
                    })
                    .collect()),
                startup: Ok(Vec::new()),
                files: Ok(Default::default()),
                network: Ok(Vec::new()),
                notice: None,
                busy: false,
            };
            let mut original = draw(&model);
            let mut display = std::mem::take(&mut original.display);
            let frame = original.finish(scale).unwrap();
            for hidden in [true, false] {
                let entry = &mut model.entries.as_mut().unwrap()[1];
                entry.hidden = hidden;
                entry.can_restore = hidden;
                let mut next = draw(&model);
                let dirty = display.changes(&next.display);
                // Only the bulk restore button and the middle row's right-hand
                // controls can change. Allow two logical pixels for antialiasing.
                assert!(dirty.iter().any(|[_, y, _, h]| *y <= 272 && y + h > 272));
                for &[x, y, _, h] in &dirty {
                    assert!(
                        x >= 468 && ((y >= 139 && y + h <= 179) || (y >= 243 && y + h <= 302)),
                        "unrelated area invalidated: {dirty:?}"
                    );
                }
                display = std::mem::take(&mut next.display);
                next.patch(&frame, scale, &dirty).unwrap();
                let full = draw(&model).finish(scale).unwrap();
                assert!(
                    snapshot(&frame, scale).data() == snapshot(&full, scale).data(),
                    "scale {}, hidden {hidden}, dirty {dirty:?}",
                    scale.0
                );
            }
        }
    }

    #[test]
    fn startup_switch_patches_only_changed_areas_at_each_scale() {
        use crate::view::{Filter, tests::startup_fixture};
        use win_tools::actions::{Request, Target};
        let draw = |model: &Model| View::build(model, Interaction::default()).canvas;
        for scale in [Scale(1.), Scale(1.25), Scale(1.5)] {
            for filter in [Filter::All, Filter::Enabled] {
                let mut model = startup_fixture();
                model.select_startup(filter, 0);
                let mut original = draw(&model);
                let display = std::mem::take(&mut original.display);
                let frame = original.finish(scale).unwrap();
                assert!(display.changes(&draw(&model).display).is_empty());
                model.commit_startup(&Request {
                    target: Target::Startup("app-1".into()),
                    hide: true,
                });
                model.notice = Some("已禁用自启，下次登录时生效。");
                let next = draw(&model);
                let dirty = display.changes(&next.display);
                let area: i32 = dirty.iter().map(|[_, _, w, h]| w * h).sum();
                if filter == Filter::All {
                    assert!(area < WIDTH * HEIGHT / 6, "{dirty:?}");
                    assert!(
                        dirty
                            .iter()
                            .all(|[x, y, _, _]| *y < 166 || *y > 416 || *x > 600)
                    );
                }
                next.patch(&frame, scale, &dirty).unwrap();
                let expected = draw(&model).finish(scale).unwrap();
                let patched = snapshot(&frame, scale);
                let full = snapshot(&expected, scale);
                let mismatch = patched
                    .data()
                    .iter()
                    .zip(full.data())
                    .position(|(a, b)| a != b);
                assert_eq!(
                    mismatch, None,
                    "scale {} {filter:?} dirty {dirty:?}",
                    scale.0
                );
            }
        }
    }

    #[test]
    fn patch_matches_full_render_inside_dirty_rectangles_and_preserves_the_rest() {
        let scene = || {
            let mut c = Canvas::default();
            c.panel([0, 0, WIDTH, HEIGHT], 0, "#f4f7fc", "none");
            c.panel([36, 114, 728, 308], 18, "white", "#dce6f2");
            c.illustration(
                [170, 91, 100, 80],
                1.0,
                include_str!("../assets/folder.svg"),
            );
            c.panel([693, 181, 46, 24], 12, "#2269eb", "none");
            c.panel([718, 184, 18, 18], 9, "white", "none");
            c.center([618, 168, 66, 49], "已启用", 14, 0x1d64d9);
            c.label([108, 171, 252, 23], "测试应用 ABC 123", -14, 0x172844);
            c.app_icon([63, 177, 32, 32], &std::env::current_exe().unwrap());
            c
        };
        let dirty = [
            [616, 171, 132, 44],
            [56, 166, 103, 52],
            [133, 179, 34, 12],
            [28, 111, 52, 40],
            [731, 395, 46, 35],
            [163, 86, 113, 95],
            [-8, -3, 13, 7],
            [792, 480, 16, 32],
            [2, 12, 0, 6],
            [810, 492, 18, 18],
        ];
        for scale in [Scale(1.0), Scale(1.25), Scale(1.5)] {
            let mut old = Canvas::default();
            old.panel([0, 0, WIDTH, HEIGHT], 0, "#123456", "none");
            let frame = old.finish(scale).unwrap();
            let mut expected = snapshot(&frame, scale);
            let full = snapshot(&scene().finish(scale).unwrap(), scale);
            let stride = full.width() as usize * 4;
            for area in dirty {
                if let Some(r) = intersection(scale.rect(area), scale.rect([0, 0, WIDTH, HEIGHT])) {
                    for y in r.top..r.bottom {
                        let row = y as usize * stride;
                        let range = row + r.left as usize * 4..row + r.right as usize * 4;
                        expected.data_mut()[range.clone()].copy_from_slice(&full.data()[range]);
                    }
                }
            }
            scene().patch(&frame, scale, &dirty).unwrap();
            let actual = snapshot(&frame, scale);
            if let Some(i) = actual
                .data()
                .iter()
                .zip(expected.data())
                .position(|(a, b)| a != b)
            {
                panic!(
                    "scale {}, pixel ({}, {}) got {} expected {}",
                    scale.0,
                    i % stride / 4,
                    i / stride,
                    actual.data()[i],
                    expected.data()[i]
                );
            }
        }
    }

    #[test]
    fn render_each_page_at_desktop_scales() {
        for (name, page) in [
            ("home", Page::Home),
            ("arrows", Page::Arrows),
            ("entries", Page::Entries(0)),
            ("startup", Page::Startup(crate::view::Filter::All, 0)),
            ("enabled", Page::Startup(crate::view::Filter::Enabled, 0)),
            ("files", Page::Files),
            ("network", Page::Network),
        ] {
            let mut model = Model::read(page);
            if page == Page::Network {
                model.network = win_tools::network::scan();
            }
            for scale in [1.0, 1.25, 1.5] {
                let view = View::build(&model, Interaction::default());
                let frame = view.canvas.finish(Scale(scale)).unwrap();
                let mut preview = snapshot(&frame, Scale(scale));
                assert!(preview.data().iter().any(|b| *b != 0));
                if let Some(dir) = std::env::var_os("WIN_TOOLS_PREVIEWS") {
                    for pixel in preview.data_mut().as_chunks_mut::<4>().0 {
                        pixel.swap(0, 2);
                        pixel[3] = 255;
                    }
                    preview
                        .save_png(std::path::Path::new(&dir).join(format!("{name}-{scale}.png")))
                        .unwrap();
                }
            }
        }
    }
}
