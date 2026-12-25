use crate::{
    bridge::Bridge,
    hotkeys::{Hotkeys, game_in_foreground},
    microphone::{Input, Microphone},
    segment::{Destination, Phrase, Segmenter},
    server::{Server, SharedBridge},
    settings::{MAX_THRESHOLD, Model, Settings},
    worker::{Event, Worker},
};
use anyhow::{Context, Result, ensure};
use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::System::SystemInformation::GetLocalTime;

const POLL_INTERVAL: Duration = Duration::from_millis(10);
const VIEW_INTERVAL: Duration = Duration::from_millis(80);
const FOCUS_INTERVAL: Duration = Duration::from_millis(100);
const MIC_TIMEOUT: Duration = Duration::from_millis(1500);
const HISTORY_LIMIT: usize = 30;

pub enum Command {
    Power(bool),
    Translate(bool),
    Clear,
    Model(Model),
    Microphone(Option<Input>),
    Threshold(i32),
    Bind(usize, String),
    Reset,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum State {
    #[default]
    Off,
    Loading,
    Paused,
    On,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Entry {
    pub at: String,
    pub text: String,
    pub channel: String,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub state: State,
    pub message: String,
    pub connected: bool,
    pub channel: String,
    pub settings: Settings,
    pub level: i32,
    pub history: Vec<Entry>,
    pub error: String,
}

impl Default for Snapshot {
    fn default() -> Self {
        Self {
            state: State::Off,
            message: "Микрофон выключен".into(),
            connected: false,
            channel: String::new(),
            settings: Settings::default(),
            level: 0,
            history: Vec::new(),
            error: String::new(),
        }
    }
}

impl Snapshot {
    fn record(
        &mut self,
        bridge: &mut Bridge,
        destination: Destination,
        ended: u64,
        text: String,
        foreground: bool,
    ) {
        if text.is_empty() || destination.version != bridge.version() {
            return;
        }
        let channel = if bridge.offer(destination.stamp, &text, ended, foreground) {
            destination.channel
        } else {
            "Локально".into()
        };
        let mut time = Default::default();
        unsafe { GetLocalTime(&mut time) };
        let at = format!("{:02}:{:02}:{:02}", time.wHour, time.wMinute, time.wSecond);
        self.history.insert(0, Entry { at, text, channel });
        self.history.truncate(HISTORY_LIMIT);
    }
}

pub struct Host(Sender<Command>);

impl Host {
    pub fn start() -> Result<(Self, async_channel::Receiver<Snapshot>)> {
        let mut directory = std::env::current_exe()?;
        directory.pop();
        let (sender, commands) = mpsc::channel();
        let (events, receiver) = async_channel::bounded(1);
        thread::Builder::new()
            .name("voice-control".into())
            .spawn(move || {
                Controller::new(directory).run(commands, events);
            })?;
        Ok((Self(sender), receiver))
    }

    pub fn send(&self, command: Command) -> Result<(), mpsc::SendError<Command>> {
        self.0.send(command)
    }
}

struct Controller {
    directory: PathBuf,
    view: Snapshot,
    bridge: SharedBridge,
    server: Option<Server>,
    session: Option<Session>,
}

impl Controller {
    fn new(directory: PathBuf) -> Self {
        let mut view = Snapshot::default();
        match Settings::load(&directory) {
            Ok(settings) => view.settings = settings,
            Err(_) => {
                view.error =
                    "Не удалось прочитать настройки. Использую значения по умолчанию.".into()
            }
        }
        Self {
            directory,
            view,
            bridge: SharedBridge::default(),
            server: None,
            session: None,
        }
    }

    fn stop(&mut self) {
        self.bridge.lock().unwrap().arm(false);
        self.session = None;
        self.view.state = State::Off;
        self.view.message = "Микрофон выключен".into();
        self.view.connected = false;
        self.view.channel.clear();
        self.view.level = 0;
    }

    fn apply(&mut self, command: Command) -> Result<()> {
        let mut next = self.view.settings.clone();
        match command {
            Command::Power(enabled) => {
                if !enabled {
                    self.stop();
                } else if self.session.is_none() {
                    let worker = Worker::start(&self.directory.join("GPU"), next.model)?;
                    self.session = Some(Session::new(worker));
                    self.view.state = State::Loading;
                    self.view.message = "Подготовка Whisper и связи".into();
                }
                return Ok(());
            }
            Command::Clear => {
                self.view.history.clear();
                return Ok(());
            }
            Command::Translate(enabled) => next.translate_to_english = enabled,
            Command::Model(model) => {
                ensure!(self.session.is_none(), "Сначала выключите микрофон.");
                next.model = model;
            }
            Command::Microphone(input) => next.microphone = input,
            Command::Threshold(value) => next.threshold = value,
            Command::Bind(index, name) => {
                *next.binds.get_mut(index).context("Неизвестное действие.")? = name
            }
            Command::Reset => next.binds = Settings::default().binds,
        }
        next.validate()?;
        if next.binds != self.view.settings.binds {
            if let Some(session) = self.session.as_mut() {
                session.hotkeys = None;
                session.check_focus = Instant::now();
            }
            drop(Hotkeys::register(&next.binds)?);
        }
        next.save(&self.directory)?;
        let microphone_changed = next.microphone != self.view.settings.microphone;
        if microphone_changed
            || next.translate_to_english != self.view.settings.translate_to_english
        {
            self.bridge.lock().unwrap().reset_input();
            if let Some(session) = self.session.as_mut() {
                if microphone_changed {
                    session.microphone = None;
                }
                session.discard_phrase();
            }
        }
        self.view.settings = next;
        Ok(())
    }

    fn tick(&mut self) -> Result<()> {
        let Some(session) = &mut self.session else {
            return Ok(());
        };
        let event = session.worker.poll()?;
        if !session.worker.ready() {
            return Ok(());
        }
        if let Some(Event::Ready) = event {
            if self.server.is_none() {
                self.server = Some(Server::start(&self.directory, self.bridge.clone())?);
            }
            self.bridge.lock().unwrap().arm(true);
        }
        session.handle_keys(&self.bridge, &self.view.settings.binds)?;
        if let Some(Event::Text {
            destination,
            ended,
            text,
        }) = event
        {
            let foreground = game_in_foreground();
            self.view.record(
                &mut self.bridge.lock().unwrap(),
                destination,
                ended,
                text,
                foreground,
            );
        }
        if !self.bridge.lock().unwrap().paused() {
            session.listen(&self.bridge, &self.view.settings)?;
        }
        Ok(())
    }

    fn refresh(&mut self) {
        if let Some(session) = &self.session
            && session.worker.ready()
        {
            let foreground = game_in_foreground();
            let bridge = self.bridge.lock().unwrap();
            self.view.state = if bridge.paused() {
                State::Paused
            } else {
                State::On
            };
            self.view.message = bridge.status(foreground);
            self.view.connected = bridge.connected();
            self.view.channel = bridge.channel();
            self.view.level = session.audio.level.min(MAX_THRESHOLD);
        }
    }

    fn run(mut self, commands: Receiver<Command>, events: async_channel::Sender<Snapshot>) {
        let mut published = None;
        let mut update = Instant::now();
        loop {
            if Instant::now() >= update {
                self.refresh();
                if published.as_ref() != Some(&self.view) {
                    if events.force_send(self.view.clone()).is_err() {
                        break;
                    }
                    published = Some(self.view.clone());
                }
                update = Instant::now() + VIEW_INTERVAL;
            }
            let command = if self.session.is_some() {
                commands.recv_timeout(POLL_INTERVAL)
            } else {
                commands.recv().map_err(|_| RecvTimeoutError::Disconnected)
            };
            match command {
                Ok(command) => {
                    self.view.error.clear();
                    if let Err(error) = self.apply(command) {
                        self.view.error = error.to_string();
                    }
                    update = Instant::now();
                }
                Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => {}
            }
            if let Err(error) = self.tick() {
                self.stop();
                self.view.error = error.to_string();
                update = Instant::now();
            }
        }
        self.stop();
    }
}

struct Session {
    worker: Worker,
    hotkeys: Option<Hotkeys>,
    check_focus: Instant,
    microphone: Option<Microphone>,
    last_frame: Instant,
    audio: Segmenter,
    waiting: Option<Phrase>,
}

impl Session {
    fn new(worker: Worker) -> Self {
        Self {
            worker,
            hotkeys: None,
            check_focus: Instant::now(),
            microphone: None,
            last_frame: Instant::now(),
            audio: Segmenter::default(),
            waiting: None,
        }
    }

    fn handle_keys(&mut self, bridge: &SharedBridge, binds: &[String; 4]) -> Result<()> {
        if Instant::now() >= self.check_focus {
            if !game_in_foreground() {
                self.hotkeys = None;
            } else if self.hotkeys.is_none() {
                self.hotkeys = Some(Hotkeys::register(binds)?);
            }
            self.check_focus = Instant::now() + FOCUS_INTERVAL;
        }
        while let Some(action) = self.hotkeys.as_ref().and_then(Hotkeys::read) {
            if game_in_foreground() && bridge.lock().unwrap().switch(action, true) {
                self.microphone = None;
                self.discard_phrase();
            }
        }
        Ok(())
    }

    fn discard_phrase(&mut self) {
        self.waiting = None;
        self.audio.wait_for_silence();
    }

    fn listen(&mut self, bridge: &SharedBridge, settings: &Settings) -> Result<()> {
        let threshold = settings.threshold;
        let microphone = match &mut self.microphone {
            Some(microphone) => microphone,
            slot @ None => {
                self.last_frame = Instant::now();
                slot.insert(Microphone::open(settings.microphone.as_ref())?)
            }
        };
        ensure!(
            self.last_frame.elapsed() < MIC_TIMEOUT,
            "Нет звука от устройства. Проверьте подключение микрофона."
        );
        while let Some(frame) = microphone.read()? {
            self.last_frame = Instant::now();
            if let Some(phrase) = self.audio.feed(frame, threshold, || {
                let foreground = game_in_foreground();
                let target = bridge.lock().unwrap();
                let version = target.version();
                Destination {
                    version,
                    stamp: target.capture(version, foreground),
                    channel: target.channel(),
                }
            }) {
                self.waiting = Some(phrase);
            }
        }
        if self.worker.idle()
            && let Some(phrase) = self.waiting.take()
        {
            self.worker.submit(phrase, settings.translate_to_english)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
