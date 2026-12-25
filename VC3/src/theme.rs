use gpui::{
    App, Application, AssetSource, Bounds, Context, Div, FontWeight, SharedString, Stateful,
    TitlebarOptions, Window, WindowBounds, WindowOptions, div, prelude::*, px, rgb, size,
};
use std::borrow::Cow;
use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MessageBoxW};

pub const INK: u32 = 0x101c1b;
pub const PANEL: u32 = 0x152523;
pub const RAISED: u32 = 0x203532;
pub const RULE: u32 = 0x354842;
pub const IVORY: u32 = 0xf6ecd4;
pub const MUTE: u32 = 0xadc0b5;
pub const BRASS: u32 = 0xe7bd7e;
pub const MINT: u32 = 0x9de8c6;
pub const WARNING: u32 = 0xffae93;
pub fn row() -> Div {
    div().flex().flex_row().items_center()
}
pub fn column() -> Div {
    div().flex().flex_col()
}
pub fn label(text: impl Into<String>, size: f32, color: u32) -> Div {
    div()
        .text_size(px(size))
        .text_color(rgb(color))
        .child(text.into())
}
pub fn heading(text: impl Into<String>, size: f32) -> Div {
    label(text, size, IVORY)
        .font_family("Vollkorn")
        .font_weight(FontWeight::SEMIBOLD)
}
pub fn control(index: usize, enabled: bool) -> Stateful<Div> {
    row()
        .id(("control", index))
        .justify_center()
        .rounded(px(4.))
        .border_1()
        .border_color(rgb(RULE))
        .when(enabled, |button| {
            button
                .tab_index(index as isize)
                .tab_stop(true)
                .cursor_pointer()
                .hover(|style| style.bg(rgb(RAISED)).border_color(rgb(BRASS)))
                .active(|style| style.opacity(0.82))
                .focus(|style| style.border_color(rgb(IVORY)))
        })
}

pub fn launch<View: Render + 'static>(
    title: &'static str,
    initial: (f32, f32),
    minimum: (f32, f32),
    create: impl FnOnce(&mut Window, &mut Context<View>) -> View + 'static,
) {
    Application::new()
        .with_assets(Artwork)
        .run(move |cx: &mut App| {
            let _ = cx
                .text_system()
                .add_fonts(vec![Cow::Borrowed(include_bytes!(
                    "../assets/Vollkorn.ttf"
                ))]);
            cx.on_window_closed(|cx| cx.quit()).detach();
            let bounds = Bounds::centered(None, size(px(initial.0), px(initial.1)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(minimum.0), px(minimum.1))),
                titlebar: Some(TitlebarOptions {
                    title: Some(title.into()),
                    ..Default::default()
                }),
                ..Default::default()
            };
            if let Err(error) =
                cx.open_window(options, move |window, cx| cx.new(|cx| create(window, cx)))
            {
                let message: Vec<_> = format!("Не удалось открыть окно {title}: {error}\0")
                    .encode_utf16()
                    .collect();
                unsafe {
                    MessageBoxW(
                        std::ptr::null_mut(),
                        message.as_ptr(),
                        std::ptr::null(),
                        MB_ICONERROR,
                    );
                }
                cx.quit();
            }
        });
}

struct Artwork;

impl AssetSource for Artwork {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        let bytes: &'static [u8] = match path {
            "seal" => include_bytes!("../assets/seal.svg"),
            "power" => include_bytes!("../assets/power.svg"),
            "divider" => include_bytes!("../assets/divider.svg"),
            "up" => include_bytes!("../assets/up.svg"),
            "down" => include_bytes!("../assets/down.svg"),
            "minus" => include_bytes!("../assets/minus.svg"),
            "plus" => include_bytes!("../assets/plus.svg"),
            _ => return Ok(None),
        };
        Ok(Some(Cow::Borrowed(bytes)))
    }

    fn list(&self, _: &str) -> anyhow::Result<Vec<SharedString>> {
        Ok(vec![
            "seal".into(),
            "power".into(),
            "divider".into(),
            "up".into(),
            "down".into(),
            "minus".into(),
            "plus".into(),
        ])
    }
}
