use super::*;

const START: u64 = 1_800_000_000_000;
const SECRET: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const NONCE: &str = "1800000000000-1";
const LOBBY: &str = "lobby.party.closed.ok";
const GAME: &str = "online.allies.closed.ok";
const TRAINING: &str = "practice.allies.closed.ok";

fn armed() -> Bridge {
    let mut bridge = Bridge {
        test_time: Some(START),
        ..Bridge::default()
    };
    bridge.arm(true);
    bridge
}

fn playing() -> Bridge {
    let mut bridge = armed();
    bridge.request("1", GAME, "blocked");
    bridge.request("1", GAME, "team");
    assert!(bridge.ready);
    bridge
}

fn http(session: &str, report: &str, route: &str, revision: &str, commit: &str) -> String {
    format!(
        "GET /v3/{SECRET}/{session}/{route}/{report}/{NONCE}/{revision}/{commit} HTTP/1.1\r\nHost: localhost:17869\r\n\r\n"
    )
}

impl Bridge {
    pub(crate) fn request(&mut self, session: &str, report: &str, route: &str) -> Vec<String> {
        self.commit(session, report, route, "0")
    }

    fn commit(&mut self, session: &str, report: &str, route: &str, ticket: &str) -> Vec<String> {
        let request = http(session, report, route, &self.revision, ticket);
        self.exchange(&request, session, true)
    }

    fn exchange(&mut self, request: &str, session: &str, foreground: bool) -> Vec<String> {
        let response = self.respond(request, SECRET, foreground).unwrap();
        let (headers, body) = response.split_once("\r\n\r\n").unwrap();
        assert_eq!(
            headers,
            format!(
                "HTTP/1.1 200 OK\r\n\
             Content-Type: text/html; charset=utf-8\r\n\
             Cache-Control: no-store\r\n\
             Referrer-Policy: no-referrer\r\n\
             Content-Security-Policy: default-src 'none'; frame-ancestors 'none'\r\n\
             Connection: close\r\n\
             Content-Length: {}",
                body.len()
            )
        );
        let title = body
            .strip_prefix("<!doctype html><title>")
            .unwrap()
            .strip_suffix("</title>")
            .unwrap();
        let fields: Vec<_> = title.split('|').map(str::to_owned).collect();
        assert_eq!(fields[..3], ["VC3", NONCE, session]);
        assert_eq!(fields[4], self.revision);
        fields
    }

    fn stamp(&self) -> Option<u64> {
        self.capture(self.version(), true)
    }

    fn reserve(&mut self) -> String {
        assert!(self.offer(self.stamp(), "Hello", self.now(), true));
        let offer = self.request("1", GAME, "team");
        assert_eq!(offer[5], "offer");
        offer[6].clone()
    }
}

#[test]
fn lobby_offer_cannot_cross_into_match() {
    let mut bridge = armed();
    let initial = bridge.request("1", "lobby.unknown.closed.start", "blocked");
    assert_eq!(initial[3], "party");
    assert!(!bridge.ready);
    assert!(!bridge.switch(0, true));
    assert!(!bridge.switch(1, true));
    let confirmed = bridge.request("1", LOBBY, "party");
    assert!(bridge.ready);
    assert_eq!(initial[4], confirmed[4]);
    assert!(bridge.offer(bridge.stamp(), "Hello", START, true));
    let offer = bridge.request("1", LOBBY, "party");
    assert_eq!(offer[5], "offer");
    let pregame = "pregame.teamcmd.closed.ok";
    let transition = bridge.commit("2", pregame, "team", &offer[6]);
    assert_eq!(transition.len(), 5);
    assert_eq!(transition[3], "team");
    assert_ne!(transition[4], offer[4]);
    assert!(!bridge.ready);
    bridge.request("2", pregame, "team");
    assert!(bridge.ready);
    bridge.request("2", "online.allcmd.closed.ok", "team");
    assert!(!bridge.ready);
    bridge.request("2", GAME, "team");
    assert!(bridge.ready);
}

