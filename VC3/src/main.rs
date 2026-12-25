#![windows_subsystem = "windows"]

mod bridge;
mod host;
mod hotkeys;
mod microphone;
mod segment;
mod server;
mod settings;
mod speech_protocol;
mod theme;
mod tls;
mod ui;
mod worker;

fn main() {
    let preview = std::env::args().nth(1).filter(|arg| {
        matches!(
            arg.as_str(),
            "--preview" | "--preview-active" | "--preview-long"
        )
    });
    theme::launch(
        "Deadlock Voice",
        (880., 624.),
        (796., 574.),
        move |window, cx| ui::Voice::new(preview, window, cx),
    );
}
