use crate::{
    segment::{Destination, Phrase},
    settings::Model,
    speech_protocol::{READY, TEXT_PREFIX, TRANSCRIBE_PREFIX},
};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{
    io::{self, BufRead, BufReader, Write},
    os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::Path,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    ptr::null,
    sync::mpsc::{self, Receiver, SyncSender, TryRecvError},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::System::{
    JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    },
    Threading::{BELOW_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW},
};

const WARMUP: Duration = Duration::from_secs(75);
const INFERENCE_TIMEOUT: Duration = Duration::from_secs(5);

pub enum Event {
    Ready,
    Text {
        destination: Destination,
        ended: u64,
        text: String,
    },
}

pub struct Worker {
    _job: OwnedHandle,
    child: Child,
    requests: SyncSender<(Phrase, bool)>,
    results: Receiver<Result<Event>>,
    deadline: Option<Instant>,
    ready: bool,
}

fn bind_lifetime(child: &Child) -> io::Result<OwnedHandle> {
    unsafe {
        let handle = CreateJobObjectW(null(), null());
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        let job = OwnedHandle::from_raw_handle(handle);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if SetInformationJobObject(
            handle,
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of_val(&limits) as u32,
        ) == 0
            || AssignProcessToJobObject(handle, child.as_raw_handle()) == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(job)
    }
}

fn exchange(
    mut input: ChildStdin,
    output: ChildStdout,
    requests: Receiver<(Phrase, bool)>,
    results: &SyncSender<Result<Event>>,
) -> Result<()> {
    let mut replies = BufReader::new(output).lines();
    let mut read =
        || -> Result<String> { Ok(replies.next().context("Whisper остановлен.")??) };
    ensure!(read()? == READY, "Не удалось загрузить модель.");
    results.send(Ok(Event::Ready))?;
    for (phrase, translate) in requests {
        let bytes: Vec<_> = phrase
            .samples
            .into_iter()
            .flat_map(i16::to_le_bytes)
            .collect();
        let prefix = if translate { "" } else { TRANSCRIBE_PREFIX };
        writeln!(input, "{prefix}{}", STANDARD.encode(bytes))?;
        input.flush()?;
        let reply = read()?;
        let text = reply
            .strip_prefix(TEXT_PREFIX)
            .context("Неверный ответ движка.")?;
        results.send(Ok(Event::Text {
            destination: phrase.destination,
            ended: phrase.ended,
            text: text.trim().to_owned(),
        }))?;
    }
    Ok(())
}

impl Worker {
    pub fn start(directory: &Path, model: Model) -> Result<Self> {
        let executable = directory.join("SpeechGpu.exe");
        ensure!(
            executable.is_file() && directory.join(model.file()).is_file(),
            "Не найдена модель или SpeechGpu.exe. Повторите установку."
        );
        let mut command = Command::new(executable);
        command.arg(model.file());
        if model == Model::Large {
            command.arg("--beam");
        }
        let mut child = command
            .current_dir(directory)
            .creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("Не удалось запустить SpeechGpu.exe.")?;
        let job = bind_lifetime(&child).inspect_err(|_| {
            let _ = child.kill();
        })?;
        let input = child.stdin.take().context("Нет входного канала Whisper.")?;
        let output = child
            .stdout
            .take()
            .context("Нет выходного канала Whisper.")?;
        let (requests, inbound) = mpsc::sync_channel(1);
        let (outbound, results) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("whisper-io".into())
            .spawn(move || {
                if let Err(error) = exchange(input, output, inbound, &outbound) {
                    let _ = outbound.send(Err(error));
                }
            })?;
        Ok(Self {
            _job: job,
            child,
            requests,
            results,
            deadline: Some(Instant::now() + WARMUP),
            ready: false,
        })
    }

    pub fn ready(&self) -> bool {
        self.ready
    }

    pub fn idle(&self) -> bool {
        self.deadline.is_none()
    }

    pub fn submit(&mut self, phrase: Phrase, translate: bool) -> Result<()> {
        ensure!(self.idle(), "Движок занят.");
        self.requests
            .try_send((phrase, translate))
            .map_err(|_| anyhow::anyhow!("Потеряна связь с Whisper."))?;
        self.deadline = Some(Instant::now() + INFERENCE_TIMEOUT);
        Ok(())
    }

    pub fn poll(&mut self) -> Result<Option<Event>> {
        ensure!(
            self.child.try_wait()?.is_none(),
            "Движок остановлен. Проверьте драйвер Vulkan и файлы модели."
        );
        match self.results.try_recv() {
            Ok(Err(error)) => Err(error),
            Ok(Ok(event)) => {
                self.ready = true;
                self.deadline = None;
                Ok(Some(event))
            }
            Err(TryRecvError::Disconnected) => {
                bail!("Whisper остановлен. Проверьте драйвер Vulkan и файлы модели.")
            }
            Err(TryRecvError::Empty) if self.deadline.is_some_and(|end| Instant::now() >= end) => {
                bail!("Whisper не ответил вовремя. Попробуйте лёгкую модель.")
            }
            Err(TryRecvError::Empty) => Ok(None),
        }
    }
}
