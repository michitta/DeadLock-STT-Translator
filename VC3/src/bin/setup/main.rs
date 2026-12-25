#![windows_subsystem = "windows"]

mod installer;
mod platform;
#[path = "../../theme.rs"]
mod theme;

use anyhow::{Context as _, Result};
use gpui::{
    Context, FocusHandle, FontWeight, KeyDownEvent, PathPromptOptions, PromptButton, PromptLevel,
    Window, prelude::*, px, rgb, svg,
};
use std::{
    env,
    path::{Path, PathBuf},
    thread,
};
use theme::*;

fn main() {
    launch(
        "Deadlock Voice — установка и обновление",
        (674., 484.),
        (614., 470.),
        Setup::new,
    );
}

#[derive(Clone, Copy)]
enum Folder {
    Application,
    Game,
}

impl Folder {
    fn title(self) -> &'static str {
        match self {
            Self::Application => "Папка Deadlock Voice",
            Self::Game => "Папка игры Deadlock",
        }
    }
}

enum Status {
    Ready,
    Confirming,
    Installing(String),
    Failed(String),
    Complete(String),
}

struct Setup {
    root: FocusHandle,
    app: Option<PathBuf>,
    game: Option<PathBuf>,
    status: Status,
}

impl Setup {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let root = cx.focus_handle();
        window.focus(&root);
        let this = cx.weak_entity();
        window.on_window_should_close(cx, move |_, cx| {
            this.upgrade().is_none_or(|view| !view.read(cx).busy())
        });
        Self {
            root,
            app: platform::app_path().map(platform::windows_path),
            game: platform::game_path().map(platform::windows_path),
            status: Status::Ready,
        }
    }

    fn busy(&self) -> bool {
        matches!(self.status, Status::Confirming | Status::Installing(_))
    }

    fn action(&self) -> &'static str {
        if self.app.as_deref().is_some_and(installer::is_installation) {
            "Обновить"
        } else {
            "Установить"
        }
    }

    fn browse(&mut self, folder: Folder, cx: &mut Context<Self>) {
        let selection = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(folder.title().into()),
        });
        cx.spawn(async move |this, cx| {
            let result = selection.await;
            let _ = this.update(cx, |view, cx| {
                if view.busy() {
                    return;
                }
                match result {
                    Ok(Ok(Some(mut paths))) => {
                        let Some(path) = paths.pop().map(platform::windows_path) else {
                            return;
                        };
                        match folder {
                            Folder::Application => view.app = Some(path),
                            Folder::Game => view.game = Some(path),
                        }
                        view.status = Status::Ready;
                    }
                    Ok(Ok(None)) => return,
                    _ => {
                        view.status =
                            Status::Failed("Не удалось выбрать папку. Повторите попытку.".into())
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        let app = self
            .app
            .clone()
            .context("Выберите папку для установки приложения.")?;
        let game = self
            .game
            .clone()
            .context("Выберите папку игры Deadlock в steamapps\\common.")?;
        let config = installer::needs_addons(&game)?;
        platform::check_runtime()?;
        let package = env::current_exe()?;
        let mut detail = format!(
            "Приложение: {}\nИгра: {}\n\nМод получит отдельный VPK в citadel\\addons. Настройки и ключ сохранятся.",
            app.display(),
            game.display()
        );
        if config {
            detail.push_str("\n\nДля загрузки мода добавим Game citadel/addons в SearchPaths файла gameinfo.gi. Рядом останется резервная копия.");
        }
        let action = self.action();
        let answer = window.prompt(
            PromptLevel::Info,
            &format!("{action} Deadlock Voice и мод чата?"),
            Some(&detail),
            &[
                PromptButton::Cancel("Отмена".into()),
                PromptButton::Ok(action.into()),
            ],
            cx,
        );
        self.status = Status::Confirming;
        cx.spawn(async move |this, cx| {
            if !matches!(answer.await, Ok(1)) {
                let _ = this.update(cx, |view, cx| {
                    view.status = Status::Ready;
                    cx.notify();
                });
                return;
            }
            let (sender, events) = async_channel::unbounded();
            let job = thread::Builder::new()
                .name("voice-setup".into())
                .spawn(move || {
                    let result = installer::install(&package, &app, &game, config, |file| {
                        let _ = sender.try_send(Status::Installing(file.to_owned()));
                    });
                    let status = match result {
                        Ok(path) => Status::Complete(finish(&app, &path)),
                        Err(error) => Status::Failed(format!("{error:#}")),
                    };
                    let _ = sender.try_send(status);
                });
            while let Ok(status) = events.recv().await {
                if this
                    .update(cx, |view, cx| {
                        view.status = status;
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
            if !matches!(job.map(thread::JoinHandle::join), Ok(Ok(()))) {
                let _ = this.update(cx, |view, cx| {
                    view.status = Status::Failed(
                        "Установка прервана. Проверьте папки и повторите попытку.".into(),
                    );
                    cx.notify();
                });
            }
        })
        .detach();
        Ok(())
    }

    fn folder(&self, folder: Folder, cx: &mut Context<Self>) -> impl IntoElement {
        let (index, path) = match folder {
            Folder::Application => (1, &self.app),
            Folder::Game => (2, &self.game),
        };
        let enabled = !self.busy() && !matches!(self.status, Status::Complete(_));
        let location = path
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| "Папка не найдена. Укажите путь".into());
        column()
            .gap(px(7.))
            .child(label(folder.title(), 16., IVORY).font_weight(FontWeight::SEMIBOLD))
            .child(
                row()
                    .gap(px(12.))
                    .child(
                        row()
                            .min_w_0()
                            .flex_1()
                            .px(px(12.))
                            .h(px(42.))
                            .rounded(px(4.))
                            .bg(rgb(PANEL))
                            .child(
                                label(location, 14., if path.is_some() { MUTE } else { BRASS })
                                    .truncate()
                                    .min_w_0(),
                            ),
                    )
                    .child(
                        control(index, enabled)
                            .w(px(118.))
                            .h(px(42.))
                            .child(label("Выбрать…", 15., if enabled { IVORY } else { MUTE }))
                            .when(enabled, |button| {
                                button.on_click(
                                    cx.listener(move |view, _, _, cx| view.browse(folder, cx)),
                                )
                            }),
                    ),
            )
    }
}

fn finish(app: &Path, installed: &Path) -> String {
    let name = installed.file_name().unwrap_or_default().to_string_lossy();
    let mut message = format!("Мод {name} установлен. ");
    if platform::shortcut(app).is_ok() {
        message.push_str("Запустите Deadlock Voice из меню «Пуск». ");
    } else {
        message.push_str("Ярлык не создан. Запустите Calls.exe из папки приложения. ");
    }
    if platform::remember(app).is_err() {
        message.push_str("При обновлении укажите папку вручную. ");
    }
    message.push_str("При первом включении подтвердите настройку HTTPS для localhost.");
    message
}

impl Render for Setup {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let complete = matches!(self.status, Status::Complete(_));
        let (message, color, action) = match &self.status {
            Status::Ready => ("Закройте Deadlock и Deadlock Voice. Для обеих моделей Whisper понадобится 1,5 ГБ свободного места.".into(), MUTE, self.action()),
            Status::Confirming => ("Подтвердите выбранные папки и изменения.".into(), BRASS, "Подтверждение"),
            Status::Installing(file) => (format!("Проверка и установка: {file}"), BRASS, "Установка…"),
            Status::Failed(error) => (error.clone(), WARNING, "Повторить"),
            Status::Complete(info) => (info.clone(), MINT, "Закрыть"),
        };
        let enabled = !self.busy();
        column()
            .id("setup")
            .size_full()
            .track_focus(&self.root)
            .font_family("Segoe UI")
            .bg(rgb(INK))
            .text_color(rgb(IVORY))
            .capture_key_down(cx.listener(|_, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "tab" {
                    if event.keystroke.modifiers.shift {
                        window.focus_prev();
                    } else {
                        window.focus_next();
                    }
                    cx.stop_propagation();
                }
            }))
            .child(
                row()
                    .px(px(28.))
                    .gap(px(18.))
                    .h(px(106.))
                    .flex_shrink_0()
                    .border_b_1()
                    .border_color(rgb(RULE))
                    .child(
                        svg()
                            .path("seal")
                            .w(px(76.))
                            .h(px(68.))
                            .text_color(rgb(BRASS)),
                    )
                    .child(
                        column()
                            .gap(px(2.))
                            .child(heading("Deadlock Voice", 29.))
                            .child(label("Установка и обновление", 15., BRASS)),
                    ),
            )
            .child(
                column()
                    .flex_1()
                    .min_h_0()
                    .px(px(30.))
                    .pt(px(20.))
                    .gap(px(18.))
                    .child(self.folder(Folder::Application, cx))
                    .child(self.folder(Folder::Game, cx))
                    .child(
                        column()
                            .id("status")
                            .overflow_y_scroll()
                            .flex_1()
                            .min_h_0()
                            .child(label(message, 15., color).flex_shrink_0()),
                    ),
            )
            .child(
                row()
                    .h(px(84.))
                    .flex_shrink_0()
                    .px(px(30.))
                    .border_t_1()
                    .border_color(rgb(RULE))
                    .justify_between()
                    .child(label(
                        concat!("Версия ", env!("CARGO_PKG_VERSION"), "  ·  Windows x64"),
                        14.,
                        MUTE,
                    ))
                    .child(
                        control(3, enabled)
                            .w(px(182.))
                            .h(px(46.))
                            .bg(rgb(if enabled { MINT } else { RAISED }))
                            .child(
                                label(action, 17., if enabled { INK } else { MUTE })
                                    .font_weight(FontWeight::BOLD),
                            )
                            .when(enabled, |button| {
                                button
                                    .hover(|style| style.bg(rgb(0xb9f9da)))
                                    .on_click(cx.listener(move |view, _, window, cx| {
                                        if complete {
                                            window.remove_window();
                                            return;
                                        }
                                        if view.busy() {
                                            return;
                                        }
                                        if let Err(error) = view.confirm(window, cx) {
                                            view.status = Status::Failed(error.to_string());
                                        }
                                        cx.notify();
                                    }))
                            }),
                    ),
            )
    }
}