#[test]
fn unavailable_chat_stays_local_until_the_game_confirms_the_recipient() {
    for (phase, channel, target) in [
        ("lobby", "party", "party"),
        ("practice", "team", "allies"),
        ("pregame", "team", "allies"),
        ("online", "team", "native"),
    ] {
        let mut bridge = armed();
        for reason in ["unknown", "unavailable"] {
            let report = format!("{phase}.{reason}.closed.ok");
            assert_eq!(bridge.request("1", &report, "blocked")[3], channel);
            assert_eq!(bridge.status(true), "Чат недоступен. Без отправки");
            assert!(bridge.stamp().is_none());
            assert!(!bridge.offer(bridge.stamp(), "Local", START, true));
        }
        let ready = format!("{phase}.{target}.closed.ok");
        assert_eq!(bridge.request("1", &ready, channel).len(), 5);
        assert_eq!(bridge.status(true), "Слушаю");
        assert!(bridge.offer(bridge.stamp(), "New", START, true));
        assert_eq!(bridge.request("1", &ready, channel)[5], "offer");
    }
}

#[test]
fn round_transitions_keep_manual_channels_and_allow_switching_before_play() {
    let mut bridge = armed();
    assert_eq!(bridge.request("1", LOBBY, "blocked")[3], "party");
    let countdown = "pregame.teamcmd.closed.ok";
    assert_eq!(bridge.request("2", countdown, "blocked")[3], "team");
    assert!(bridge.switch(1, true));
    for phase in ["pregame", "hud", "hidden", "pregame", "hud", "pregame"] {
        let report = format!("{phase}.allcmd.closed.ok");
        let route = if phase == "hidden" { "blocked" } else { "all" };
        assert_eq!(bridge.request("2", &report, route)[3], "all");
        assert_eq!(bridge.ready, phase != "hidden");
    }
    assert!(bridge.switch(3, true));
    assert_eq!(
        bridge.request("2", "pregame.party.closed.ok", "party")[3],
        "party"
    );
    assert!(bridge.switch(0, true));
    assert_eq!(bridge.request("2", countdown, "team")[3], "team");
    assert!(bridge.ready);
    assert_eq!(bridge.request("3", LOBBY, "blocked")[3], "party");
    assert!(!bridge.switch(1, true));
}

#[test]
fn manual_channels_survive_respawn_but_not_new_match() {
    let mut bridge = playing();
    let old_version = bridge.version();
    assert!(bridge.switch(1, true));
    let version = bridge.version();
    assert_ne!(version, old_version);
    for phase in ["online", "dead", "online"] {
        let reply = bridge.request("1", &format!("{phase}.allcmd.closed.ok"), "all");
        assert_eq!(reply[3], "all");
        assert!(bridge.ready);
        assert_eq!(bridge.version(), version);
        assert!(bridge.capture(old_version, true).is_none());
    }
    assert!(bridge.switch(3, true));
    assert_eq!(
        bridge.request("1", "online.party.closed.ok", "party")[3],
        "party"
    );
    assert!(bridge.ready);
    assert_eq!(bridge.request("3", GAME, "blocked")[3], "team");
}

