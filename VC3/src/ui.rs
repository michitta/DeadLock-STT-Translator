mod inputs;
use crate::{
    host::{Command, Entry, Host, Snapshot, State},
    settings::{MAX_THRESHOLD, Model, THRESHOLD_STEP},
    theme::*,
};
use gpui::{
    Context, FocusHandle, FontWeight, KeyDownEvent, MouseButton, Window, div, prelude::*, px, rgb,
    svg,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::VkKeyScanW;

const BINDINGS: [(usize, &str); 4] = [
    (0, "Команда"),
    (3, "Группа"),
    (1, "Все игроки"),
    (2, "Пауза / продолжить"),
];

pub struct Voice {
    root: FocusHandle,
    picker: inputs::Picker,
    host: Option<Host>,
    data: Snapshot,
    editing: Option<usize>,
    error: String,
    initialized: bool,
    preview: bool,
}

impl Voice {
    pub fn new(preview: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let root = cx.focus_handle();
        window.focus(&root);
        let mut view = Self {
            root,
            picker: inputs::Picker::default(),
            host: None,
            data: Snapshot::default(),
            editing: None,
            error: String::new(),
            initialized: preview.is_some(),
            preview: preview.is_some(),
        };
        if let Some(mode) = preview {
            if mode == "--preview-active" || mode == "--preview-long" {
                view.data.state = State::On;
                view.data.message = "Слушаю".into();
                view.data.connected = true;
                view.data.channel = "TEAM".into();
                view.data.settings.model = Model::Large;
                view.data.level = 1140;
                view.data.history.push(Entry {
                    at: "12:08:16".into(),
                    text: "They're on the left.".into(),
                    channel: "TEAM".into(),
                });
                if mode == "--preview-long" {
                    view.data.message = "Игра в фоне. Без отправки".into();
                    view.data.settings.translate_to_english = false;
                    view.data.settings.binds[2] = "Ctrl+Alt+Shift+NUMPAD9".into();
                    view.data.history.insert(
                        0,
                        Entry {
                            at: "12:09:10".into(),
                            text: "Нужна помощь справа, двое идут к нам на базу!".into(),
                            channel: "Локально".into(),
                        },
                    );
                    view.error =
                        "Ctrl+Alt+Shift+NUMPAD9 занята другой программой. Измените назначение."
                            .into();
                }
            }
            return view;
        }
        match Host::start() {
            Ok((host, events)) => {
                view.host = Some(host);
                cx.spawn(async move |this, cx| {
                    while let Ok(snapshot) = events.recv().await {
                        if this
                            .update(cx, |view, cx| {
                                view.data = snapshot;
                                view.initialized = true;
                                cx.notify();
                            })
                            .is_err()
                        {
                            return;
                        }
                    }
                    let _ = this.update(cx, |view, cx| {
                        view.disconnected();
                        cx.notify();
                    });
                })
                .detach();
            }
            Err(_) => view.disconnected(),
        }
        view
    }

    fn disconnected(&mut self) {
        self.host = None;
        self.initialized = false;
        self.picker.open = false;
        self.editing = None;
        self.data = Snapshot::default();
        self.error = "Распознавание остановлено. Перезапустите приложение.".into();
    }

    fn send(&mut self, command: Command, cx: &mut Context<Self>) {
        self.editing = None;
        if let Some(host) = &mut self.host {
            self.error.clear();
            if host.send(command).is_err() {
                self.disconnected();
            }
        }
        cx.notify();
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let stroke = &event.keystroke;
        if self.picker.open && stroke.key != "tab" {
            self.input_key(event, cx);
            return;
        }
        if stroke.key == "tab" {
            self.picker.open = false;
            self.editing = None;
            if stroke.modifiers.shift {
                window.focus_prev();
            } else {
                window.focus_next();
            }
            cx.stop_propagation();
            cx.notify();
            return;
        }
        let Some(index) = self.editing else { return };
        cx.stop_propagation();
        if event.is_held {
            return;
        }
        if stroke.key == "escape" {
            self.editing = None;
            self.error.clear();
        } else {
            let mut keys = Vec::new();
            let modifiers = &stroke.modifiers;
            if modifiers.control {
                keys.push("Ctrl");
            }
            if modifiers.alt {
                keys.push("Alt");
            }
            let mut code = stroke.key.to_ascii_uppercase();
            let mut shift = modifiers.shift;
            if stroke.key.encode_utf16().count() == 1 {
                let raw = stroke.key.encode_utf16().next().unwrap();
                let mapping = unsafe { VkKeyScanW(raw) };
                let physical = mapping as u8;
                if mapping != -1 && physical.is_ascii_alphanumeric() {
                    code = char::from(physical).to_string();
                    shift |= physical.is_ascii_digit() && mapping & 0x100 != 0;
                }
            }
            if shift {
                keys.push("Shift");
            }
            if modifiers.platform || matches!(code.as_str(), "ENTER" | "SPACE" | "F12") {
                self.error =
                    "Выберите F1–F11 или сочетание, например Ctrl+G. Esc отменяет ввод.".into();
            } else {
                keys.push(&code);
                self.send(Command::Bind(index, keys.join("+")), cx);
            }
        }
        cx.notify();
    }

    fn translation_toggle(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let translate = self.data.settings.translate_to_english;
        control(0, self.initialized)
            .h(px(38.))
            .px(px(12.))
            .gap(px(10.))
            .border_color(rgb(INK))
            .child(
                row()
                    .w(px(36.))
                    .h(px(20.))
                    .px(px(3.))
                    .rounded_full()
                    .bg(rgb(if translate { MINT } else { MUTE }))
                    .when(translate, |track| track.justify_end())
                    .child(div().size(px(14.)).rounded_full().bg(rgb(INK))),
            )
            .child(label("Переводить на английский", 15., IVORY))
            .when(!self.initialized, |button| button.opacity(0.6))
            .when(self.initialized, |button| {
                button.on_click(cx.listener(move |view, _, _, cx| {
                    view.picker.open = false;
                    if view.preview {
                        view.data.settings.translate_to_english = !translate;
                        cx.notify();
                    } else {
                        view.send(Command::Translate(!translate), cx);
                    }
                }))
            })
    }

    fn header(&self, compact: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let (status, color) = if self.preview {
            ("Предпросмотр", BRASS)
        } else if self.data.connected {
            ("Игра подключена", MINT)
        } else if self.data.state == State::Off {
            ("Нет подключения", MUTE)
        } else {
            ("Ожидание игры", BRASS)
        };
        row()
            .h(px(if compact { 56. } else { 74. }))
            .flex_shrink_0()
            .px(px(30.))
            .justify_between()
            .border_b_1()
            .border_color(rgb(RULE))
            .child(
                row()
                    .gap(px(18.))
                    .child(heading("Deadlock Voice", 29.))
                    .child(div().w(px(1.)).h(px(24.)).bg(rgb(RULE)))
                    .child(self.translation_toggle(cx)),
            )
            .child(
                row()
                    .gap(px(9.))
                    .child(div().size(px(8.)).rounded_full().bg(rgb(color)))
                    .child(label(status, 14., color).font_weight(FontWeight::SEMIBOLD)),
            )
    }

    fn power(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let active = self.data.state != State::Off;
        let (title, color) = match self.data.state {
            State::Loading => ("Подготовка", BRASS),
            State::Paused => ("На паузе", BRASS),
            State::On if self.data.settings.translate_to_english => ("Чат на английском", MINT),
            State::On => ("Чат на русском", MINT),
            State::Off => ("Свободная речь", BRASS),
        };
        let enabled = self.initialized;
        let fill = if !enabled {
            RULE
        } else if active {
            RAISED
        } else {
            MINT
        };
        let foreground = if active || !enabled { IVORY } else { INK };
        column()
            .gap(px(10.))
            .flex_shrink_0()
            .child(
                row()
                    .gap(px(16.))
                    .h(px(86.))
                    .child(
                        svg()
                            .path("seal")
                            .w(px(112.))
                            .h(px(84.))
                            .flex_shrink_0()
                            .text_color(rgb(color)),
                    )
                    .child(
                        column()
                            .min_w_0()
                            .flex_1()
                            .gap(px(4.))
                            .child(heading(title, 25.))
                            .child(label(&self.data.message, 15., MUTE))
                            .when(active && !self.data.channel.is_empty(), |block| {
                                block.child(
                                    label(&self.data.channel, 14., color)
                                        .font_weight(FontWeight::BOLD),
                                )
                            }),
                    ),
            )
            .child(
                control(1, enabled)
                    .w_full()
                    .h(px(54.))
                    .gap(px(10.))
                    .bg(rgb(fill))
                    .border_color(rgb(if active { MINT } else { fill }))
                    .child(
                        svg()
                            .path("power")
                            .size(px(22.))
                            .text_color(rgb(foreground)),
                    )
                    .child(
                        label(
                            if active {
                                "Выключить"
                            } else {
                                "Включить"
                            },
                            19.,
                            foreground,
                        )
                        .font_weight(FontWeight::BOLD),
                    )
                    .when(enabled, |button| {
                        button
                            .hover(move |style| {
                                style.bg(rgb(if active { 0x315046 } else { 0xb9f9da }))
                            })
                            .on_click(cx.listener(move |view, _, _, cx| {
                                view.send(Command::Power(!active), cx)
                            }))
                    }),
            )
    }

    fn set_threshold(&mut self, value: i32, cx: &mut Context<Self>) {
        self.send(
            Command::Threshold(value.clamp(THRESHOLD_STEP, MAX_THRESHOLD)),
            cx,
        );
    }

    fn meter(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let threshold = self.data.settings.threshold;
        let level = self.data.level;
        let enabled = self.initialized;
        let mut scale = row().flex_1().h(px(34.)).gap(px(2.));
        for marker in 1..=MAX_THRESHOLD / THRESHOLD_STEP {
            let value = marker * THRESHOLD_STEP;
            let color = if value == threshold {
                BRASS
            } else if value <= level {
                MINT
            } else {
                RULE
            };
            scale = scale.child(
                row()
                    .flex_1()
                    .h_full()
                    .when(enabled, |tick| {
                        tick.cursor_pointer()
                            .hover(|style| style.bg(rgb(RAISED)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |view, _, _, cx| view.set_threshold(value, cx)),
                            )
                    })
                    .child(
                        div()
                            .w_full()
                            .h(px(if value == threshold {
                                30.
                            } else if marker % 5 == 0 {
                                20.
                            } else {
                                14.
                            }))
                            .bg(rgb(color)),
                    ),
            );
        }
        let step = |index, delta, path: &'static str| {
            let available =
                enabled && (THRESHOLD_STEP..=MAX_THRESHOLD).contains(&(threshold + delta));
            control(index, available)
                .size(px(34.))
                .child(svg().path(path).size(px(16.)).text_color(rgb(if available {
                    IVORY
                } else {
                    MUTE
                })))
                .when(available, |button| {
                    button.on_click(cx.listener(move |view, _, _, cx| {
                        view.set_threshold(view.data.settings.threshold + delta, cx)
                    }))
                })
        };
        column()
            .flex_shrink_0()
            .gap(px(7.))
            .mt(px(12.))
            .child(
                row()
                    .justify_between()
                    .child(
                        label("Порог срабатывания", 16., IVORY).font_weight(FontWeight::SEMIBOLD),
                    )
                    .child(label(threshold.to_string(), 16., BRASS).font_weight(FontWeight::BOLD)),
            )
            .child(
                row()
                    .gap(px(10.))
                    .child(step(3, -THRESHOLD_STEP, "minus"))
                    .child(scale)
                    .child(step(4, THRESHOLD_STEP, "plus")),
            )
            .child(
                row()
                    .justify_between()
                    .child(label("Тихий голос", 13., MUTE))
                    .child(label("Шумная комната", 13., MUTE)),
            )
    }

    fn history(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut entries = column()
            .id("history")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();
        for entry in &self.data.history {
            entries = entries.child(
                row()
                    .flex_shrink_0()
                    .py(px(8.))
                    .gap(px(12.))
                    .border_b_1()
                    .border_color(rgb(RULE))
                    .child(label(&entry.at, 13., MUTE).flex_shrink_0())
                    .child(label(&entry.text, 16., IVORY).min_w_0().flex_1())
                    .child(label(&entry.channel, 12., BRASS).font_weight(FontWeight::SEMIBOLD)),
            );
        }
        column()
            .flex_1()
            .min_h_0()
            .mt(px(12.))
            .pt(px(10.))
            .border_t_1()
            .border_color(rgb(RULE))
            .child(
                row()
                    .justify_between()
                    .child(heading("Сообщения", 22.))
                    .when(!self.data.history.is_empty(), |line| {
                        line.child(
                            control(5, true)
                                .px(px(9.))
                                .h(px(30.))
                                .child(label("Очистить", 13., MUTE))
                                .on_click(
                                    cx.listener(|view, _, _, cx| view.send(Command::Clear, cx)),
                                ),
                        )
                    }),
            )
            .when(self.data.history.is_empty(), |section| {
                section.child(
                    column()
                        .flex_1()
                        .justify_center()
                        .items_center()
                        .gap(px(10.))
                        .child(
                            svg()
                                .path("divider")
                                .w(px(138.))
                                .h(px(18.))
                                .text_color(rgb(BRASS)),
                        )
                        .child(label("Здесь появятся ваши фразы", 15., MUTE)),
                )
            })
            .when(!self.data.history.is_empty(), |section| {
                section.child(entries)
            })
    }

    fn model(&self, value: Model, cx: &mut Context<Self>) -> impl IntoElement {
        let (index, name, description) = match value {
            Model::Large => (7, "Тяжёлая", "Whisper Large v3 · 1,08 ГБ"),
            Model::Small => (6, "Лёгкая", "Whisper Small · 190 МБ"),
        };
        let selected = self.data.settings.model == value;
        let enabled = self.initialized && self.data.state == State::Off;
        let color = if selected { MINT } else { MUTE };
        control(index, enabled)
            .justify_start()
            .w_full()
            .px(px(12.))
            .h(px(62.))
            .gap(px(13.))
            .when(selected, |button| {
                button.bg(rgb(RAISED)).border_color(rgb(0x608973))
            })
            .when(!enabled && !selected, |button| button.opacity(0.85))
            .child(
                row()
                    .size(px(18.))
                    .rounded_full()
                    .justify_center()
                    .border_1()
                    .border_color(rgb(color))
                    .when(selected, |circle| {
                        circle.child(div().size(px(10.)).rounded_full().bg(rgb(color)))
                    }),
            )
            .child(
                column()
                    .gap(px(1.))
                    .child(
                        label(name, 16., if selected { MINT } else { IVORY })
                            .font_weight(FontWeight::SEMIBOLD),
                    )
                    .child(label(description, 14., MUTE)),
            )
            .when(enabled, |button| {
                button.on_click(
                    cx.listener(move |view, _, _, cx| view.send(Command::Model(value), cx)),
                )
            })
    }

    fn settings(&self, compact: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let mut keys = column().mt(px(6.));
        for (order, (index, name)) in BINDINGS.into_iter().enumerate() {
            let editing = self.editing == Some(index);
            let text = if editing {
                "Нажмите…"
            } else {
                &self.data.settings.binds[index]
            };
            let name = if index == 2 && text.len() > 16 {
                "Пауза"
            } else {
                name
            };
            keys = keys.child(
                row()
                    .justify_between()
                    .h(px(if compact { 38. } else { 42. }))
                    .gap(px(6.))
                    .child(label(name, 15., IVORY))
                    .child(
                        control(order + 8, self.initialized)
                            .min_w(px(74.))
                            .h(px(33.))
                            .px(px(10.))
                            .bg(rgb(INK))
                            .when(editing, |button| button.border_color(rgb(MINT)))
                            .child(
                                label(
                                    text,
                                    if text.len() > 17 { 13. } else { 14. },
                                    if editing { MINT } else { BRASS },
                                )
                                .font_weight(FontWeight::BOLD),
                            )
                            .when(self.initialized, |button| {
                                button.on_click(cx.listener(move |view, _, window, cx| {
                                    view.error.clear();
                                    view.editing = (!editing).then_some(index);
                                    window.focus(&view.root);
                                    cx.notify();
                                }))
                            }),
                    ),
            );
        }
        column()
            .w(px(360.))
            .flex_shrink_0()
            .px(px(26.))
            .py(px(if compact { 12. } else { 20. }))
            .bg(rgb(PANEL))
            .border_l_1()
            .border_color(rgb(RULE))
            .child(heading("Модель Whisper", 22.))
            .child(
                column()
                    .gap(px(8.))
                    .mt(px(8.))
                    .child(self.model(Model::Small, cx))
                    .child(self.model(Model::Large, cx)),
            )
            .child(
                label(
                    if self.data.state == State::Off {
                        "Размер указан для файла модели"
                    } else {
                        "Для смены модели выключите микрофон"
                    },
                    13.,
                    MUTE,
                )
                .mt(px(7.)),
            )
            .child(div().flex_1().min_h(px(14.)).max_h(px(34.)))
            .child(
                row()
                    .justify_between()
                    .pt(px(14.))
                    .border_t_1()
                    .border_color(rgb(RULE))
                    .child(heading("Клавиши в игре", 22.))
                    .child(
                        control(12, self.initialized)
                            .h(px(30.))
                            .px(px(8.))
                            .child(label("Сбросить", 13., MUTE))
                            .when(self.initialized, |button| {
                                button.on_click(
                                    cx.listener(|view, _, _, cx| view.send(Command::Reset, cx)),
                                )
                            }),
                    ),
            )
            .child(keys)
    }
}

