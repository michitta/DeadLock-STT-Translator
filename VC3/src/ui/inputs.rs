use super::*;
use crate::microphone::{self, Input};
use gpui::ScrollHandle;

const DEFAULT: &str = "По умолчанию в Windows";

#[derive(Default)]
pub(super) struct Picker {
    devices: Option<Vec<Input>>,
    cursor: usize,
    scroll: ScrollHandle,
    generation: u64,
    pub(super) open: bool,
}

impl Voice {
    fn toggle_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing = None;
        self.picker.open = !self.picker.open;
        self.picker.generation += 1;
        if self.picker.open {
            window.focus(&self.root);
            self.picker.devices = None;
            self.picker.cursor = 0;
            self.picker.scroll = ScrollHandle::new();
            let generation = self.picker.generation;
            cx.spawn(async move |this, cx| {
                let devices = cx.background_spawn(async { microphone::inputs() }).await;
                let _ = this.update(cx, |view, cx| {
                    if !view.picker.open || view.picker.generation != generation {
                        return;
                    }
                    view.picker.cursor = view
                        .data
                        .settings
                        .microphone
                        .as_ref()
                        .and_then(|current| devices.iter().position(|d| d.id == current.id))
                        .map_or(0, |i| i + 1);
                    view.picker.scroll.scroll_to_item(view.picker.cursor);
                    view.picker.devices = Some(devices);
                    cx.notify();
                });
            })
            .detach();
        }
        cx.notify();
    }

    fn choose_input(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(devices) = self.picker.devices.as_ref() else {
            return;
        };
        let selected = match index {
            0 => None,
            i => {
                let Some(device) = devices.get(i - 1) else {
                    return;
                };
                Some(device.clone())
            }
        };
        self.picker.open = false;
        if self.preview {
            self.data.settings.microphone = selected;
        } else {
            self.send(Command::Microphone(selected), cx);
        }
        cx.notify();
    }

    pub(super) fn input_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let last = self.picker.devices.as_ref().map_or(0, Vec::len);
        let cursor = self.picker.cursor;
        match event.keystroke.key.as_str() {
            "escape" => self.picker.open = false,
            "up" => self.picker.cursor = cursor.saturating_sub(1),
            "down" => self.picker.cursor = (cursor + 1).min(last),
            "home" => self.picker.cursor = 0,
            "end" => self.picker.cursor = last,
            "enter" | "space" if !event.is_held => self.choose_input(cursor, cx),
            _ => return,
        }
        self.picker.scroll.scroll_to_item(self.picker.cursor);
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn input_picker(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let current = self.data.settings.microphone.as_ref();
        let open = self.picker.open;
        let name = current.map_or(DEFAULT, |device| device.name.as_str());
        let enabled = self.initialized;
        let button = control(2, enabled)
            .flex_1()
            .min_w_0()
            .h(px(36.))
            .gap(px(8.))
            .px(px(11.))
            .bg(rgb(PANEL))
            .when(open, |button| button.border_color(rgb(MINT)))
            .child(label(name, 14., IVORY).flex_1().min_w_0().truncate())
            .child(
                svg()
                    .path(if open { "up" } else { "down" })
                    .size(px(16.))
                    .flex_shrink_0()
                    .text_color(rgb(BRASS)),
            )
            .when(enabled, |button| {
                button.on_click(cx.listener(|view, _, window, cx| view.toggle_inputs(window, cx)))
            });
        let line = row()
            .gap(px(14.))
            .flex_shrink_0()
            .child(
                label("Микрофон", 16., IVORY)
                    .font_weight(FontWeight::SEMIBOLD)
                    .flex_shrink_0(),
            )
            .child(button);
        let section = column().mt(px(14.)).flex_shrink_0().child(line);
        if !open {
            return section;
        }
        let section = section
            .flex_1()
            .min_h_0()
            .gap(px(6.))
            .on_mouse_down_out(cx.listener(|view, _, _, cx| {
                view.picker.open = false;
                cx.notify();
            }));
        let Some(devices) = &self.picker.devices else {
            return section.child(label("Поиск микрофонов…", 14., MUTE).mt(px(8.)));
        };
        let mut menu = column()
            .id("microphones")
            .track_scroll(&self.picker.scroll)
            .min_h_0()
            .overflow_y_scroll()
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(RULE))
            .rounded(px(4.));
        for (i, device) in std::iter::once(None)
            .chain(devices.iter().map(Some))
            .enumerate()
        {
            let selected = current.map(|d| &d.id) == device.map(|d| &d.id);
            let name = device.map_or(DEFAULT, |d| d.name.as_str());
            let color = if selected { MINT } else { IVORY };
            menu = menu.child(
                row()
                    .id(("input", i))
                    .flex_shrink_0()
                    .min_h(px(40.))
                    .py(px(8.))
                    .px(px(12.))
                    .gap(px(10.))
                    .cursor_pointer()
                    .border_1()
                    .border_color(rgb(PANEL))
                    .when(i == self.picker.cursor, |option| {
                        option.bg(rgb(RAISED)).border_color(rgb(0x608973))
                    })
                    .hover(|style| style.bg(rgb(RAISED)).border_color(rgb(BRASS)))
                    .child(
                        row()
                            .size(px(15.))
                            .flex_shrink_0()
                            .rounded_full()
                            .justify_center()
                            .border_1()
                            .border_color(rgb(if selected { MINT } else { MUTE }))
                            .when(selected, |circle| {
                                circle.child(div().size(px(7.)).rounded_full().bg(rgb(MINT)))
                            }),
                    )
                    .child(label(name, 15., color).flex_1().min_w_0())
                    .on_click(cx.listener(move |view, _, _, cx| view.choose_input(i, cx))),
            );
        }
        section.child(menu).when(devices.is_empty(), |section| {
            section.child(label(
                "Микрофоны не найдены. Подключите устройство и откройте список снова.",
                14.,
                MUTE,
            ))
        })
    }
}