#[test]
fn pause_and_rearm_preserve_lobby_default_and_require_safe_target() {
    let mut bridge = playing();
    assert!(bridge.switch(2, true));
    assert_eq!(bridge.request("4", LOBBY, "blocked")[3], "pause");
    assert!(bridge.paused() && !bridge.ready);
    assert_eq!(bridge.status(true), "Микрофон выключен");
    assert!(bridge.switch(2, true));
    assert_eq!(bridge.request("4", LOBBY, "party")[3], "party");
    assert!(bridge.ready);
    bridge.arm(false);
    assert_eq!(bridge.request("4", LOBBY, "party")[3], "off");
    assert!(!bridge.ready);
    assert!(!bridge.switch(3, true));
    bridge.arm(true);
    assert_eq!(bridge.request("4", LOBBY, "party")[3], "party");
    assert!(bridge.ready);
    for report in [
        "lobby.teamcmd.closed.ok",
        "lobby.allcmd.closed.ok",
        "lobby.unknown.closed.ok",
        "lobby.party.draft.ok",
        "lobby.party.open.ok",
    ] {
        bridge.request("4", report, "party");
        assert!(!bridge.ready, "{report}");
    }
    assert_eq!(bridge.request("4", GAME, "blocked")[3], "team");
    assert!(bridge.switch(1, true));
    bridge.test_time = Some(START + 851);
    assert_eq!(bridge.request("4", GAME, "blocked")[3], "team");
    bridge.request("0", LOBBY, "party");
    assert!(!bridge.ready);
    assert!(bridge.channel().is_empty());
    assert!(!bridge.switch(3, true));
}

#[test]
fn training_permissions_and_local_only_transitions() {
    let mut bridge = armed();
    for phase in ["practice", "tools"] {
        let initial = bridge.request("5", &format!("{phase}.unknown.closed.ok"), "blocked");
        assert_eq!(initial[3], "team");
        assert!(!bridge.ready);
        assert!(bridge.status(true).contains("Без отправки"));
        for target in [
            "allies", "native", "teamcmd", "all", "allcmd", "party", "unknown",
        ] {
            bridge.request("5", &format!("{phase}.{target}.closed.ok"), "team");
            let allowed = matches!(target, "allies" | "native")
                || (phase == "practice" && target == "teamcmd");
            assert_eq!(bridge.ready, allowed, "{phase}.{target}");
        }
        for input in ["open", "focused", "draft", "missing", "disabled"] {
            bridge.request("5", &format!("{phase}.allies.{input}.ok"), "team");
            assert!(!bridge.ready, "{phase}.{input}");
        }
        assert!(bridge.switch(3, true));
        bridge.request("5", &format!("{phase}.party.closed.ok"), "party");
        assert!(bridge.ready);
        assert!(bridge.switch(1, true));
        bridge.request("5", &format!("{phase}.allcmd.closed.ok"), "all");
        assert!(!bridge.ready);
        bridge.request("5", &format!("{phase}.all.closed.ok"), "all");
        assert!(bridge.ready);
    }
    let stamp = bridge.stamp();
    let version = bridge.version();
    for reason in [
        "ChatDisabled",
        "TeamSpectator",
        "replay_playback",
        "GameStateWaitForMapToLoad",
        "inPostGame",
    ] {
        bridge.request("0", &format!("{reason}.unknown.closed.ok"), "blocked");
        assert!(bridge.status(true).contains("Без отправки"));
        assert!(bridge.capture(version, true).is_none());
    }
    bridge.request("6", TRAINING, "blocked");
    bridge.request("6", TRAINING, "team");
    assert_eq!(bridge.version(), version);
    assert!(bridge.ready);
    assert!(!bridge.offer(stamp, "Old message", START, true));
    assert!(bridge.offer(bridge.stamp(), "New message", START, true));
    let offer = bridge.request("6", TRAINING, "team");
    assert_eq!(offer[5], "offer");
    let sent = bridge.commit("6", TRAINING, "team", &offer[6]);
    assert_eq!(sent[5], "send");
    assert_eq!(sent[8], "New%20message");
}

