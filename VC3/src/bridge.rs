use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use regex::Regex;
use std::collections::HashMap;
use std::sync::LazyLock;
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

const PULSE_MS: u64 = 800;
const RECONNECT_MS: u64 = 850;
const ESCAPE: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'.')
    .remove(b'-')
    .remove(b'_')
    .remove(b'~');

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn new_id() -> String {
    Uuid::new_v4().simple().to_string()
}

fn scope(phase: &str) -> &str {
    match phase {
        "lobby" | "practice" | "tools" => phase,
        _ => "game",
    }
}

fn default_channel(session: &str, phase: &str) -> &'static str {
    if !matches!(session, "" | "0") && phase == "lobby" {
        "party"
    } else {
        "team"
    }
}

struct Request<'request> {
    session: &'request str,
    route: &'request str,
    phase: &'request str,
    target: &'request str,
    input: &'request str,
    io: &'request str,
    nonce: &'request str,
    revision: &'request str,
    commit: &'request str,
}

impl<'request> Request<'request> {
    fn parse(request: &'request str, secret: &str) -> Option<Self> {
        static LINE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(concat!(
                r"\AGET /v3/([a-f0-9]{64})/(0|[1-9][0-9]{0,19})/(team|all|party|blocked)/",
                r"([A-Za-z_]{1,48})\.([a-z]{1,16})\.([a-z]{1,16})\.([a-z]{1,16})/",
                r"([0-9]{13}-[0-9]{1,10})/(0|[a-f0-9]{32})/(0|[a-f0-9]{32}) HTTP/1\.[01]\z"
            ))
            .unwrap()
        });
        static HEADER: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"\A[!#$%&'*+.^_`|~0-9A-Za-z-]+:[\t -~]*\z").unwrap());
        if request.len() > 8192 {
            return None;
        }
        let mut lines = request.strip_suffix("\r\n\r\n")?.split("\r\n");
        let (
            _,
            [
                key,
                session,
                route,
                phase,
                target,
                input,
                io,
                nonce,
                revision,
                commit,
            ],
        ) = LINE.captures(lines.next()?)?.extract();
        if key != secret {
            return None;
        }
        let mut host = false;
        for line in lines {
            if !HEADER.is_match(line) {
                return None;
            }
            let (name, value) = line.split_once(':')?;
            if name.eq_ignore_ascii_case("Host") {
                if host || !value.eq_ignore_ascii_case(" localhost:17869") {
                    return None;
                }
                host = true;
            } else if name.eq_ignore_ascii_case("Transfer-Encoding")
                || (name.eq_ignore_ascii_case("Content-Length") && value.trim() != "0")
            {
                return None;
            }
        }
        host.then_some(Self {
            session,
            route,
            phase,
            target,
            input,
            io,
            nonce,
            revision,
            commit,
        })
    }

    fn confirms(&self, desired: &str) -> bool {
        if self.session == "0" || self.route != desired || self.input != "closed" || self.io != "ok"
        {
            return false;
        }
        let training = match self.phase {
            "lobby" => return desired == "party" && self.target == "party",
            "practice" | "tools" => true,
            "pregame" | "dead" | "local" | "online" | "hud" | "waiting" => false,
            _ => return false,
        };
        match desired {
            "party" => self.target == "party",
            "all" => self.target == "all" || (!training && self.target == "allcmd"),
            "team" => {
                self.phase != "waiting"
                    && (matches!(self.target, "allies" | "native")
                        || (self.phase != "tools" && self.target == "teamcmd"))
            }
            _ => false,
        }
    }

    fn detail(&self) -> &'static str {
        if self.session == "0"
            || matches!(self.input, "missing" | "disabled")
            || (matches!(self.target, "unknown" | "unavailable") && self.input == "closed")
        {
            return "Чат недоступен. Без отправки";
        }
        match self.input {
            "draft" => "В чате есть черновик",
            "open" | "focused" => "Закройте чат для отправки",
            _ => "Жду подтверждения канала",
        }
    }
}

struct Message {
    id: String,
    text: String,
    deadline: u64,
    reserved: bool,
}

pub struct Bridge {
    armed: bool,
    paused: bool,
    ready: bool,
    session: String,
    phase: String,
    desired: &'static str,
    detail: &'static str,
    revision: String,
    version: u64,
    epoch: u64,
    pulse: u64,
    last: u64,
    seen: HashMap<String, u64>,
    pending: Option<Message>,
    #[cfg(test)]
    test_time: Option<u64>,
}

impl Default for Bridge {
    fn default() -> Self {
        Self {
            armed: false,
            paused: false,
            ready: false,
            session: String::new(),
            phase: String::new(),
            desired: "team",
            detail: "",
            revision: new_id(),
            version: 0,
            epoch: 0,
            pulse: 0,
            last: 0,
            seen: HashMap::new(),
            pending: None,
            #[cfg(test)]
            test_time: None,
        }
    }
}

impl Bridge {
    fn now(&self) -> u64 {
        #[cfg(test)]
        if let Some(time) = self.test_time {
            return time;
        }
        now_ms()
    }

    fn pulse_age(&self, now: u64) -> u64 {
        if self.pulse == 0 {
            u64::MAX
        } else {
            now.checked_sub(self.pulse).unwrap_or(u64::MAX)
        }
    }

    fn reset(&mut self) {
        self.epoch += 1;
        self.pending = None;
        self.ready = false;
    }

    fn change(&mut self, reset_audio: bool) {
        self.reset();
        self.revision = new_id();
        if reset_audio {
            self.version += 1;
        }
        self.seen.clear();
        self.last = 0;
    }

