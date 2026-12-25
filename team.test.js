const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const targets = { team: "ChatTarget_GameAllies", all: "ChatTarget_GameAll", party: "ChatTarget_Party" };
const live = ["GameStateInProgress", "joined_team"];
const lobby = ["GameStateInit", "InDashboard", "HasParty"];
const practice = [
    "connectedToHeroTesting", "connectedToHeroTraining", "connectedToNewPlayerSandbox", "connectedToTutorial"
];
const placeholder = "X".repeat(64);
const bridgePrefix = "https://localhost:17869/v3/";
const source = fs.readFileSync(path.join(__dirname, "team.js"), "utf8");
const code = process.env.VOICE_VPK ? packagedCode(process.env.VOICE_VPK) : source;

function packagedCode(filename) {
    const archive = fs.readFileSync(filename);
    const headerSize = 816;
    const start = 12 + archive.readUInt32LE(8);
    const end = start + archive.readUInt32LE(start);
    const script = archive.subarray(start + headerSize, end).toString();
    const unpaired = script.replace(/\/v3\/[a-f0-9]{64}\//, `/v3/${placeholder}/`);
    assert.ok(unpaired === source, "Packaged script differs from team.js");
    return script;
}

function world(classes = live, route = null) {
    let now = 1800000000000;
    let tick;
    let queued = "";
    let serial = 0;
    const view = {
        route,
        match: 100,
        sent: [],
        commands: [],
        chatRequests: 0,
        blurRequests: [],
        reports: [],
        diagnostics: [],
        unexpectedEvents: [],
        badges: [],
        online: true,
        revision: "a".repeat(32)
    };
    view.badge = {
        style: {},
        set text(name) { view.badges.push(name); },
        get text() { return view.badges.at(-1); }
    };

    function panel(id, parent) {
        return {
            id,
            classes: new Set(),
            text: "",
            valid: true,
            focused: false,
            acceptsFocus: true,
            style: { opacity: "0.9" },
            IsValid() { return this.valid; },
            BHasKeyFocus() { return this.focused; },
            BAcceptsFocus() { return this.acceptsFocus; },
            SetAcceptsFocus(enabled) { this.acceptsFocus = enabled; },
            SetFocus() { view.unexpectedEvents.push("SetFocus"); },
            BHasClass(name) { return this.classes.has(name); },
            GetParent: () => parent,
            FindChildTraverse: name => children[name]
        };
    }

    function respond(url) {
        const [session, requested, report, nonce, revision, ticket] = url.split("/").slice(-6);
        view.reports.push({ session, requested, report, nonce, revision, ticket });
        if (!view.online) return;
        const mode = view.route || (report.startsWith("lobby.") ? "party" : "team");
        const title = ["VC3", nonce, session, mode, view.revision];
        if (queued && requested === mode && revision === view.revision && session !== "0") {
            const token = String(serial).padStart(32, "0");
            if (ticket === "0") {
                title.push("offer", token);
            } else if (ticket === token) {
                title.push("send", token, now + 240, encodeURIComponent(queued));
                queued = "";
            }
        }
        this.title = title.join("|");
    }

    const hud = panel("Hud", null);
    const chat = panel("Chat", hud);
    hud.classes = new Set(classes);
    const children = {
        ChatInput: panel("ChatInput", chat),
        ChatTargetLabel: panel("ChatTargetLabel", chat),
        gameplay_hud: panel("gameplay_hud", hud),
        TopBar: panel("TopBar", hud),
        DltBridge: { SetURL: respond }
    };
    const sandbox = {
        Game: { GetMatchID: () => view.match },
        Date: { now: () => now },
        $: {
            Msg(message) { view.diagnostics.push(message); },
            GetContextPanel: () => chat,
            Schedule(delay, callback) { tick = callback; },
            CreatePanel: () => view.badge,
            RegisterEventHandler() {},
            DispatchEvent(event, arg) {
                if (event === "CitadelConCommand" && (arg === "say_chat_team" || arg === "say_chat")) {
                    view.chatRequests++;
                    if (children.ChatInput.acceptsFocus || chat.style.opacity !== "0") {
                        view.unexpectedEvents.push("unprotected chat activation");
                    }
                    return view.onChatRequest(arg);
                }
                if (event === "CitadelChatInputBlur") {
                    view.blurRequests.push(arg.id);
                    if (children.ChatInput.focused || children.ChatInput.text || children.ChatInput.acceptsFocus) {
                        view.unexpectedEvents.push("closing user chat");
                    }
                    return view.onBlurRequest(arg);
                }
                if (event === "CitadelConCommand" && /^(?:cmd )?(say_team|say) ".+"$/.test(arg)) {
                    view.commands.push(arg);
                    return view.onCommand(arg);
                }
                if (event === "CitadelChatInputSubmitted" || event === "CitadelChatTextSubmitted") {
                    view.sent.push(arg.text);
                    return view.onSubmit(arg);
                }
                view.unexpectedEvents.push(event === "CitadelConCommand" ? arg : event);
            }
        }
    };
    Object.assign(view, {
        chat, hud, children, sandbox,
        step(count = 1) {
            for (let frame = 0; frame < count; frame++) {
                now += 40;
                tick();
            }
            assert.deepEqual(view.unexpectedEvents, [], "Unexpected Panorama event");
        },
        speak(text = "Fall back!") {
            serial++;
            queued = text;
        },
        target(channel) {
            for (const value of Object.values(targets)) chat.classes.delete(value);
            if (channel) chat.classes.add(targets[channel]);
        },
        onCommand() { return true; },
        onSubmit() {},
        onChatRequest() { return false; },
        onBlurRequest() { view.blur(); return true; },
        focus() {
            chat.classes.add("ChatExpanded");
            children.ChatInput.focused = true;
            sandbox.DLTChatInputFocused();
        },
        blur() {
            chat.classes.delete("ChatExpanded");
            children.ChatInput.focused = false;
        },
        rebuild() {
            children.ChatInput.valid = false;
            children.ChatInput = panel("ChatInput", chat);
        },
        last() { return view.reports.at(-1); }
    });
    vm.runInNewContext(code, sandbox, { filename: "team.js" });
    return view;
}

function expectNoDelivery(view) {
    assert.deepEqual(view.commands, []);
    assert.deepEqual(view.sent, []);
}

function waitForCommit(view) {
    view.speak();
    for (let frame = 0; frame < 12 && view.last().ticket === "0"; frame++) view.step();
    assert.notEqual(view.last().ticket, "0");
}

function removeGameplayHud(view) {
    view.match = 0;
    delete view.children.gameplay_hud;
    delete view.children.TopBar;
}

test("installer can replace exactly one key in the VC3 endpoint", () => {
    assert.equal(source.split(placeholder).length, 2);
    assert.ok(source.includes(bridgePrefix + placeholder + "/"));
});

test("waiting for players: no joined_team, match ID, gameplay panels or typed message needed", () => {
    const view = world(["GameStateWaitingForPlayersToJoin"]);
    removeGameplayHud(view);
    view.step(32);
    expectNoDelivery(view);
    assert.equal(view.last().report, "pregame.teamcmd.closed.ok");
    assert.equal(view.last().requested, "team");
    assert.equal(view.badge.text, "VOICE  /  TEAM");

    view.speak();
    view.step(10);
    assert.deepEqual(view.commands, ['say_team "Fall back!"']);
    assert.deepEqual(view.sent, []);
    assert.deepEqual(view.badges, ["VOICE  /  TEAM"]);
});

test("lobby delivery survives unavailable HTML events and title properties", () => {
    const view = world(lobby);
    view.target("party");
    const bridge = view.children.DltBridge;
    const unsupported = () => { throw new Error("Unavailable in this Panorama version"); };
    view.sandbox.$.RegisterEventHandler = unsupported;
    bridge.SetAcceptsInput = unsupported;
    bridge.GetTitle = unsupported;
    let response;
    Object.defineProperty(bridge, "title", {
        get: unsupported,
        set(value) { response = value; }
    });
    bridge.GetAttributeString = name => name === "title" ? response : "";
    view.step(24);
    assert.equal(view.last().requested, "party");
    view.speak();
    view.step(12);
    assert.deepEqual(view.sent, ["Fall back!"]);
    assert.deepEqual(view.commands, []);
});

test("known channels need no focus or initialization", () => {
    for (const route of ["team", "all", "party"]) {
        const view = world(live, route);
        view.target(route);
        view.step(18);
        assert.equal(view.last().requested, route);
        expectNoDelivery(view);
    }
});

test("Russian messages reach native chat in the lobby, game and sandbox", () => {
    for (const [flags, route] of [
        [lobby, "party"], [live, "team"], [live, "party"], [live, "all"], [[practice[2]], "team"]
    ]) {
        const view = world(flags, route);
        view.target(route);
        view.step(24);
        view.speak("Ёж, ещё двое слева!");
        view.step(16);
        assert.deepEqual(view.sent, ["Ёж, ещё двое слева!"]);
        assert.deepEqual(view.commands, []);
    }
});

test("Russian text also works through direct TEAM and ALL commands", () => {
    for (const [flags, route, command] of [
        [live, "team", "say_team"], [live, "all", "say"], [[practice[2]], "team", "cmd say_team"]
    ]) {
        const view = world(flags, route);
        view.step(25);
        view.speak("Дрём справа!");
        view.step(32);
        view.speak("я".repeat(80));
        view.step(16);
        assert.deepEqual(view.commands, [`${command} "Дрём справа!"`, `${command} "${"я".repeat(80)}"`]);
        assert.deepEqual(view.sent, []);
    }
});

test("PARTY uses its own color and ignores expansion outside the actual chat", () => {
    const view = world(live, "team");
    const colors = new Set();
    for (const route of ["team", "all", "party"]) {
        view.route = route;
        view.target(route);
        if (route === "party") {
            view.hud.classes.add("ChatExpanded");
            view.children.ChatTargetLabel.classes.add("ChatExpanded");
        }
        view.step(30);
        assert.equal(view.last().requested, route);
        assert.equal(view.badge.text, "VOICE  /  " + route.toUpperCase());
        colors.add(view.badge.style.color);
    }
    assert.equal(colors.size, 3);
    view.speak("Just us");
    view.step(16);
    assert.deepEqual(view.sent, ["Just us"]);
    assert.deepEqual(view.commands, []);
});

test("Esc cancels an outstanding offer, shows neutral OFF and recovers without typing", () => {
    for (const [flags, route] of [[live, "team"], [lobby, "party"], [[practice[2]], "all"]]) {
        const view = world(flags, route);
        view.target(route);
        view.step(24);
        const color = view.badge.style.color;
        waitForCommit(view);
        view.hud.classes.add("InEscapeMenu");
        view.step(3);
        assert.equal(view.last().requested, "blocked");
        assert.equal(view.badge.text, "VOICE  /  OFF");
        assert.equal(view.badge.style.color, "#c0c5d3");
        view.step(35);
        view.hud.classes.delete("InEscapeMenu");
        view.step(28);
        assert.equal(view.last().requested, route);
        assert.equal(view.badge.style.color, color);
        assert.deepEqual(view.badges, ["VOICE  /  " + route.toUpperCase(), "VOICE  /  OFF", "VOICE  /  " + route.toUpperCase()]);
        expectNoDelivery(view);
    }
});

test("Esc during a guarded channel request releases the input without exposing an open chat", () => {
    const view = world([...live, "IsInParty"], "team");
    view.target("team");
    view.onChatRequest = () => view.chat.classes.add("ChatExpanded");
    view.step(24);
    assert.equal(view.badge.text, "VOICE  /  TEAM");
    view.route = "party";
    for (let frame = 0; frame < 20 && !view.chat.classes.has("ChatExpanded"); frame++) view.step();
    assert.equal(view.children.ChatInput.acceptsFocus, false);
    view.hud.classes.add("ShowEscapeMenu");
    view.step(3);
    assert.equal(view.chat.classes.has("ChatExpanded"), false);
    assert.equal(view.children.ChatInput.acceptsFocus, true);
    assert.equal(view.chat.style.opacity, "0.9");
    assert.equal(view.last().requested, "blocked");
    assert.equal(view.badge.text, "VOICE  /  OFF");
    expectNoDelivery(view);
});

test("a matching native game target switches to PARTY only if the chat confirms the change", () => {
    for (const responds of [true, false]) {
        const view = world([...live, "HasParty"], "party");
        view.target("team");
        let current = targets.team;
        Object.defineProperty(view.chat, "chat_target", {
            get: () => current,
            set(value) {
                current = value;
                if (responds && value === targets.party) view.target("party");
            }
        });
        view.step(60);
        view.speak("Private");
        view.step(30);
        assert.equal(current, responds ? targets.party : targets.team);
        assert.equal(view.last().requested, responds ? "party" : "blocked");
        assert.deepEqual(view.sent, responds ? ["Private"] : []);
        assert.deepEqual(view.commands, []);
        assert.ok(!view.reports.some(report => report.report.includes("conflict")));
        if (responds) assert.equal(view.chatRequests, 0);
    }
});

test("in-game PARTY can request the private channel but never sends to a game recipient", () => {
    for (const flags of [live, ["GameStatePreGame"], [practice[2]]]) {
        for (const result of ["party", "team", "all"]) {
            const view = world([...flags, "HasParty"], "party");
            view.target("all");
            const commands = [];
            view.onChatRequest = command => {
                commands.push(command);
                view.chat.classes.add("ChatExpanded");
                view.target(result);
            };
            view.step(90);
            assert.deepEqual(commands, result === "all" ? ["say_chat_team", "say_chat_team"] : ["say_chat_team"]);
            assert.equal(view.children.ChatInput.acceptsFocus, true);
            assert.equal(view.chat.style.opacity, "0.9");
            assert.equal(view.chat.classes.has("ChatExpanded"), false);
            view.speak("Private");
            view.step(30);
            if (result === "party") {
                assert.equal(view.last().requested, "party");
                assert.deepEqual(view.sent, ["Private"]);
                assert.deepEqual(view.commands, []);
            } else {
                assert.equal(view.last().requested, "blocked");
                assert.equal(view.badge.text, "VOICE  /  OFF");
                expectNoDelivery(view);
            }
        }
    }
});

test("a group keeps its native PARTY recipient across TEAM and ALL without opening chat", () => {
    const view = world(lobby);
    view.target("party");
    view.step(24);
    view.hud.classes = new Set(["HasParty", "GameStatePreGameWait"]);
    view.onChatRequest = command => view.target(command === "say_chat" ? "all" : "team");
    view.step(36);
    view.speak("Allies");
    view.step(36);
    view.hud.classes = new Set(["HasParty", ...live]);
    view.route = "all";
    view.step(36);
    view.speak("Everyone");
    view.step(36);
    view.route = "party";
    view.step(36);
    view.speak("Group only");
    view.step(36);
    assert.equal(view.chatRequests, 0);
    assert.deepEqual(view.commands, ['cmd say_team "Allies"', 'cmd say "Everyone"']);
    assert.deepEqual(view.sent, ["Group only"]);
    assert.deepEqual(view.badges, ["VOICE  /  PARTY", "VOICE  /  TEAM", "VOICE  /  ALL", "VOICE  /  PARTY"]);
});

test("in-game PARTY never activates over real input and recovers once the player is done", () => {
    for (const busy of [v => v.focus(), v => v.chat.classes.add("ChatExpanded"), v => { v.children.ChatInput.text = "draft"; }]) {
        const view = world([...live, "HasParty"], "party");
        view.target("team");
        busy(view);
        view.onChatRequest = () => view.target("party");
        view.step(60);
        assert.equal(view.chatRequests, 0);
        assert.equal(view.last().requested, "blocked");
        assert.deepEqual(view.blurRequests, []);
        assert.ok(view.diagnostics.some(line => /input online\.party\.(open|focused|draft)$/.test(line)));
        view.blur();
        view.children.ChatInput.text = "";
        view.step(40);
        assert.equal(view.last().requested, "party");
        expectNoDelivery(view);
    }
});

test("sandbox TEAM addresses the server when private chat actually opens as PARTY", () => {
    const view = world([practice[2], ...live]);
    view.onChatRequest = () => {
        view.chat.classes.add("ChatExpanded");
        view.target("party");
    };
    view.onCommand = command => command.startsWith("cmd say_team ");
    view.step(30);
    view.speak("Sandbox");
    view.step(55);
    assert.deepEqual(view.commands, ['cmd say_team "Sandbox"']);
    assert.deepEqual(view.sent, []);
    assert.deepEqual(view.badges, ["VOICE  /  TEAM"]);
    view.route = "party";
    view.step(30);
    view.speak("Just us");
    view.step(30);
    assert.deepEqual(view.sent, ["Just us"]);
});

test("a rejected sandbox send renews an exhausted probe once without replaying speech", () => {
    const view = world([practice[2]]);
    view.onCommand = () => false;
    view.step(100);
    assert.equal(view.chatRequests, 2);
    view.onChatRequest = () => view.target("team");
    view.speak("Lost");
    view.step(80);
    assert.equal(view.chatRequests, 3);
    assert.equal(view.last().report, "practice.allies.closed.ok");
    assert.deepEqual(view.commands, ['cmd say_team "Lost"']);
    assert.deepEqual(view.sent, []);
    view.speak("Next");
    view.step(20);
    assert.deepEqual(view.sent, ["Next"]);
});

test("sandbox TEAM can recover through a confirmed native switch after a command rejection", () => {
    const view = world([practice[2], ...live, "HasParty"], "team");
    view.target("party");
    let current = targets.party;
    Object.defineProperty(view.chat, "chat_target", {
        get: () => current,
        set(value) {
            current = value;
            if (value === targets.team) view.target("team");
        }
    });
    view.onCommand = () => false;
    view.step(30);
    view.speak("Rejected");
    view.step(40);
    assert.deepEqual(view.commands, ['cmd say_team "Rejected"']);
    assert.deepEqual(view.sent, []);
    assert.equal(view.last().report, "practice.allies.closed.ok");
    assert.equal(view.chatRequests, 0);
    view.speak("Next");
    view.step(18);
    assert.deepEqual(view.sent, ["Next"]);
});

test("a late native target replaces the direct route without flashing the badge", () => {
    const view = world(["GameStatePreGameWait"]);
    view.step(40);
    assert.equal(view.last().report, "pregame.teamcmd.closed.ok");
    view.target("team");
    view.step(18);
    assert.equal(view.last().report, "pregame.allies.closed.ok");
    view.hud.classes = new Set(["GameStatePreGame"]);
    view.step(18);
    assert.equal(view.last().requested, "team");
    assert.deepEqual(view.badges, ["VOICE  /  TEAM"]);
    view.speak();
    view.step(10);
    assert.deepEqual(view.sent, ["Fall back!"]);
    assert.deepEqual(view.commands, []);
});

test("a failed command never disables the next phrase or replays the old one", () => {
    for (const [flags, route, command] of [
        [live, "team", "say_team"], [["GameStatePreGameWait"], "team", "say_team"],
        [["connectedToNewPlayerSandbox"], "team", "cmd say_team"], [live, "all", "say"]
    ]) {
        for (const handler of [() => false, () => { throw new Error("unsupported"); }]) {
            const view = world(flags, route);
            view.onCommand = handler;
            view.step(25);
            view.speak("First");
            view.step(100);
            assert.deepEqual(view.commands, [command + ' "First"']);
            assert.equal(view.last().requested, route);
            view.onCommand = () => true;
            view.speak("Second");
            view.step(40);
            assert.deepEqual(view.commands, [command + ' "First"', command + ' "Second"']);
            assert.deepEqual(view.sent, []);
            const badge = "VOICE  /  " + route.toUpperCase();
            assert.deepEqual(view.badges, [badge, badge + "  /  NO ACK", badge]);
        }
    }
});

test("the first phrase uses the engine's symbolic recipient before any chat interaction", () => {
    for (const [flags, target, report, route] of [
        [lobby, "Party", "lobby.party.closed.ok", "party"],
        [["connectedToHeroTesting", "GameStateInProgress"], "party", "lobby.party.closed.ok", "party"],
        [live, "GameAllies", "online.native.closed.ok", "team"],
        [["connectedToNewPlayerSandbox"], "gameallies", "practice.native.closed.ok", "team"],
        [live, "GameAll", "online.all.closed.ok", "all"]
    ]) {
        const view = world(flags, route);
        view.chat.chat_target = target;
        view.step(20);
        assert.equal(view.last().report, report);
        view.speak("First");
        view.step(20);
        assert.deepEqual(view.sent, ["First"]);
        assert.deepEqual(view.commands, []);
        assert.equal(view.chat.chat_target, target);
    }
    for (const target of [0, 1, "ChatTarget_Team", "NotParty", "GameAlliesAndAll", "PartyInvite"]) {
        const view = world(lobby);
        view.chat.chat_target = target;
        view.speak();
        view.step(40);
        assert.equal(view.last().requested, "blocked");
        expectNoDelivery(view);
    }
});

test("a failed TEAM command cannot turn the cached PARTY target into a conflict", () => {
    const view = world(lobby);
    view.target("party");
    view.chat.chat_target = targets.party;
    view.step(20);
    view.hud.classes = new Set(live);
    view.onCommand = () => false;
    view.step(20);
    view.speak("First");
    view.step(35);
    assert.equal(view.chat.chat_target, targets.party);
    assert.equal(view.last().report, "online.teamcmd.closed.ok");
    view.onCommand = () => true;
    view.speak("Second");
    view.step(35);
    assert.deepEqual(view.sent, []);
    assert.deepEqual(view.commands, ['say_team "First"', 'say_team "Second"']);
    assert.deepEqual(view.badges, ["VOICE  /  PARTY", "VOICE  /  TEAM", "VOICE  /  TEAM  /  NO ACK", "VOICE  /  TEAM"]);
});

test("native party evidence from the player survives blur but not a new focus", () => {
    const view = world(lobby);
    view.step(16);
    view.focus();
    view.target("party");
    view.step(6);
    assert.equal(view.last().requested, "blocked");
    view.blur();
    view.target(null);
    view.step(16);
    assert.equal(view.last().requested, "party");
    view.focus();
    view.step(6);
    assert.equal(view.last().requested, "blocked");
    view.blur();
    view.step(15);
    assert.equal(view.last().requested, "blocked");
    view.rebuild();
    view.step(16);
    assert.equal(view.last().requested, "blocked");
});

test("a live gameplay panel can supply match flags when chat is a sibling", () => {
    const view = world(lobby);
    view.target("party");
    view.step(20);
    assert.equal(view.last().requested, "party");
    view.match = undefined;
    view.hud.classes = new Set(["HasParty"]);
    view.children.gameplay_hud.classes = new Set(live);
    view.step(35);
    assert.equal(view.last().report, "hud.teamcmd.closed.ok");
    assert.equal(view.last().requested, "team");
    view.speak("First");
    view.step(25);
    assert.deepEqual(view.commands, ['cmd say_team "First"']);
    assert.deepEqual(view.sent, []);
    assert.deepEqual(view.badges, ["VOICE  /  PARTY", "VOICE  /  TEAM"]);
    view.children.gameplay_hud.classes.add("TeamSpectator");
    view.step(20);
    assert.equal(view.last().session, "0");
    assert.equal(view.last().requested, "blocked");
});

test("private localized chat labels need independent game evidence", () => {
    const hideout = ["connectedToHideout", "InParty", "GameStateInProgress"];
    const labels = { "#citadel_chat_placeholder_party": "ГРУППЕ:", "#citadel_chat_placeholder_team": "(СОЮЗНИКАМ):" };
    for (const [flags, route] of [[hideout, "party"], [live, "team"]]) {
        const view = world(flags);
        view.sandbox.$.Localize = key => labels[key] || key;
        view.children.ChatTargetLabel.text = labels["#citadel_chat_placeholder_" + route];
        if (route === "team") view.children.ChatTargetLabel.classes.add(targets.team);
        view.step(25);
        assert.equal(view.last().requested, route);
        view.speak("First");
        view.step(35);
        assert.deepEqual(view.sent, ["First"]);
        assert.deepEqual(view.commands, []);
        assert.equal(view.children.ChatInput.focused, false);
        waitForCommit(view);
        view.children.ChatTargetLabel.text = "(ВСЕМ):";
        view.step(20);
        assert.deepEqual(view.sent, ["First"]);
        assert.deepEqual(view.commands, []);
    }
    for (const [flags, text, target] of [
        [lobby, "ГРУППЕ:", null], [["InHideout"], "ГРУППЕ:", null],
        [hideout, "(ВСЕМ):", null], [hideout, "ГРУППЕ:", "all"],
        [hideout, "#citadel_chat_placeholder_party", null], [hideout, "ГРУППЕ: нет", null]
    ]) {
        const view = world(flags);
        view.sandbox.$.Localize = key => labels[key] || key;
        view.children.ChatTargetLabel.text = text;
        view.target(target);
        view.step(25);
        assert.equal(view.last().requested, "blocked");
        view.speak();
        view.step(20);
        expectNoDelivery(view);
    }
});

test("diagnostics distinguish local-only HUD from a failed dispatch without logging speech", () => {
    const view = world(lobby);
    view.step(70);
    assert.deepEqual(view.diagnostics, ["[DeadlockVoice] party init timeout.closed", "[DeadlockVoice] local lobby.unknown.closed"]);
    view.hud.classes = new Set(live);
    view.step(25);
    view.onCommand = () => false;
    view.speak("Private phrase");
    view.step(50);
    assert.deepEqual(view.diagnostics, [
        "[DeadlockVoice] party init timeout.closed", "[DeadlockVoice] local lobby.unknown.closed",
        "[DeadlockVoice] team init timeout.closed",
        "[DeadlockVoice] dispatch failed online.teamcmd",
        "[DeadlockVoice] team init timeout.closed"
    ]);
});

test("lobby party: initialize without a chat message, never relabel party as team or all", () => {
    const scenarios = [
        lobby, ["GameStateInit", "HasParty"], ["is_private_lobby"], ["connectedToHideout", "GameStateInProgress"]
    ];
    for (const classes of scenarios) {
        const view = world(classes);
        view.step(4);
        view.target("party");
        view.step(18);
        assert.equal(view.last().report, "lobby.party.closed.ok");
        assert.equal(view.last().requested, "party");
        expectNoDelivery(view);
        view.speak("Hello!");
        view.step(10);
        assert.deepEqual(view.sent, ["Hello!"]);
        assert.deepEqual(view.commands, []);
        assert.deepEqual(view.badges, ["VOICE  /  PARTY"]);
    }
    for (const route of ["team", "all"]) {
        const view = world(lobby, route);
        view.target(route);
        view.step(20);
        assert.equal(view.last().requested, "blocked");
        expectNoDelivery(view);
    }
});

test("hideout marked as hero testing: select party without F7 before the first message", () => {
    const scenarios = [
        [...live, "connectedToHeroTesting", "connectedToHideout"],
        [...live, "connectedToHeroTesting", "InHideout"],
        ["connectedToHeroTesting", "GameStateInProgress"]
    ];
    for (const classes of scenarios) {
        const view = world(classes);
        view.target("party");
        view.step(15);
        const session = view.last().session;
        assert.notEqual(session, "0");
        assert.equal(view.last().report, "lobby.party.closed.ok");
        view.step(18);
        assert.equal(view.last().session, session);
        assert.equal(view.last().requested, "party");
        assert.equal(view.badge.text, "VOICE  /  PARTY");
        expectNoDelivery(view);
        view.speak("Hello!");
        view.step(10);
        assert.deepEqual(view.sent, ["Hello!"]);
        view.route = "all";
        view.step(15);
        assert.equal(view.last().requested, "blocked");
        assert.deepEqual(view.commands, []);
    }
});

test("testing, training, sandbox and tutorial default to TEAM without a match or gameplay HUD", () => {
    for (const flag of practice) {
        const scenarios = [
            [flag], [flag, "GameStateInProgress", "HasParty"], [flag, ...live], [flag, "GameStatePreGame"]
        ];
        for (const classes of scenarios) {
            const view = world(classes);
            removeGameplayHud(view);
            view.step(32);
            assert.notEqual(view.last().session, "0");
            assert.equal(view.last().report, "practice.teamcmd.closed.ok");
            assert.equal(view.last().requested, "team");
            expectNoDelivery(view);
            view.speak();
            view.step(10);
            assert.deepEqual(view.commands, ['cmd say_team "Fall back!"']);
            assert.deepEqual(view.sent, []);
            view.target("team");
            view.step(18);
            assert.equal(view.last().report, "practice.allies.closed.ok");
            assert.deepEqual(view.badges, ["VOICE  /  TEAM"]);
        }
    }
});

test("practice accepts matching native targets and never forces a public command", () => {
    for (const flag of practice) {
        for (const route of ["team", "party", "all"]) {
            const view = world([...live, flag], route);
            view.match = undefined;
            view.target(route);
            view.step(20);
            assert.equal(view.last().requested, route);
            view.speak();
            view.step(10);
            assert.deepEqual(view.sent, ["Fall back!"]);
            assert.deepEqual(view.commands, []);
        }
    }
    const mismatches = [["party", "team"], ["all", "team"], ["all", null]];
    for (const [route, target] of mismatches) {
        const view = world([...live, practice[0]], route);
        view.target(target);
        view.speak();
        view.step(35);
        assert.equal(view.last().requested, "blocked");
        expectNoDelivery(view);
    }
});

test("unlabelled local tools require a native target and never open or rewrite the chat", () => {
    for (const classes of [[], ["GameStateInProgress"], live, ["GameStateInit", "connectedToHeroTraining"]]) {
        const view = world(classes);
        removeGameplayHud(view);
        view.step(30);
        assert.equal(view.last().requested, "blocked");
        assert.equal(view.badge.text, "VOICE  /  OFF");
        view.chat.chat_target = targets.all;
        view.step(25);
        assert.equal(view.chat.chat_target, targets.all);
        assert.equal(view.last().requested, "blocked");
        view.chat.chat_target = targets.team;
        view.step(20);
        assert.equal(view.last().report, "tools.native.closed.ok");
        assert.equal(view.last().requested, "team");
        view.speak();
        view.step(10);
        assert.deepEqual(view.sent, ["Fall back!"]);
        assert.deepEqual(view.commands, []);
    }
});

test("disabled chat, spectator, loading and postgame are local only, even inside practice and hideout", () => {
    const blocked = [
        "TeamSpectator", "isSpectator", "spec_mode", "deathReplayActive", "replay_playback", "ChatDisabled",
        "GameStateWaitForMapToLoad", "inPostGame", "GameStatePostGame", "GameStatePostGamePlayOfTheGame",
        "InEscapeMenu", "SettingsVisible"
    ];
    for (const flag of blocked) {
        const scenarios = [
            [...live, flag], [...live, practice[0], flag], [...live, practice[0], "connectedToHideout", flag]
        ];
        for (const classes of scenarios) {
            const view = world(classes);
            view.target("party");
            view.speak();
            view.step(35);
            assert.equal(view.last().session, "0", flag);
            assert.equal(view.last().requested, "blocked");
            assert.equal(view.badge.text, "VOICE  /  OFF");
            expectNoDelivery(view);
        }
    }
    const disableInput = [
        view => { delete view.children.ChatInput; },
        view => { view.children.ChatInput.enabled = false; },
        view => view.children.ChatInput.classes.add("ChatDisabled")
    ];
    for (const change of disableInput) {
        const view = world([practice[0]]);
        change(view);
        view.target("team");
        view.speak();
        view.step(35);
        assert.equal(view.badge.text, "VOICE  /  OFF");
        assert.equal(view.last().requested, "blocked");
        expectNoDelivery(view);
    }
});

test("practice transitions discard pending messages and recover without typing", () => {
    const view = world(lobby);
    view.target("party");
    view.match = 0;
    view.step(20);
    for (const classes of [...practice.map(flag => [flag]), live, lobby]) {
        const session = view.last().session;
        waitForCommit(view);
        view.hud.classes = new Set(classes);
        const route = classes === lobby ? "party" : "team";
        view.target(route);
        view.step(22);
        assert.notEqual(view.last().session, session);
        assert.equal(view.last().requested, route);
        expectNoDelivery(view);
    }
    assert.deepEqual(view.badges, ["VOICE  /  PARTY", "VOICE  /  TEAM", "VOICE  /  PARTY"]);
});

test("wrong or unavailable lobby target: never submit until PARTY is confirmed", () => {
    for (const channel of ["team", null]) {
        const view = world(lobby);
        view.target(channel);
        view.speak();
        view.step(80);
        assert.equal(view.children.ChatInput.focused, false);
        assert.equal(view.last().requested, "blocked");
        expectNoDelivery(view);
        assert.equal(view.badge.text, channel ? "VOICE  /  PARTY  /  WAIT SWITCH" : "VOICE  /  OFF");
    }
});

test("lobby proof cannot authorize a new input, a new match or another channel", () => {
    const view = world(lobby);
    view.step(5);
    view.focus();
    view.target("party");
    view.step(6);
    view.blur();
    view.target(null);
    view.step(16);
    const session = view.last().session;
    assert.equal(view.last().requested, "party");
    view.rebuild();
    view.step(18);
    assert.equal(view.last().requested, "blocked");

    view.hud.classes = new Set(live);
    view.route = "party";
    view.step(18);
    assert.notEqual(view.last().session, session);
    assert.equal(view.last().requested, "blocked");
    view.route = "team";
    view.target("team");
    view.step(16);
    assert.equal(view.last().requested, "team");
    view.route = "all";
    view.step(36);
    assert.equal(view.last().requested, "all");
    expectNoDelivery(view);
    view.speak();
    view.step(10);
    assert.deepEqual(view.commands, ['say "Fall back!"']);
    assert.deepEqual(view.sent, []);
});

test("do not touch open input, drafts or text typed during initialization", () => {
    const view = world();
    view.focus();
    view.step(20);
    view.blur();
    view.children.ChatInput.text = "draft";
    view.step(15);
    expectNoDelivery(view);
    view.children.ChatInput.text = "";
    view.focus();
    view.step(2);
    view.children.ChatInput.text = "typing";
    view.sandbox.DLTChatInputChanged();
    view.step(16);
    assert.equal(view.children.ChatInput.text, "typing");
    expectNoDelivery(view);
});

test("do not trust label, conflicting classes or a JS property write alone", () => {
    const view = world();
    view.children.ChatTargetLabel.classes.add(targets.team);
    view.step(18);
    assert.equal(view.last().report, "online.teamcmd.closed.ok");
    view.target("all");
    view.step(18);
    assert.match(view.last().report, /\.conflict\./);

    const other = world();
    other.chat.chat_target = targets.all;
    other.step(40);
    assert.equal(other.chat.chat_target, targets.all);
    assert.equal(other.last().report, "online.teamcmd.closed.ok");
});

test("no startup in disabled, loading, spectator, paused or disarmed states", () => {
    const scenarios = [
        ["GameStateInit"], ["GameStateInProgress"], [...live, "TeamSpectator"], [...live, "InEscapeMenu"],
        ["GameStatePreGame", "spec_mode"], [...lobby, "ChatDisabled"], [...lobby, "GameStateWaitForMapToLoad"]
    ];
    for (const classes of scenarios) {
        const view = world(classes, classes.includes("HasParty") ? "party" : "team");
        view.step(22);
        assert.equal(view.last().requested, "blocked");
        expectNoDelivery(view);
    }
    for (const route of ["pause", "off"]) {
        const view = world(live, route);
        view.step(20);
        assert.equal(view.last().requested, "blocked");
        expectNoDelivery(view);
    }
});

test("only final modes are shown across lobby, waiting, live, death, respawn and rebuilt input", () => {
    const view = world(lobby);
    view.target("party");
    view.step(20);
    const lobbySession = view.last().session;
    view.hud.classes = new Set(["GameStateWaitingForPlayersToJoin"]);
    view.step(18);
    assert.notEqual(view.last().session, lobbySession);
    assert.equal(view.last().report, "pregame.teamcmd.closed.ok");

    view.hud.classes = new Set(live);
    view.target("team");
    view.step(20);
    const gameSession = view.last().session;
    view.hud.classes.add("LocalPlayerDead");
    view.step(15);
    view.hud.classes.delete("LocalPlayerDead");
    view.rebuild();
    view.step(15);
    assert.equal(view.last().session, gameSession);
    view.hud.classes = new Set(lobby);
    view.target("party");
    view.step(20);
    assert.deepEqual(view.badges, ["VOICE  /  PARTY", "VOICE  /  TEAM", "VOICE  /  PARTY"]);
    expectNoDelivery(view);
});

test("Street Brawl countdown supports both retained and cleared lobby targets without typing", () => {
    for (const [match, retained] of [undefined, 0, 100].flatMap(id => [[id, false], [id, true]])) {
        const view = world(lobby);
        view.match = match;
        view.target("party");
        view.step(20);
        const lobbySession = view.last().session;
        view.onChatRequest = command => {
            view.target(command === "say_chat" ? "all" : "team");
            view.chat.classes.add("ChatExpanded");
        };
        view.hud.classes = new Set(["HasParty", "gamemode_streetbrawl", "StreetBrawlBuyPhase"]);
        if (!retained) view.target(null);
        view.children.gameplay_hud.visible = false;
        view.step(28);
        const session = view.last().session;
        assert.notEqual(session, lobbySession);
        assert.notEqual(session, "0");
        assert.equal(view.last().report, retained ? "pregame.teamcmd.closed.ok" : "pregame.allies.closed.ok");
        assert.equal(view.last().requested, "team");
        view.speak("First call");
        view.step(30);
        view.route = "all";
        view.step(30);
        assert.equal(view.last().requested, "all");
        view.speak("Hello all");
        view.step(30);
        view.route = "team";
        view.step(30);
        assert.equal(view.last().session, session);
        assert.equal(view.last().requested, "team");
        assert.deepEqual(view.sent, retained ? [] : ["First call", "Hello all"]);
        assert.deepEqual(view.commands, retained ? ['cmd say_team "First call"', 'cmd say "Hello all"'] : []);
        assert.deepEqual(view.badges, ["VOICE  /  PARTY", "VOICE  /  TEAM", "VOICE  /  ALL", "VOICE  /  TEAM"]);
    }
});

test("Street Brawl keeps one game session across buys, intermissions and repeated rounds", () => {
    const view = world([...live, "gamemode_streetbrawl"], "all");
    view.match = undefined;
    view.target("all");
    view.step(25);
    const session = view.last().session;
    for (let round = 1; round <= 3; round++) {
        for (const classes of [
            ["StreetBrawlInterstitial"], ["gamemode_streetbrawl"],
            ["StreetBrawlBuyPhase", "GameStatePreGame", ...live], ["gamemode_streetbrawl", ...live]
        ]) {
            view.hud.classes = new Set(classes);
            view.step(35);
            assert.equal(view.last().session, session, classes.join(" "));
            assert.equal(view.last().requested, "all");
            assert.match(view.last().report, /^(pregame|hud)\.all\.closed\.ok$/);
        }
    }
    assert.deepEqual(view.badges, ["VOICE  /  ALL"]);
    assert.equal(view.chatRequests, 0);
    expectNoDelivery(view);
});

test("round end does not turn a mismatched native target into tools or WAIT SWITCH", () => {
    const view = world(live);
    view.match = undefined;
    view.target("team");
    view.step(20);
    const session = view.last().session;
    view.hud.classes = new Set(["StreetBrawlInterstitial"]);
    view.target("all");
    view.step(60);
    assert.equal(view.last().session, session);
    assert.equal(view.last().report, "pregame.teamcmd.closed.ok");
    view.speak("Next round");
    view.step(15);
    assert.deepEqual(view.commands, ['say_team "Next round"']);
    assert.deepEqual(view.sent, []);
    assert.deepEqual(view.badges, ["VOICE  /  TEAM"]);
});

test("short gaps between round markers block delivery without losing the channel", () => {
    const view = world(["gamemode_streetbrawl", ...live], "all");
    view.match = undefined;
    view.target("all");
    view.step(24);
    const session = view.last().session;
    waitForCommit(view);
    view.hud.classes = new Set(["HasParty"]);
    view.target("party");
    view.step(7);
    assert.equal(view.last().session, session);
    assert.equal(view.last().requested, "blocked");
    view.hud.classes.add("StreetBrawlBuyPhase");
    view.target("all");
    view.step(30);
    assert.equal(view.last().session, session);
    assert.equal(view.last().requested, "all");
    assert.deepEqual(view.badges, ["VOICE  /  ALL"]);
    expectNoDelivery(view);
    view.hud.classes = new Set(["HasParty"]);
    view.route = null;
    view.target("party");
    view.step(40);
    assert.notEqual(view.last().session, session);
    assert.equal(view.last().requested, "party");
});

test("only visible round panels can confirm Street Brawl outside the chat ancestry", () => {
    for (const id of ["TopBar", "gameplay_hud"]) {
        const view = world(["HasParty"]);
        view.target("party");
        const panel = view.children[id];
        panel.classes.add("gamemode_streetbrawl");
        panel.visible = false;
        view.step(25);
        assert.equal(view.last().requested, "party");
        panel.visible = true;
        view.onChatRequest = () => view.target("team");
        view.step(35);
        assert.equal(view.last().requested, "team");
        view.hud.classes.add("connectedToHideout");
        view.target("party");
        view.step(22);
        assert.equal(view.last().requested, "party");
        expectNoDelivery(view);
    }
});

test("the countdown can own the buy phase when chat is a sibling", () => {
    const view = world(["HasParty"]);
    view.match = undefined;
    view.target("party");
    const countdown = {
        paneltype: "CitadelPregameCountdown",
        visible: false,
        BHasClass: name => name === "StreetBrawlBuyPhase"
    };
    view.children.GameCountdown = { BHasClass: countdown.BHasClass, GetParent: () => countdown };
    view.step(24);
    assert.equal(view.last().requested, "party");
    view.children.GameCountdown.BHasClass = () => false;
    countdown.visible = true;
    view.step(35);
    assert.equal(view.last().report, "pregame.teamcmd.closed.ok");
    assert.equal(view.last().requested, "team");
    expectNoDelivery(view);
});

test("stale round markers never unlock game channels in the hideout or during spectating", () => {
    for (const classes of [lobby, ["connectedToHideout", ...live], ["InHideout", "connectedToHeroTesting"]]) {
        const view = world([...classes, "gamemode_streetbrawl", "StreetBrawlBuyPhase"]);
        view.target("party");
        view.step(25);
        assert.equal(view.last().report, "lobby.party.closed.ok");
        view.route = "all";
        view.speak();
        view.step(30);
        assert.equal(view.last().requested, "blocked");
        expectNoDelivery(view);
    }
    for (const flag of ["TeamSpectator", "spec_mode", "deathReplayActive", "replay_playback", "GameStateWaitForMapToLoad", "GameStatePostGame", "InEscapeMenu", "ChatDisabled"]) {
        const view = world([flag, "gamemode_streetbrawl", "StreetBrawlInterstitial"], "all");
        view.target("all");
        view.speak();
        view.step(30);
        assert.equal(view.last().session, "0", flag);
        assert.equal(view.chatRequests, 0);
        expectNoDelivery(view);
    }
});

test("revision changes do not flash WAIT, while pause, off and actual connection loss stay visible", () => {
    const view = world();
    view.target("team");
    view.step(18);
    view.revision = "b".repeat(32);
    view.step(18);
    view.route = "all";
    view.revision = "c".repeat(32);
    view.step(36);
    view.route = "pause";
    view.step(7);
    view.route = "off";
    view.step(7);
    view.route = "team";
    view.step(18);
    view.online = false;
    view.step(28);
    assert.deepEqual(view.badges, [
        "VOICE  /  TEAM", "VOICE  /  ALL", "MIC  /  PAUSED", "VOICE  /  OFF", "VOICE  /  TEAM", "VOICE  /  OFFLINE"
    ]);
    view.online = true;
    view.step(48);
    assert.equal(view.badge.text, "VOICE  /  TEAM");
    expectNoDelivery(view);
});

test("short input interruptions block immediately but only sustained input shows WAIT", () => {
    const view = world();
    view.target("team");
    view.step(20);
    view.focus();
    view.step();
    assert.equal(view.last().requested, "blocked");
    view.blur();
    view.step(18);
    assert.deepEqual(view.badges, ["VOICE  /  TEAM"]);
    view.children.ChatInput.text = "draft";
    view.step(20);
    assert.equal(view.badge.text, "VOICE  /  TEAM  /  WAIT INPUT");
    assert.equal(view.children.ChatInput.text, "draft");
    expectNoDelivery(view);
});

test("changing reasons cannot leave a stale ready badge on screen", () => {
    const view = world(lobby);
    view.target("party");
    view.step(20);
    for (let cycle = 0; cycle < 6; cycle++) {
        view.target(null);
        view.step(5);
        view.target("team");
        view.step(5);
    }
    assert.deepEqual(view.badges, ["VOICE  /  PARTY", "VOICE  /  WAIT"]);
    assert.equal(view.last().requested, "blocked");
    view.target("party");
    view.step(20);
    assert.equal(view.badge.text, "VOICE  /  PARTY");
});

test("never deliver a pending commit after a session, input, target or focus change", () => {
    const changes = [
        view => view.match++,
        view => view.rebuild(),
        view => view.target("team"),
        view => view.target("all"),
        view => view.target("party"),
        view => view.focus(),
        view => { view.focus(); view.blur(); },
        view => { view.hud.classes = new Set(lobby); view.target("party"); },
        view => { view.children.ChatInput.text = "draft"; }
    ];
    for (const change of changes) {
        const view = world();
        view.step(20);
        waitForCommit(view);
        change(view);
        view.step(20);
        expectNoDelivery(view);
    }
});

test("no text command for conflicting targets, unavailable dispatch, or unexpected command characters", () => {
    for (const route of ["team", "all"]) {
        const conflict = world(live, route);
        conflict.target("party");
        conflict.chat.classes.add(targets.team);
        conflict.step(18);
        conflict.speak();
        conflict.step(18);
        assert.equal(conflict.last().requested, "blocked");
        expectNoDelivery(conflict);

        const missing = world(live, route);
        delete missing.sandbox.$.DispatchEvent;
        missing.step(24);
        assert.equal(missing.last().requested, "blocked");

        const view = world(live, route);
        view.step(20);
        for (const text of [
            "hello; say test", 'hello"', "hello\nquit", "hello\\", "hello\r", "a".repeat(81), "123",
            "Привет;quit", 'Привет"', "Привет|send", "Привет💬", "я".repeat(81)
        ]) {
            view.speak(text);
            view.step(30);
        }
        expectNoDelivery(view);
    }
});

test("silent party selection needs confirmation from the engine, never an assignment alone", () => {
    const view = world(lobby);
    view.chat.chat_target = targets.team;
    view.step(20);
    assert.equal(view.chat.chat_target, targets.party);
    assert.equal(view.last().requested, "blocked");
    view.target("party");
    view.step(20);
    assert.equal(view.last().requested, "party");
    view.speak();
    view.step(10);
    assert.deepEqual(view.sent, ["Fall back!"]);
    assert.deepEqual(view.commands, []);
});

test("death camera retains only an established participant in the same match", () => {
    for (const camera of ["spec_mode", "deathReplayActive", "replay_death"]) {
        const view = world();
        view.step(20);
        const session = view.last().session;
        view.hud.classes.add("LocalPlayerDead");
        view.hud.classes.add(camera);
        delete view.children.TopBar;
        view.step(20);
        assert.equal(view.last().session, session);
        assert.equal(view.last().report, "dead.teamcmd.closed.ok");
        assert.equal(view.last().requested, "team");
        view.match++;
        view.step(20);
        assert.equal(view.last().requested, "blocked");
        assert.equal(view.last().session, "0");
        expectNoDelivery(view);
    }
});

test("an unconsumed or rejected ALL submit switches only subsequent speech to say", () => {
    for (const result of [true, false, undefined]) {
        const view = world(live, "all");
        view.target("all");
        view.onSubmit = input => {
            if (result === false) input.text = "";
            return result;
        };
        view.step(24);
        view.speak("First");
        view.step(40);
        assert.deepEqual(view.sent, ["First"]);
        assert.deepEqual(view.commands, []);
        assert.equal(view.children.ChatInput.text, "");
        view.speak("Ещё один");
        view.step(40);
        assert.deepEqual(view.commands, ['say "Ещё один"']);
        assert.deepEqual(view.sent, ["First"]);
        assert.equal(view.chatRequests, 0);
        assert.deepEqual(view.blurRequests, []);
        assert.deepEqual(view.badges, ["VOICE  /  ALL"]);
        assert.equal(view.diagnostics.at(-1), "[DeadlockVoice] dispatch online.all.command");
        assert.ok(view.diagnostics.every(line => !/First|Ещё один/.test(line)));
        view.revision = "b".repeat(32);
        view.step(32);
        view.speak("New selection");
        view.step(32);
        assert.deepEqual(view.sent, ["First", "New selection"]);
        assert.deepEqual(view.commands, ['say "Ещё один"']);
    }
});

test("ALL uses chat row changes rather than input clearing when the message panel is available", () => {
    for (const panel of ["ChatMessages", "ChatLinesPanel"]) {
        const view = world(live, "all");
        view.target("all");
        let lastRow = null;
        view.children[panel] = {
            GetChildCount() { return lastRow ? 1 : 0; },
            GetChild(index) { assert.equal(index, 0); return lastRow; }
        };
        view.onSubmit = input => {
            if (input.text === "Lost") input.text = "";
            else lastRow = { get text() { throw new Error("Chat content is private"); } };
            return true;
        };
        view.step(24);
        for (const phrase of ["First", "Second", "Lost", "Next"]) {
            view.speak(phrase);
            view.step(40);
        }
        assert.deepEqual(view.sent, ["First", "Second", "Lost"]);
        assert.deepEqual(view.commands, ['say "Next"']);
        assert.equal(view.chatRequests, 0);
        assert.deepEqual(view.badges, ["VOICE  /  ALL"]);
    }
});

test("a silent say command cannot pin ALL to an inactive transport", () => {
    const view = world([...live, "LocalPlayerDead"], "all");
    view.target("all");
    const rows = [];
    view.children.ChatMessages = { GetChildCount: () => rows.length, GetChild: index => rows[index] };
    view.onSubmit = () => { rows.push({}); };
    view.step(24);
    for (const phrase of ["First", "Second", "Third"]) {
        view.speak(phrase);
        view.step(40);
    }
    assert.deepEqual(view.commands, ['say "First"']);
    assert.deepEqual(view.sent, ["Second", "Third"]);
    assert.deepEqual(view.badges, ["VOICE  /  ALL"]);
});

test("ALL recovers when the visible recipient survives but the field stops accepting writes", () => {
    const view = world(live, "all");
    view.target("all");
    view.onSubmit = input => { input.text = ""; };
    view.step(24);
    for (const phrase of ["First", "Second"]) {
        view.speak(phrase);
        view.step(40);
    }
    assert.deepEqual(view.sent, ["First", "Second"]);
    Object.defineProperty(view.children.ChatInput, "text", { get() { return ""; }, set() {} });
    view.speak("Stale");
    view.step(40);
    assert.deepEqual(view.commands, []);
    view.speak("Fresh");
    view.step(40);
    assert.deepEqual(view.commands, ['say "Fresh"']);
    assert.deepEqual(view.sent, ["First", "Second"]);
    assert.equal(view.chatRequests, 0);
});

test("a live ALL recovery never follows the player into training or local tools", () => {
    for (const flags of [[practice[2]], []]) {
        const view = world(live, "all");
        view.target("all");
        view.step(24);
        view.speak("Match");
        view.step(40);
        view.hud.classes = new Set(flags);
        removeGameplayHud(view);
        view.step(24);
        for (const phrase of ["Training", "Again"]) {
            view.speak(phrase);
            view.step(40);
        }
        assert.deepEqual(view.sent, ["Match", "Training", "Again"]);
        assert.deepEqual(view.commands, []);
    }
});

test("live ALL survives death, respawn and rebuilt input without writing to a stale field", () => {
    const view = world(live, "all");
    view.target("all");
    view.step(24);
    const writes = [];
    for (const [change, phrase] of [
        [() => view.hud.classes.add("LocalPlayerDead"), "Still here"],
        [() => view.hud.classes.delete("LocalPlayerDead"), "Вернулся"],
        [() => view.rebuild(), "Good game"]
    ]) {
        change();
        Object.defineProperty(view.children.ChatInput, "text", {
            configurable: true,
            get() { return ""; },
            set(value) { writes.push(value); }
        });
        view.step(32);
        assert.equal(view.last().requested, "all");
        view.speak(phrase);
        view.step(32);
    }
    assert.deepEqual(view.commands, ['say "Still here"', 'say "Вернулся"', 'say "Good game"']);
    assert.deepEqual(view.sent, []);
    assert.deepEqual(writes, []);
    assert.deepEqual(view.badges, ["VOICE  /  ALL"]);
    assert.equal(view.chatRequests, 0);
    assert.deepEqual(view.blurRequests, []);
    assert.ok(view.diagnostics.every(line => !/Good game|Still here|Вернулся/.test(line)));
});

test("an obsolete expansion on a hidden empty ALL input does not block the death camera", () => {
    const view = world(live, "all");
    view.target("all");
    view.step(24);
    view.hud.classes.add("LocalPlayerDead");
    view.hud.classes.add("deathReplayActive");
    view.chat.classes.add("ChatExpanded");
    view.children.ChatInput.visible = false;
    view.step(36);
    assert.equal(view.last().requested, "all");
    view.speak("Good game");
    view.step(50);
    assert.deepEqual(view.commands, ['say "Good game"']);
    assert.deepEqual(view.sent, []);
    assert.deepEqual(view.blurRequests, []);
    assert.equal(view.chatRequests, 0);
    assert.deepEqual(view.badges, ["VOICE  /  ALL"]);
});

test("ALL cancels a commit when an expanded input is visible, focused, unsafe or unconfirmed", () => {
    for (const change of [
        view => { view.children.ChatInput.visible = true; },
        view => { delete view.children.ChatInput.visible; },
        view => view.focus(),
        view => { delete view.children.ChatInput.BHasKeyFocus; },
        view => { view.children.ChatInput.text = "draft"; },
        view => { view.children.ChatInput.enabled = false; },
        view => view.target(null),
        view => view.target("party"),
        view => { view.chat.chat_target = targets.team; },
        view => view.hud.classes.add("InEscapeMenu")
    ]) {
        const view = world([...live, "LocalPlayerDead"], "all");
        view.target("all");
        view.step(24);
        waitForCommit(view);
        view.chat.classes.add("ChatExpanded");
        view.children.ChatInput.visible = false;
        change(view);
        const draft = view.children.ChatInput.text;
        view.step(48);
        assert.equal(view.last().requested, "blocked");
        assert.equal(view.children.ChatInput.text, draft);
        assert.deepEqual(view.blurRequests, []);
        assert.equal(view.chatRequests, 0);
        expectNoDelivery(view);
    }
});

test("a rejected live ALL command uses confirmed native chat only for subsequent speech", () => {
    const view = world([...live, "LocalPlayerDead"], "all");
    view.target("all");
    view.onCommand = () => false;
    view.step(24);
    view.speak("Rejected");
    view.step(45);
    assert.deepEqual(view.commands, ['say "Rejected"']);
    assert.deepEqual(view.sent, []);
    view.speak("Next");
    view.step(40);
    assert.deepEqual(view.sent, ["Next"]);
    assert.deepEqual(view.commands, ['say "Rejected"']);
    assert.equal(view.chatRequests, 0);
    view.route = "team";
    view.target("team");
    view.step(32);
    view.speak("Private");
    view.step(32);
    assert.deepEqual(view.sent, ["Next", "Private"]);
    assert.deepEqual(view.commands, ['say "Rejected"']);
});

test("invalid commits never send and do not break subsequent delivery", () => {
    const corruptions = {
        1: "wrong-nonce",
        2: "0",
        3: "unknown",
        4: "invalid-revision",
        5: "unknown",
        6: "b".repeat(32),
        7: "1000000000000",
        8: "%xx"
    };
    for (const [index, value] of Object.entries(corruptions)) {
        const view = world();
        view.step(20);
        waitForCommit(view);
        const bridge = view.children.DltBridge;
        const fields = bridge.title.split("|");
        fields[index] = value;
        bridge.title = fields.join("|");
        view.step(40);
        expectNoDelivery(view);
        view.speak("Retreat!");
        view.step(12);
        assert.deepEqual(view.commands, ['say_team "Retreat!"']);
    }
});

test("a changed recipient during native submission cancels the send and clears only our text", () => {
    for (const draft of ["", "player draft"]) {
        const view = world();
        view.target("team");
        view.step(20);
        waitForCommit(view);
        let text = "";
        Object.defineProperty(view.children.ChatInput, "text", {
            get() { return text; },
            set(value) {
                text = draft || value;
                view.target("all");
            }
        });
        view.step(12);
        expectNoDelivery(view);
        assert.equal(text, draft);
    }
});

test("throttle consecutive deliveries even when the transport changes", () => {
    const view = world();
    view.step(20);
    view.speak();
    view.step(10);
    assert.deepEqual(view.commands, ['say_team "Fall back!"']);
    view.target("team");
    view.step(10);
    view.speak("Too soon");
    view.step(20);
    assert.deepEqual(view.sent, []);
    view.speak("Ready");
    view.step(10);
    assert.deepEqual(view.sent, ["Ready"]);
});

test("cold lobby initializes PARTY without focus, a typed message or an empty submit", () => {
    for (const flags of [lobby, ["connectedToHideout", "GameStateInProgress", "connectedToHeroTesting"]]) {
        const view = world(flags);
        view.onChatRequest = () => {
            view.chat.classes.add("ChatExpanded");
            view.target("party");
        };
        view.step(50);
        assert.equal(view.chatRequests, 1);
        assert.deepEqual(view.blurRequests, ["ChatInput"]);
        assert.equal(view.children.ChatInput.acceptsFocus, true);
        assert.equal(view.children.ChatInput.focused, false);
        assert.equal(view.chat.classes.has("ChatExpanded"), false);
        assert.equal(view.chat.style.opacity, "0.9");
        assert.equal(view.last().report, "lobby.party.closed.ok");
        assert.deepEqual(view.badges, ["VOICE  /  PARTY"]);
        expectNoDelivery(view);
        view.speak("First phrase!");
        view.step(15);
        assert.deepEqual(view.sent, ["First phrase!"]);
        assert.deepEqual(view.commands, []);
    }
});

test("a delayed lobby update closes via the chat panel if input blur is ignored", () => {
    const view = world(lobby);
    view.onBlurRequest = panel => {
        if (panel === view.chat) view.blur();
    };
    view.step(11);
    assert.equal(view.chatRequests, 1);
    view.chat.classes.add("ChatExpanded");
    view.target("party");
    view.step(30);
    assert.deepEqual(view.blurRequests, ["ChatInput", "Chat"]);
    assert.equal(view.last().requested, "party");
    assert.equal(view.children.ChatInput.acceptsFocus, true);
    expectNoDelivery(view);
});

test("an unconfirmed or wrong lobby target never authorizes a send or an activation loop", () => {
    for (const target of [null, "all", "team"]) {
        const view = world(lobby);
        view.onChatRequest = () => {
            view.chat.classes.add("ChatExpanded");
            view.target(target);
        };
        view.speak();
        view.step(60);
        view.route = "off";
        view.step(12);
        view.route = "party";
        view.step(60);
        assert.equal(view.chatRequests, 1);
        assert.equal(view.last().requested, "blocked");
        assert.equal(view.children.ChatInput.acceptsFocus, true);
        assert.equal(view.chat.style.opacity, "0.9");
        expectNoDelivery(view);
    }
});

test("lobby initialization releases its guard on timeout, exceptions, user input and HUD changes", () => {
    for (const interrupt of [
        () => {}, () => { throw new Error("unsupported"); },
        view => view.focus(), view => { view.children.ChatInput.text = "draft"; },
        view => { view.hud.classes = new Set(live); }, view => view.rebuild()
    ]) {
        const view = world(lobby);
        const originalInput = view.children.ChatInput;
        view.onChatRequest = () => { if (view.chatRequests === 1) interrupt(view); };
        view.step(40);
        const changedContext = view.last().session !== view.reports[0].session || !originalInput.valid;
        assert.equal(view.chatRequests, changedContext ? 2 : 1);
        assert.equal(view.children.ChatInput.acceptsFocus, true);
        assert.equal(view.chat.style.opacity, "0.9");
        assert.deepEqual(view.blurRequests, []);
        expectNoDelivery(view);
    }
});

test("no activation without a working focus guard or for PARTY without group or chat evidence", () => {
    for (const change of [
        view => { delete view.children.ChatInput.BAcceptsFocus; },
        view => { view.children.ChatInput.SetAcceptsFocus = () => {}; },
        view => { view.children.ChatInput.acceptsFocus = false; }
    ]) {
        const view = world(lobby);
        change(view);
        view.step(35);
        assert.equal(view.chatRequests, 0);
        assert.equal(view.last().requested, "blocked");
    }
    for (const flags of [live, ["GameStatePreGame"], ...practice.map(flag => [flag])]) {
        const view = world(flags, "party");
        view.step(30);
        assert.equal(view.chatRequests, 0);
    }
});

test("first native TEAM and ALL sends and return to PARTY with a stale game recipient", () => {
    for (const initial of ["team", "all"]) {
        const view = world(lobby);
        const requests = [];
        view.onChatRequest = command => {
            requests.push(command);
            view.chat.classes.add("ChatExpanded");
            view.target(command === "say_chat" ? "all" : view.hud.classes.has("InDashboard") ? "party" : "team");
            return false;
        };
        view.step(35);
        view.hud.classes = new Set(["GameStatePreGameWait"]);
        view.step(35);
        view.speak("Team first");
        view.step(35);
        view.hud.classes = new Set(live);
        view.route = "all";
        view.step(35);
        view.speak("All first");
        view.step(35);
        view.target(initial);
        view.route = null;
        view.hud.classes = new Set(lobby);
        view.step(35);
        assert.equal(view.last().report, "lobby.party.closed.ok");
        view.speak("Back home");
        view.step(35);
        assert.deepEqual(requests, ["say_chat_team", "say_chat_team", "say_chat", "say_chat_team"]);
        assert.deepEqual(view.sent, ["Team first", "All first", "Back home"]);
        assert.deepEqual(view.commands, []);
        assert.deepEqual(view.badges, ["VOICE  /  PARTY", "VOICE  /  TEAM", "VOICE  /  ALL", "VOICE  /  PARTY"]);
        assert.equal(view.children.ChatInput.acceptsFocus, true);
        assert.equal(view.chat.style.opacity, "0.9");
    }
});

test("a failed countdown request cannot suppress native TEAM or ALL when play begins", () => {
    for (const mode of ["team", "all"]) {
        for (const match of [undefined, 100]) {
            const view = world(["GameStatePreGame"], mode);
            view.match = match;
            view.target("party");
            view.onCommand = () => false;
            view.onChatRequest = command => {
                if (!view.hud.classes.has("GameStateInProgress")) return false;
                view.target(command === "say_chat_team" ? "team" : "all");
                view.chat.classes.add("ChatExpanded");
            };
            view.step(40);
            const session = view.last().session;
            view.hud.classes = new Set(live);
            view.step(32);
            assert.equal(view.last().session, session);
            assert.equal(view.last().report, `${match ? "online" : "hud"}.${mode === "team" ? "allies" : "all"}.closed.ok`);
            view.speak("On my way");
            view.step(20);
            assert.deepEqual(view.sent, ["On my way"]);
            assert.deepEqual(view.commands, []);
            assert.deepEqual(view.badges, ["VOICE  /  " + mode.toUpperCase()]);
        }
    }
});

test("a slow game chat can become available during the countdown without typing", () => {
    for (const mode of ["team", "all"]) {
        const view = world(["GameStatePreGameWait"], mode);
        view.match = undefined;
        view.onCommand = () => false;
        view.onChatRequest = command => {
            if (view.chatRequests === 1) return false;
            view.target(command === "say_chat_team" ? "team" : "all");
            view.chat.classes.add("ChatExpanded");
        };
        view.step(100);
        assert.equal(view.chatRequests, 2);
        view.speak("First call");
        view.step(20);
        assert.deepEqual(view.sent, ["First call"]);
        assert.deepEqual(view.commands, []);
        assert.deepEqual(view.badges, ["VOICE  /  " + mode.toUpperCase()]);
    }
});

test("returning to the hideout never overwrites a matching CSS and native game target", () => {
    for (const mode of ["team", "all"]) {
        const view = world(live, mode);
        view.target(mode);
        view.chat.chat_target = targets[mode];
        view.step(35);
        view.hud.classes = new Set(["connectedToHideout", "connectedToHeroTesting", ...live]);
        view.route = null;
        const before = [];
        view.onChatRequest = command => {
            before.push([command, view.chat.chat_target]);
            view.chat.classes.add("ChatExpanded");
            if (view.chatRequests === 1) return false;
            view.target("party");
            view.chat.chat_target = targets.party;
        };
        view.step(100);
        assert.deepEqual(before, [["say_chat_team", targets[mode]], ["say_chat_team", targets[mode]]]);
        assert.equal(view.last().report, "lobby.party.closed.ok");
        assert.ok(!view.reports.some(report => report.report.includes("conflict")));
        view.speak("Ready");
        view.step(18);
        assert.deepEqual(view.sent, ["Ready"]);
        assert.deepEqual(view.commands, []);
    }
});

test("temporary focus restrictions do not consume the first channel request", () => {
    const view = world(live);
    view.children.ChatInput.acceptsFocus = false;
    view.onChatRequest = () => { view.target("team"); };
    view.step(50);
    assert.equal(view.chatRequests, 0);
    view.children.ChatInput.acceptsFocus = true;
    view.step(36);
    assert.equal(view.chatRequests, 1);
    assert.equal(view.last().report, "online.allies.closed.ok");
});

test("after manual chat switches, restore only the selected channel once the player is done", () => {
    for (const mode of ["team", "all"]) {
        const view = world(live, mode);
        view.onChatRequest = () => { view.target(mode); };
        view.step(35);
        view.focus();
        view.target("party");
        view.step(30);
        assert.equal(view.chatRequests, 1);
        view.blur();
        view.step(40);
        view.speak("Back again");
        view.step(20);
        assert.equal(view.chatRequests, 2);
        assert.deepEqual(view.sent, ["Back again"]);
        assert.deepEqual(view.commands, []);
    }
});

test("unanswered activation is bounded and never retries over a draft", () => {
    for (const mode of ["team", "all"]) {
        const view = world(live, mode);
        view.step(25);
        assert.equal(view.chatRequests, 1);
        view.children.ChatInput.text = "draft";
        view.step(100);
        assert.equal(view.chatRequests, 1);
        assert.equal(view.children.ChatInput.text, "draft");
        view.children.ChatInput.text = "";
        view.step(350);
        assert.equal(view.chatRequests, 2);
        expectNoDelivery(view);
    }
});

test("an expansion that ignores immediate blur closes after settling, without sending text", () => {
    for (const mode of ["team", "all", "party"]) {
        const view = world(mode === "party" ? lobby : live, mode);
        view.onChatRequest = () => {
            view.target(mode);
            view.chat.classes.add("ChatExpanded");
        };
        view.onBlurRequest = () => {
            if (view.blurRequests.length === 3) view.blur();
        };
        view.step(40);
        assert.deepEqual(view.blurRequests, ["ChatInput", "Chat", "ChatInput"]);
        assert.equal(view.chat.classes.has("ChatExpanded"), false);
        assert.equal(view.chat.style.opacity, "0.9");
        assert.equal(view.children.ChatInput.acceptsFocus, true);
        assert.equal(view.last().requested, mode);
        expectNoDelivery(view);
    }
});

test("a delayed blur is cancelled if the player takes over input", () => {
    const view = world(live);
    view.onChatRequest = () => { view.chat.classes.add("ChatExpanded"); };
    view.onBlurRequest = () => {
        if (view.blurRequests.length === 2) view.children.ChatInput.text = "draft";
    };
    view.step(80);
    assert.deepEqual(view.blurRequests, ["ChatInput", "Chat"]);
    assert.equal(view.children.ChatInput.text, "draft");
    assert.equal(view.chat.classes.has("ChatExpanded"), true);
    assert.equal(view.last().requested, "blocked");
    expectNoDelivery(view);
});

test("cold game channels initialize without a manual send, including practice", () => {
    for (const flags of [live, ...practice.map(flag => [flag])]) {
        for (const mode of ["team", "all"]) {
            const view = world(flags, mode);
            view.onChatRequest = command => {
                view.target(command === "say_chat" ? "all" : "team");
                view.chat.classes.add("ChatExpanded");
            };
            view.step(35);
            assert.equal(view.last().requested, mode);
            view.speak();
            view.step(35);
            assert.equal(view.chatRequests, 1);
            assert.deepEqual(view.sent, ["Fall back!"]);
            assert.deepEqual(view.commands, []);
        }
    }
});

test("cold lobby stays closed and sends the first phrase once the game confirms PARTY", () => {
    for (const flags of [lobby, ["connectedToHideout", "GameStateInProgress", "connectedToHeroTesting"]]) {
        const view = world(flags);
        view.step(120);
        assert.equal(view.last().requested, "blocked");
        assert.equal(view.badge.text, "VOICE  /  OFF");
        assert.equal(view.children.ChatInput.focused, false);
        assert.equal(view.children.ChatInput.text, "");
        view.target("party");
        view.step(30);
        assert.equal(view.last().requested, "party");
        assert.deepEqual(view.badges, ["VOICE  /  OFF", "VOICE  /  PARTY"]);
        expectNoDelivery(view);
        view.speak("First phrase!");
        view.step(10);
        assert.deepEqual(view.sent, ["First phrase!"]);
        assert.deepEqual(view.commands, []);
    }
});

test("idle chat never takes focus across reconnects, HUD rebuilds and mode changes", () => {
    const view = world(lobby);
    for (const flags of [lobby, ...practice.map(flag => [flag]), ["GameStatePreGameWait"], live, lobby]) {
        view.hud.classes = new Set(flags);
        view.step(90);
        view.rebuild();
        view.step(90);
        view.online = false;
        view.step(30);
        view.online = true;
        view.step(90);
        view.revision = view.revision === "a".repeat(32) ? "b".repeat(32) : "a".repeat(32);
        view.step(90);
        assert.equal(view.children.ChatInput.focused, false);
        assert.equal(view.children.ChatInput.text, "");
        assert.equal(view.last().requested, flags === lobby ? "blocked" : "team");
        expectNoDelivery(view);
    }
});

test("the player's own chat stays open even when a recipient appears", () => {
    for (const flags of [lobby, ["connectedToNewPlayerSandbox"], live]) {
        const view = world(flags);
        view.step(20);
        view.focus();
        view.target(flags === lobby ? "party" : "team");
        view.step(40);
        assert.equal(view.children.ChatInput.focused, true);
        view.children.ChatInput.text = "draft";
        view.sandbox.DLTChatInputChanged();
        view.speak();
        view.step(40);
        assert.equal(view.last().requested, "blocked");
        assert.equal(view.children.ChatInput.text, "draft");
        assert.equal(view.children.ChatInput.focused, true);
        expectNoDelivery(view);
    }
});

test("no automatic lobby activation with a draft, disabled input, valid recipient, pause or focus", () => {
    for (const change of [
        v => v.focus(), v => v.target("party"),
        v => { v.children.ChatInput.text = "draft"; }, v => { v.children.ChatInput.enabled = false; },
        v => { v.route = "pause"; }, v => { v.route = "off"; }, v => { v.online = false; }
    ]) {
        const view = world(lobby);
        change(view);
        view.step(80);
        assert.equal(view.chatRequests, 0);
        expectNoDelivery(view);
    }
});

test("stale lobby recipients do not block TEAM in sandbox or countdown, or explicit ALL in game", () => {
    for (const [flags, route, command] of [
        ...practice.map(flag => [[flag, ...live], "team", "cmd say_team"]),
        [["connectedToNewPlayerSandbox"], "team", "cmd say_team"],
        [["GameStatePreGame"], "team", "say_team"], [["GameStatePreGameWait"], "team", "say_team"],
        [live, "team", "say_team"], [live, "all", "say"]
    ]) {
        for (const old of ["css", "native", "label"]) {
            const view = world(lobby);
            view.target("party");
            view.step(20);
            view.hud.classes = new Set(flags);
            view.route = route;
            if (old !== "css") view.target(null);
            if (old === "native") view.chat.chat_target = targets.party;
            if (old === "label") view.children.ChatTargetLabel.classes.add(targets.party);
            view.step(32);
            assert.equal(view.last().requested, route);
            assert.equal(view.badge.text, "VOICE  /  " + route.toUpperCase());
            view.speak();
            view.step(12);
            assert.deepEqual(view.commands, [command + ' "Fall back!"']);
            assert.deepEqual(view.sent, []);
        }
    }
});

test("rejected commands recover without focusing chat or replaying the rejected phrase", () => {
    for (const [mode, flags, command] of [
        ["team", live, "say_team"], ["team", ["connectedToNewPlayerSandbox"], "cmd say_team"],
        ["team", ["GameStatePreGame"], "say_team"], ["all", live, "say"]
    ]) {
        const view = world(flags, mode);
        view.onCommand = () => false;
        view.step(24);
        view.speak("Rejected");
        view.step(80);
        assert.deepEqual(view.commands, [command + ' "Rejected"']);
        assert.equal(view.last().requested, mode);
        assert.equal(view.badge.text, "VOICE  /  " + mode.toUpperCase() + "  /  NO ACK");
        assert.equal(view.children.ChatInput.focused, false);
        view.target(mode);
        view.step(20);
        assert.deepEqual(view.sent, []);
        assert.equal(view.last().requested, mode);
        assert.equal(view.badge.text, "VOICE  /  " + mode.toUpperCase());
        view.speak("Next");
        view.step(16);
        assert.deepEqual(view.sent, ["Next"]);
    }
});

test("on a rejected sandbox command a silent retarget still requires engine confirmation", () => {
    const view = world(["connectedToNewPlayerSandbox"]);
    view.chat.chat_target = targets.party;
    view.onCommand = () => false;
    view.step(20);
    view.speak("Rejected");
    view.step(80);
    assert.deepEqual(view.commands, ['cmd say_team "Rejected"']);
    assert.equal(view.chat.chat_target, targets.team);
    assert.equal(view.last().requested, "team");
    assert.equal(view.last().report, "practice.teamcmd.closed.ok");
    assert.equal(view.badge.text, "VOICE  /  TEAM  /  NO ACK");
    view.speak("Second");
    view.step(40);
    assert.deepEqual(view.commands, ['cmd say_team "Rejected"', 'cmd say_team "Second"']);
    view.target("team");
    view.step(20);
    assert.equal(view.last().requested, "team");
    assert.deepEqual(view.badges, ["VOICE  /  TEAM", "VOICE  /  TEAM  /  NO ACK", "VOICE  /  TEAM"]);
    assert.deepEqual(view.sent, []);
    view.speak("Next");
    view.step(12);
    assert.deepEqual(view.sent, ["Next"]);
});