#[test]
fn foreground_and_channel_authorization() {
    let mut bridge = armed();
    assert!(!bridge.switch(1, true));
    assert!(!bridge.switch(3, true));
    assert!(!bridge.offer(None, "Hello", START, true));
    bridge.request("1", GAME, "blocked");
    for report in [
        "waiting.native.closed.ok",
        "online.native.closed.timeout",
        "hidden.allies.closed.ok",
    ] {
        bridge.request("1", report, "team");
        assert!(!bridge.ready, "{report}");
    }
    for phase in ["online", "local", "hud", "pregame", "dead"] {
        bridge.request("1", &format!("{phase}.native.closed.ok"), "team");
        assert!(bridge.ready);
    }
    bridge.request("1", GAME, "team");
    assert_eq!(bridge.status(true), "Слушаю");
    assert_eq!(bridge.status(false), "Игра в фоне. Без отправки");
    assert_eq!(bridge.channel(), "TEAM");
    assert!(!bridge.switch(1, false));
    assert!(!bridge.switch(3, false));
    assert!(!bridge.switch(4, true));
    assert!(bridge.capture(bridge.version(), false).is_none());
    assert!(!bridge.offer(bridge.stamp(), "Hello", START, false));
    let ticket = bridge.reserve();
    let request = http("1", GAME, "team", &bridge.revision, &ticket);
    let reply = bridge.exchange(&request, "1", false);
    assert_eq!(reply[3], "off");
    assert_eq!(reply.len(), 5);
    assert!(bridge.stamp().is_none());
    assert_eq!(bridge.exchange(&request, "1", true).len(), 5);
    assert!(bridge.switch(1, true));
    bridge.request("1", "waiting.allcmd.closed.ok", "all");
    assert!(bridge.ready);
    assert!(bridge.switch(3, true));
    bridge.request("1", "waiting.party.closed.ok", "party");
    assert!(bridge.ready);
}

#[test]
fn unsafe_or_stale_commit_cancels_the_reservation() {
    for (report, route, stale) in [
        (GAME, "blocked", false),
        (GAME, "party", false),
        (GAME, "team", true),
        ("dead.allies.closed.ok", "team", false),
        ("online.allies.draft.ok", "team", false),
        ("online.allies.closed.error", "team", false),
        ("online.all.closed.ok", "team", false),
    ] {
        let mut bridge = playing();
        let stamp = bridge.stamp();
        let ticket = bridge.reserve();
        let revision = if stale { "0" } else { &bridge.revision };
        let request = http("1", report, route, revision, &ticket);
        assert_eq!(bridge.exchange(&request, "1", true).len(), 5);
        assert_eq!(bridge.commit("1", GAME, "team", &ticket).len(), 5);
        assert_ne!(bridge.stamp(), stamp);
    }
}

#[test]
fn offer_must_be_reserved_and_can_be_redeemed_only_once() {
    let mut bridge = playing();
    assert!(bridge.offer(bridge.stamp(), "  Don't\t rush,\nmid!?  ", START, true));
    let ticket = bridge.pending.as_ref().unwrap().id.clone();
    assert_eq!(bridge.commit("1", GAME, "team", &ticket).len(), 5);
    let offer = bridge.request("1", GAME, "team");
    assert_eq!(offer[5..], ["offer", &ticket]);
    assert_eq!(bridge.request("1", GAME, "team").len(), 5);
    assert_eq!(bridge.commit("1", GAME, "team", &"0".repeat(32)).len(), 5);
    let sent = bridge.commit("1", GAME, "team", &ticket);
    assert_eq!(
        sent[5..],
        [
            "send",
            &ticket,
            "1800000000240",
            "Don%27t%20rush%2C%20mid%21%3F"
        ]
    );
    assert_eq!(bridge.commit("1", GAME, "team", &ticket).len(), 5);
}