    pub fn reset_input(&mut self) {
        self.change(true);
    }

    pub fn arm(&mut self, enabled: bool) {
        self.armed = enabled;
        if !enabled {
            self.paused = false;
        }
        self.desired = default_channel(&self.session, &self.phase);
        self.change(true);
        self.detail = "";
    }

    pub fn switch(&mut self, action: usize, foreground: bool) -> bool {
        match action {
            0 if self.phase != "lobby" => self.desired = "team",
            2 => self.paused = !self.paused,
            1 | 3 => {
                if !self.armed
                    || !foreground
                    || matches!(self.session.as_str(), "" | "0")
                    || self.pulse_age(self.now()) > RECONNECT_MS
                    || (action == 1 && self.phase == "lobby")
                {
                    return false;
                }
                self.desired = if action == 3 { "party" } else { "all" };
            }
            _ => return false,
        }
        self.change(true);
        true
    }

    pub fn paused(&self) -> bool {
        self.paused
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn capture(&self, version: u64, foreground: bool) -> Option<u64> {
        self.capture_at(version, foreground, self.now())
    }

    fn capture_at(&self, version: u64, foreground: bool, now: u64) -> Option<u64> {
        (version == self.version
            && self.armed
            && !self.paused
            && self.ready
            && foreground
            && self.pulse_age(now) < 650)
            .then_some(self.epoch)
    }

    pub fn connected(&self) -> bool {
        self.pulse_age(self.now()) <= PULSE_MS
    }

    pub fn channel(&self) -> String {
        if self.connected() && self.session != "0" {
            self.desired.to_ascii_uppercase()
        } else {
            String::new()
        }
    }

    pub fn status(&self, foreground: bool) -> String {
        let status = if self.paused {
            "Микрофон выключен"
        } else if !self.connected() {
            "Жду игру. Без отправки"
        } else if !foreground {
            "Игра в фоне. Без отправки"
        } else if self.ready {
            "Слушаю"
        } else {
            self.detail
        };
        status.to_owned()
    }

    pub fn offer(&mut self, stamp: Option<u64>, text: &str, ended: u64, foreground: bool) -> bool {
        static SAFE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"\A[A-Za-zА-Яа-яЁё0-9][A-Za-zА-Яа-яЁё0-9 .,!?'-]{0,79}\z").unwrap()
        });
        let now = self.now();
        if stamp.is_none()
            || stamp != self.capture_at(self.version, foreground, now)
            || !matches!(now.checked_sub(ended), Some(0..=3500))
            || now.saturating_sub(self.last) < 1100
        {
            return false;
        }
        let text = text
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .replace(['—', '–'], "-")
            .replace('…', "...");
        if !SAFE.is_match(&text) || !text.chars().any(char::is_alphabetic) {
            return false;
        }
        let key: String = text
            .chars()
            .filter(|symbol| symbol.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect();
        self.seen.retain(|_, time| now.saturating_sub(*time) < 8000);
        if self.seen.contains_key(&key) {
            return false;
        }
        self.seen.insert(key, now);
        self.last = now;
        self.pending = Some(Message {
            id: new_id(),
            text,
            deadline: ended.saturating_add(4000).min(now.saturating_add(900)),
            reserved: false,
        });
        true
    }

    fn poll(&mut self, request: Request<'_>, foreground: bool) -> String {
        let now = self.now();
        let age = self.pulse_age(now);
        if request.session != self.session
            || scope(request.phase) != scope(&self.phase)
            || age > RECONNECT_MS
        {
            self.desired = default_channel(request.session, request.phase);
            self.change(false);
        }
        let mode = if self.paused {
            "pause"
        } else if !self.armed || !foreground {
            "off"
        } else {
            self.desired
        };
        let confirmed = self.armed
            && !self.paused
            && foreground
            && request.revision == self.revision
            && request.confirms(self.desired);
        if self.phase != request.phase
            || self.session != request.session
            || confirmed != self.ready
            || age > PULSE_MS
        {
            self.reset();
        }
        self.detail = request.detail();
        request.phase.clone_into(&mut self.phase);
        request.session.clone_into(&mut self.session);
        self.ready = confirmed;
        self.pulse = now;
        let reply = format!(
            "VC3|{}|{}|{mode}|{}",
            request.nonce, request.session, self.revision
        );
        let Some(message) = &mut self.pending else {
            return reply;
        };
        if !confirmed || message.deadline <= now {
            self.pending = None;
        } else if request.commit == "0" && !message.reserved {
            message.reserved = true;
            return format!("{reply}|offer|{}", message.id);
        } else if message.reserved && request.commit == message.id {
            let deadline = message.deadline.min(now.saturating_add(240));
            let text = utf8_percent_encode(&message.text, ESCAPE);
            let response = format!("{reply}|send|{}|{deadline}|{text}", message.id);
            self.pending = None;
            return response;
        }
        reply
    }

    pub fn respond(&mut self, request: &str, secret: &str, foreground: bool) -> Option<String> {
        let request = Request::parse(request, secret)?;
        let reply = self.poll(request, foreground);
        let body = format!("<!doctype html><title>{reply}</title>");
        Some(format!(
            "HTTP/1.1 200 OK\r\n\
             Content-Type: text/html; charset=utf-8\r\n\
             Cache-Control: no-store\r\n\
             Referrer-Policy: no-referrer\r\n\
             Content-Security-Policy: default-src 'none'; frame-ancestors 'none'\r\n\
             Connection: close\r\n\
             Content-Length: {}\r\n\r\n{body}",
            body.len()
        ))
    }
}

#[cfg(test)]
#[path = "bridge/tests.rs"]
mod tests;