impl Render for Voice {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let compact = window.viewport_size().height < px(614.);
        let (hint, color) = if !self.error.is_empty() {
            (self.error.as_str(), WARNING)
        } else if self.editing.is_some() {
            (
                "Нажмите F1–F11 или сочетание с Ctrl, Alt, Shift. Esc отменяет ввод.",
                MINT,
            )
        } else if !self.data.error.is_empty() {
            (self.data.error.as_str(), WARNING)
        } else if self.data.state == State::Paused {
            (
                "Микрофон закрыт. Нажмите клавишу паузы в игре, чтобы продолжить.",
                BRASS,
            )
        } else {
            (
                "В матче — команда, в лобби — группа. Сообщения уходят в чат только при активной игре.",
                MUTE,
            )
        };
        column()
            .id("voice")
            .size_full()
            .track_focus(&self.root)
            .font_family("Segoe UI")
            .text_size(px(15.))
            .text_color(rgb(IVORY))
            .bg(rgb(INK))
            .capture_key_down(cx.listener(Self::key))
            .child(self.header(compact, cx))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_h_0()
                    .child(
                        column()
                            .flex_1()
                            .min_w_0()
                            .px(px(30.))
                            .py(px(if compact { 8. } else { 16. }))
                            .child(self.power(cx))
                            .child(self.input_picker(cx))
                            .when(!self.picker.open, |panel| {
                                panel.child(self.meter(cx)).child(self.history(cx))
                            }),
                    )
                    .child(self.settings(compact, cx)),
            )
            .child(
                row()
                    .min_h(px(if compact { 46. } else { 54. }))
                    .max_h(px(64.))
                    .flex_shrink_0()
                    .px(px(30.))
                    .border_t_1()
                    .border_color(rgb(RULE))
                    .child(label(hint, 14., color).flex_1()),
            )
    }
}