#[test]
fn pulse_boundaries_and_clock_rollback_fail_closed() {
    let mut bridge = playing();
    let stamp = bridge.stamp();
    bridge.test_time = Some(START + 649);
    assert_eq!(bridge.stamp(), stamp);
    bridge.test_time = Some(START + 650);
    assert!(bridge.stamp().is_none());
    bridge.test_time = Some(START + 800);
    assert!(bridge.connected());
    bridge.test_time = Some(START + 801);
    assert!(!bridge.connected());
    assert!(bridge.channel().is_empty());
    assert_eq!(bridge.status(true), "Жду игру. Без отправки");
    bridge.test_time = Some(START + 850);
    assert!(bridge.switch(1, true));
    assert_eq!(bridge.request("1", "online.all.closed.ok", "all")[3], "all");
    bridge.test_time = Some(START + 1701);
    assert!(!bridge.switch(3, true));
    assert_eq!(bridge.request("1", GAME, "team")[3], "team");
    bridge.request("1", GAME, "team");
    let ticket = bridge.reserve();
    bridge.test_time = Some(START + 1700);
    assert!(!bridge.connected());
    assert!(bridge.stamp().is_none());
    assert!(!bridge.switch(1, true));
    assert_eq!(bridge.commit("1", GAME, "team", &ticket).len(), 5);
    assert!(!bridge.ready);
}

#[test]
fn delivery_obeys_each_deadline_and_pulse_gap() {
    for (age, elapsed, allowed) in [
        (0, 899, true),
        (0, 900, false),
        (3500, 499, true),
        (3500, 500, false),
    ] {
        let mut bridge = playing();
        assert!(!bridge.offer(bridge.stamp(), "Future", START + 1, true));
        assert!(!bridge.offer(bridge.stamp(), "Stale", START - 3501, true));
        assert!(bridge.offer(bridge.stamp(), "Hello", START - age, true));
        bridge.test_time = Some(START + 250);
        let offer = bridge.request("1", GAME, "team");
        bridge.test_time = Some(START + elapsed);
        let reply = bridge.commit("1", GAME, "team", &offer[6]);
        if allowed {
            assert_eq!(reply[5], "send");
            assert_eq!(reply[7], (START + elapsed + 1).to_string());
        } else {
            assert_eq!(reply.len(), 5);
        }
    }
    for gap in [800, 801] {
        let mut bridge = playing();
        let ticket = bridge.reserve();
        let revision = bridge.revision.clone();
        bridge.test_time = Some(START + gap);
        let reply = bridge.commit("1", GAME, "team", &ticket);
        assert_eq!(reply[4], revision);
        assert_eq!(reply.len(), if gap == 800 { 9 } else { 5 });
    }
}

#[test]
fn russian_text_survives_delivery_and_duplicate_checks() {
    let mut bridge = playing();
    for (index, original, expected) in [
        (0, "Дрём справа!", "Дрём справа!"),
        (1, "Ещё двое — слева…", "Ещё двое - слева..."),
        (2, "Ёж на миду", "Ёж на миду"),
    ] {
        let now = START + index * 1100;
        bridge.test_time = Some(now);
        bridge.request("1", GAME, "team");
        assert!(bridge.offer(bridge.stamp(), original, now, true));
        let offer = bridge.request("1", GAME, "team");
        let reply = bridge.commit("1", GAME, "team", &offer[6]);
        assert_eq!(reply[5], "send");
        assert!(reply[8].is_ascii());
        let decoded = percent_encoding::percent_decode_str(&reply[8]);
        assert_eq!(decoded.decode_utf8().unwrap(), expected);
        bridge.test_time = Some(now + 550);
        bridge.request("1", GAME, "team");
    }
    bridge.test_time = Some(START + 3300);
    bridge.request("1", GAME, "team");
    assert!(!bridge.offer(bridge.stamp(), "ДРЁМ справа", bridge.now(), true));
    assert!(bridge.offer(bridge.stamp(), &"я".repeat(80), bridge.now(), true));
}

#[test]
fn text_allowlist_rate_limit_and_duplicate_window() {
    let mut bridge = playing();
    let stamp = bridge.stamp();
    for text in [
        "",
        "   ",
        "123.?!",
        "-hello",
        "Привет;quit",
        "Привет\"",
        "Привет|send",
        "Привет💬",
        &"я".repeat(81),
        "say \"hi\"",
        "hi;quit",
        "<hi>",
        "bad\0text",
        "hi|send",
        "hello/",
        "a_b",
        &"a".repeat(81),
    ] {
        assert!(!bridge.offer(stamp, text, START, true), "{text:?}");
    }
    assert!(bridge.offer(stamp, "Hello, 12!", START, true));
    for elapsed in [600, 1099, 1100]
        .into_iter()
        .chain((1700..8000).step_by(600))
        .chain([7999, 8000])
    {
        bridge.test_time = Some(START + elapsed);
        bridge.request("1", GAME, "team");
        assert_eq!(bridge.stamp(), stamp);
        match elapsed {
            1099 | 1100 => assert_eq!(
                bridge.offer(stamp, &"a".repeat(80), bridge.now(), true),
                elapsed == 1100
            ),
            7999 | 8000 => assert_eq!(
                bridge.offer(stamp, "HEL-LO12", bridge.now(), true),
                elapsed == 8000
            ),
            _ => {}
        }
    }
}

#[test]
fn invalid_http_or_key_cannot_change_state_or_redeem_ticket() {
    let mut bridge = playing();
    let ticket = bridge.reserve();
    let request = http("1", GAME, "team", &bridge.revision, &ticket);
    let stamp = bridge.stamp();
    let host = "Host: localhost:17869";
    for invalid in [
        request.replace(SECRET, &"f".repeat(64)),
        request.replace("GET", "POST"),
        request.replace("/v3/", "/v2/"),
        request.replace("/1/", "/01/"),
        request.replace("/team/", "/TEAM/"),
        request.replace(GAME, "online.allies.closed"),
        request.replace(GAME, "online.allies.closed.ok.extra"),
        request.replace(NONCE, "180000000000-1"),
        request.replace(NONCE, "1800000000000-12345678901"),
        request.replace(&bridge.revision, "bad"),
        request.replace(&ticket, &"A".repeat(32)),
        request.replace("HTTP/1.1", "HTTP/2"),
        request.replace(host, "X-Host: localhost:17869"),
        request.replace(host, "Host: 127.0.0.1:17869"),
        request.replace(host, "Host: localhost:17869\r\nHost: local"),
        request.replace(host, "Host: local\r\n\r\nHost: localhost:17869"),
        request.replace(host, "Host: localhost:17869\r\nTransfer-Encoding: chunked"),
        request.replace(host, "Host: localhost:17869\r\nContent-Length: 1"),
        request.replace(host, "Host: localhost:17869\r\n Bad: folded"),
        request.replace("\r\n", "\n"),
        request.trim_end().to_owned(),
        format!("{request}{request}"),
        request.replace(host, &format!("{host}\r\nX-Pad: {}", "x".repeat(8192))),
    ] {
        assert!(bridge.respond(&invalid, SECRET, true).is_none());
    }
    assert!(bridge.respond(&request, "", true).is_none());
    assert!(
        bridge
            .respond(&request.replace(SECRET, "abc"), "abc", true)
            .is_none()
    );
    assert_eq!(bridge.stamp(), stamp);
    let valid = request
        .replace("HTTP/1.1", "HTTP/1.0")
        .replace(host, "hOST: LOCALHOST:17869\r\nAccept: */*");
    assert_eq!(bridge.exchange(&valid, "1", true)[5], "send");
}

#[test]
fn replacing_microphone_invalidates_pending_audio_without_changing_recipient() {
    let mut bridge = playing();
    let version = bridge.version();
    let ticket = bridge.reserve();
    bridge.reset_input();
    assert_ne!(bridge.version(), version);
    assert!(bridge.capture(version, true).is_none());
    assert_eq!(bridge.commit("1", GAME, "team", &ticket).len(), 5);
    assert!(bridge.switch(1, true));
    bridge.reset_input();
    assert_eq!(bridge.desired, "all");
    assert!(bridge.switch(2, true));
    bridge.reset_input();
    assert!(bridge.paused());
    assert!(bridge.stamp().is_none());
}
