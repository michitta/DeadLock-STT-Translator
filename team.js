// SPDX-License-Identifier: GPL-3.0-only
// Deadlock Voice: 2026-12-25. Modified Panorama integration; see NOTICE.
var DLTChatInputChanged = function () {};
var DLTChatInputFocused = function () {};
var DLTOpenSettings = function () {};

(function () {
    "use strict";

    var BRIDGE_URL = "https://localhost:17869/v3/XXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXX/";
    var MAX_PANEL_DEPTH = 32;
    var TICK_SECONDS = 0.04;
    var POLL_MS = 150;
    var IDLE_POLL_MS = 450;
    var RETRY_PANEL_MS = 1500;
    var REQUEST_TIMEOUT_MS = 700;
    var MAX_REPLY_AGE_MS = 650;
    var ACK_FRESH_MS = 800;
    var READY_DELAY_MS = 250;
    var CHAT_INIT_MS = 320;
    var BLUR_RETRY_MS = 120;
    var CHAT_RETRY_MS = 1100;
    var SWITCH_DELAY_MS = 350;
    var MAX_SWITCH_ATTEMPTS = 2;
    var COMMIT_WINDOW_MS = 300;
    var SEND_INTERVAL_MS = 1000;
    var WAIT_DELAY_MS = 500;
    var ROUND_GAP_MS = 400;
    var BADGE_GRACE_MS = 900;
    var OFF_BADGE = "VOICE  /  OFF";
    var CHANNEL_COLORS = { team: "#82eee2", all: "#ffab5c", party: "#d2afff" };
    var TOKEN_PATTERN = /^[a-f0-9]{32}$/;
    var MESSAGE_PATTERN = /^[A-Za-zА-Яа-яЁё0-9][A-Za-zА-Яа-яЁё0-9 .,!?'-]{0,79}$/;
    var LETTER_PATTERN = /[A-Za-zА-Яа-яЁё]/;
    var TARGETS = {
        team: "ChatTarget_GameAllies",
        all: "ChatTarget_GameAll",
        party: "ChatTarget_Party"
    };
    var BLOCKING_CLASSES = [
        "TeamSpectator", "isSpectator", "replay_playback", "inPostGame", "GameStatePostGame",
        "GameStatePostGamePlayOfTheGame", "GameStateWaitForMapToLoad", "ChatDisabled", "SettingsVisible"
    ];
    var TRAINING_CLASSES = [
        "connectedToHeroTesting", "connectedToHeroTraining", "connectedToNewPlayerSandbox", "connectedToTutorial"
    ];
    var PARTY_CLASSES = ["in_party", "InParty", "IsInParty", "HasPartyMembers", "HasParty"];
    var LOBBY_CLASSES = ["is_private_lobby", "is_in_lobby", "InPartyChat"];
    var PREGAME_CLASSES = ["GameStatePreGame", "GameStateMatchIntro", "GameStateHeroSelection"];
    var HIDEOUT_CLASSES = ["connectedToHideout", "InHideout", "HideoutViewing"];
    var ROUND_CLASSES = ["StreetBrawlBuyPhase", "StreetBrawlInterstitial"];

    var context = $.GetContextPanel();
    var session = "0";
    var sessionNumber = 0;
    var previousView = null;
    var wasParticipant = false;
    var lastTick = 0;
    var desired = "off";
    var revision = "0";
    var readySince = 0;
    var readyChat = null;
    var focusProof = null;
    var awaitingClass = null;
    var switchAttempts = 0;
    var nextSwitchAt = 0;
    var idleChatSince = 0;
    var lastProbe = null;
    var chatInit = null;

    var bridge = null;
    var eventTitle = "";
    var nextProbeAt = 0;
    var nextPollAt = 0;
    var requestNumber = 0;
    var pending = null;
    var ticket = "0";
    var usedTickets = Object.create(null);
    var lastSend = 0;
    var commandFailedAt = 0;
    var allTransport = null;
    var lastAck = 0;
    var connection = "start";
    var lastDiagnostic = "";

    function valid(panel) {
        try {
            return !!panel && (!panel.IsValid || panel.IsValid());
        } catch (error) {
            return false;
        }
    }

    function find(panel, id) {
        try {
            return valid(panel) ? panel.FindChildTraverse(id) : null;
        } catch (error) {
            return null;
        }
    }

    function firstClass(panel, names) {
        for (var index = 0; index < names.length; index++) {
            if (panel.BHasClass(names[index])) return names[index];
        }
        return "";
    }

    function optionalApi(call) {
        try {
            return call();
        } catch (error) {
            return null;
        }
    }

    function diagnose(reason) {
        if (reason === lastDiagnostic) return;
        lastDiagnostic = reason;
        optionalApi(function () { $.Msg("[DeadlockVoice] " + reason); });
    }

    function nativeTarget(panel) {
        return optionalApi(function () { return panel.chat_target; });
    }

    function nativeChannel(value) {
        if (typeof value !== "string") return "";
        switch (value.toLowerCase()) {
            case "chattarget_gameallies": case "gameallies": return "team";
            case "chattarget_gameall": case "gameall": return "all";
            case "chattarget_party": case "party": return "party";
            default: return "";
        }
    }

    function inspectRound(panel, flags) {
        if (panel.BHasClass("gamemode_streetbrawl")) flags.streetBrawl = true;
        if (firstClass(panel, ROUND_CLASSES)) flags.roundBreak = true;
    }

    function hasBuyCountdown(hud) {
        var panel = find(hud, "GameCountdown");
        var buying = false;
        for (var depth = 0; depth < MAX_PANEL_DEPTH && valid(panel); depth++, panel = panel.GetParent()) {
            if (panel.visible === false) return false;
            if (panel.BHasClass("StreetBrawlBuyPhase")) buying = true;
            if (panel === hud || panel.paneltype === "CitadelPregameCountdown") return buying;
        }
        return false;
    }

    function inspectHudPanel(panel, flags) {
        flags.blocked = firstClass(panel, BLOCKING_CLASSES);
        if (flags.blocked) return;
        inspectRound(panel, flags);
        if (panel.BHasClass("GameStateInProgress")) flags.live = true;
        if (panel.BHasClass("joined_team")) flags.joined = true;
        if (panel.BHasClass("dead") || panel.BHasClass("LocalPlayerDead")) flags.dead = true;
        if (panel.BHasClass("spec_mode")) flags.spectating = true;
        if (panel.BHasClass("deathReplayActive") || panel.BHasClass("replay_death")) flags.deathReplay = true;
        if (panel.BHasClass("GameStatePreGameWait") || panel.BHasClass("GameStateWaitingForPlayersToJoin")) {
            flags.waiting = true;
        }
        if (flags.waiting || firstClass(panel, PREGAME_CLASSES)) flags.pregame = true;
        if (panel.BHasClass("InDashboard")) flags.dashboard = true;
        if (panel.BHasClass("GameStateInit")) flags.initializing = true;
        if (panel.BHasClass("InEscapeMenu") || panel.BHasClass("ShowEscapeMenu")) flags.escapeMenu = true;
        if (panel.BHasClass(TARGETS.party)) flags.partyTarget = true;
        if (firstClass(panel, HIDEOUT_CLASSES)) flags.hideout = true;
        if (firstClass(panel, PARTY_CLASSES)) flags.inParty = true;
        if (firstClass(panel, LOBBY_CLASSES)) flags.lobby = true;
        if (!flags.training) flags.training = firstClass(panel, TRAINING_CLASSES);
    }

    function readHud() {
        var flags = {};
        var panel = context;
        var root = context;
        for (var depth = 0; depth < MAX_PANEL_DEPTH && valid(panel); depth++, panel = panel.GetParent()) {
            inspectHudPanel(panel, flags);
            if (flags.blocked) return flags;
            root = panel;
            if (panel.id === "Hud" || panel.paneltype === "CitadelHud") flags.hud = panel;
            if (panel.id === "gameplay_hud") flags.game = panel;
        }
        if (!flags.hud) {
            flags.hud = find(root, "Hud") || root;
            if (flags.hud !== root && flags.hud.visible !== false) inspectHudPanel(flags.hud, flags);
            if (flags.blocked) return flags;
        }
        if (!flags.game) {
            flags.game = find(flags.hud, "gameplay_hud");
            if (valid(flags.game) && flags.game.visible !== false) inspectHudPanel(flags.game, flags);
        }
        if (flags.blocked) return flags;
        flags.bar = find(flags.hud, "TopBar");
        if (!flags.hideout && !flags.dashboard && !flags.training && !flags.initializing && flags.hud.visible !== false) {
            if (valid(flags.bar) && flags.bar.visible !== false) inspectRound(flags.bar, flags);
            if (!flags.roundBreak && (!flags.live || !flags.joined || (valid(flags.game) && flags.game.visible === false))) {
                flags.roundBreak = hasBuyCountdown(flags.hud);
            }
            flags.inRoundMatch = flags.streetBrawl || flags.roundBreak;
        }
        if (nativeChannel(nativeTarget(context)) === "party") flags.partyTarget = true;
        return flags;
    }

    function isLobby(flags) {
        if (flags.dead || flags.spectating || flags.deathReplay) return false;
        if (flags.hideout) return true;
        if (flags.pregame || flags.inRoundMatch) return false;
        // Only hero testing overlaps with the hideout. In the actual sandbox
        // a cached PARTY target is not evidence that we are still in the lobby.
        if (flags.training === "connectedToHeroTesting" && !flags.joined && flags.partyTarget) return true;
        if (flags.live) return false;
        return flags.dashboard || (!flags.training && (flags.inParty || flags.lobby || flags.partyTarget));
    }

    function matchId() {
        try {
            if (typeof Game === "undefined" || !Game || typeof Game.GetMatchID !== "function") return "";
            var value = Game.GetMatchID();
            return value === undefined || value === null ? "" : String(value);
        } catch (error) {
            return "";
        }
    }

    function sameRoom(first, second) {
        return !!first && first.scope === second.scope && first.hud === second.hud && first.match === second.match;
    }

    function sameView(first, second) {
        return sameRoom(first, second) && first.phase === second.phase && first.input === second.input &&
            first.game === second.game && first.bar === second.bar && first.joined === second.joined &&
            first.waiting === second.waiting && first.hideoutParty === second.hideoutParty &&
            first.inParty === second.inParty && first.escapeMenu === second.escapeMenu;
    }

    function betweenRoundPanels(flags, view) {
        if (!previousView || !previousView.roundAt || previousView.hud !== view.hud || flags.inRoundMatch ||
            flags.hideout || flags.dashboard || flags.initializing || flags.lobby || flags.training ||
            flags.pregame || (flags.live && flags.joined) || flags.spectating || flags.deathReplay || flags.dead) return false;
        var elapsed = Date.now() - previousView.roundAt;
        return elapsed >= 0 && elapsed <= ROUND_GAP_MS && previousView.match === matchId();
    }

    function gamePhase(flags, view) {
        var watching = flags.spectating || flags.deathReplay;
        if (!flags.live && !flags.training && (watching || flags.dead)) return "spec_mode";

        view.match = matchId();
        if (view.match && !/^(0|[1-9][0-9]{0,19})$/.test(view.match)) return "badid";
        view.game = flags.game;
        view.bar = flags.bar;
        var hasGame = valid(view.game);
        var hasBar = valid(view.bar);
        if (flags.inRoundMatch && !watching && !flags.dead &&
            (flags.roundBreak || flags.pregame || !flags.live || !flags.joined)) {
            view.scope = "game";
            return "pregame";
        }
        var local = !view.match || view.match === "0";
        var incompleteHud = !flags.live || !flags.joined || !hasGame || (!hasBar && !flags.dead);
        if (flags.training || (!flags.inRoundMatch && !flags.pregame && local && incompleteHud)) {
            if (watching || flags.dashboard || (flags.live && flags.pregame)) return "hidden";
            view.scope = flags.training || "tools";
            return flags.training && !flags.initializing ? "practice" : "tools";
        }

        if (!flags.live && !flags.pregame) return "notlive";
        if (flags.live && !flags.joined) return "unjoined";
        view.scope = "game";
        if (!flags.live) return "pregame";

        var continuing = wasParticipant && sameRoom(previousView, view);
        if (watching && !(flags.dead && continuing)) {
            view.scope = null;
            return flags.deathReplay ? "deathReplayActive" : "spec_mode";
        }
        if (!hasGame && !continuing) {
            view.scope = null;
            return "game";
        }
        if (flags.dashboard || flags.pregame) return "hidden";
        if (!hasGame) return "game";
        if (flags.dead) return "dead";
        if (!hasBar) return "bar";
        if (view.game.visible === false || view.bar.visible === false) return "hidden";
        if (!view.match) return "hud";
        return view.match === "0" ? "local" : "online";
    }

    function readView() {
        var flags = readHud();
        var input = find(context, "ChatInput");
        var view = {
            hud: flags.hud, input: valid(input) ? input : null, joined: flags.joined, waiting: flags.waiting,
            inParty: !!flags.inParty, escapeMenu: !!flags.escapeMenu
        };
        if (flags.blocked) view.phase = flags.blocked;
        else if (flags.escapeMenu) view.phase = "hidden";
        else if (betweenRoundPanels(flags, view)) {
            view.scope = "game";
            view.phase = "hidden";
            view.match = previousView.match;
            view.roundAt = previousView.roundAt;
        } else if (isLobby(flags)) {
            view.scope = "lobby";
            view.phase = "lobby";
            view.joined = flags.inParty;
            view.hideoutParty = flags.hideout && flags.inParty;
        } else if (flags.initializing && !flags.pregame && !flags.training) view.phase = "GameStateInit";
        else if (flags.hideout) view.phase = "notlive";
        else view.phase = gamePhase(flags, view);
        if (flags.inRoundMatch && view.scope === "game") view.roundAt = Date.now();
        view.available = !!view.scope && !!view.input &&
            view.phase !== "game" && view.phase !== "bar" && view.phase !== "hidden";
        return view;
    }

    function blockDelivery() {
        if (readySince) nextPollAt = 0;
        readySince = 0;
        readyChat = null;
        ticket = "0";
        if (pending && pending.ready) pending = null;
    }

    DLTChatInputFocused = function () {
        stopChatInit("focus");
        idleChatSince = 0;
        focusProof = null;
        blockDelivery();
    };

    function resetRoute(mode, newRevision) {
        blockDelivery();
        commandFailedAt = 0;
        idleChatSince = 0;
        focusProof = null;
        switchAttempts = 0;
        nextSwitchAt = 0;
        lastDiagnostic = "";
        waitName = "";
        waitSince = 0;
        desired = mode;
        revision = newRevision;
        nextPollAt = 0;
    }

    function resetConnection() {
        resetRoute("off", "0");
        pending = null;
        lastAck = 0;
    }

    function updateSession(view, now) {
        if (!view.scope) {
            allTransport = null;
            if (session !== "0") resetConnection();
            session = "0";
            wasParticipant = false;
        } else if (!sameRoom(previousView, view)) {
            allTransport = null;
            resetConnection();
            session = String(now) + String(10000 + (++sessionNumber % 10000));
            wasParticipant = false;
        } else if ((view.available || previousView.available) && !sameView(previousView, view)) {
            if (liveAll(previousView) && liveAll(view)) preferAllTransport("command");
            resetConnection();
        }
        if (view.scope === "game" && view.available && view.phase !== "pregame") wasParticipant = true;
        previousView = view;
    }

    function permits(view) {
        if (!view.available) return false;
        if (view.phase === "lobby") return desired === "party";
        return desired === "team" || desired === "all" || desired === "party";
    }

    function inspectTarget(panel, isChat, evidence) {
        if (isChat && panel.BHasClass("ChatExpanded")) evidence.open = true;
        if (panel.BHasClass("ChatTarget_Team")) evidence.ambiguous = true;
        for (var route in TARGETS) {
            if (!TARGETS.hasOwnProperty(route) || !panel.BHasClass(TARGETS[route])) continue;
            if (evidence.label && evidence.label !== route) evidence.conflict = true;
            evidence.label = route;
            if (isChat) {
                evidence.css = route;
                evidence.classPanel = panel;
            }
        }
        if (!isChat) return;

        var value = nativeTarget(panel);
        if (value === undefined || value === null || value === "") return;
        var mode = nativeChannel(value);
        if (!mode) evidence.ambiguous = true;
        if (evidence.nativeMode && evidence.nativeMode !== mode) evidence.conflict = true;
        evidence.nativeMode = mode;
        evidence.target = panel;
    }

    function liveAll(view) {
        return desired === "all" && view.available && view.scope === "game" && view.phase !== "pregame";
    }

    function chatTail() {
        var panel = find(context, "ChatMessages") || find(context, "ChatLinesPanel");
        if (!valid(panel)) return null;
        return optionalApi(function () {
            var count = panel.GetChildCount();
            var last = count ? panel.GetChild(count - 1) : null;
            if (count && !valid(last)) return null;
            return { panel: panel, count: count, last: last };
        });
    }

    function preferAllTransport(kind, before) {
        allTransport = { session: session, revision: revision, kind: kind, before: before };
    }

    function directAll(view, expanded, current) {
        if (!liveAll(view)) return false;
        if (expanded) return true;
        if (allTransport && allTransport.session === session && allTransport.revision === revision) {
            var wasCommand = allTransport.kind === "command";
            var before = allTransport.before;
            if (!before) return wasCommand;
            if (current && before.panel !== current.panel) return true;
            if (current && before.count === current.count && before.last === current.last) return !wasCommand;
            return wasCommand;
        }
        return view.phase === "dead";
    }

    function inputStatus(view, evidence) {
        var input = view.input;
        if (!evidence.attached) return "detached";
        if (evidence.disabled) return "disabled";
        if (typeof input.BHasKeyFocus !== "function") return "nofocus";
        if (input.BHasKeyFocus()) return "focused";
        if (evidence.open) {
            var confirmedAll = evidence.css === "all" || evidence.nativeMode === "all";
            if (chatInit || input.visible !== false || !confirmedAll || !liveAll(view)) return "open";
        }
        return "closed";
    }

    function confirmedChannel(input, evidence, status) {
        if (evidence.conflict || evidence.ambiguous) {
            focusProof = null;
            return evidence.conflict ? "conflict" : "ambiguous";
        }
        if (evidence.css && evidence.css === evidence.nativeMode) awaitingClass = null;
        if (status === "open" || status === "focused") {
            focusProof = evidence.css === desired ? { panel: evidence.classPanel, input: input, route: desired } : null;
        } else if (status !== "closed" || !evidence.proofAttached || !focusProof || focusProof.input !== input ||
            focusProof.route !== desired || (evidence.label && evidence.label !== desired) ||
            (evidence.nativeMode && evidence.nativeMode !== desired)) {
            focusProof = null;
        }
        var css = evidence.css || (focusProof && focusProof.route);
        if (css) return css === "team" ? "allies" : css;
        if (!evidence.nativeMode || evidence.target === awaitingClass) return "unknown";
        return evidence.nativeMode === "team" ? "native" : evidence.nativeMode;
    }

    function canUseCommand(view) {
        // A direct command names its recipient. It never submits to the cached
        // text field, whose old channel may survive the lobby or a manual send.
        if (view.phase === "lobby" || view.phase === "tools") return false;
        return desired === "team" || (desired === "all" && view.phase !== "practice");
    }

    function privateLabelMatches(view, label, evidence) {
        if (view.phase === "tools" || (desired !== "team" && desired !== "party")) return false;
        if (!valid(label) || evidence.nativeMode || (evidence.label && evidence.label !== desired)) return false;
        if (!label.BHasClass(TARGETS[desired]) && !(desired === "party" && view.hideoutParty)) return false;
        var key = "#citadel_chat_placeholder_" + desired;
        return optionalApi(function () {
            var localized = $.Localize(key);
            return typeof localized === "string" && localized !== "" && localized !== key && label.text === localized;
        });
    }

    function readChat(view, expectedText) {
        var input = view.input;
        if (!valid(input)) {
            focusProof = null;
            return { channel: "unknown", status: "missing", ready: false };
        }
        var evidence = { disabled: input.enabled === false, open: input.BHasClass("ChatExpanded") };
        var label = find(context, "ChatTargetLabel");
        if (valid(label)) inspectTarget(label, false, evidence);
        var panel = input;
        for (var depth = 0; depth < MAX_PANEL_DEPTH && valid(panel); depth++, panel = panel.GetParent()) {
            if (panel.BHasClass("ChatDisabled")) evidence.disabled = true;
            if (panel === context) evidence.attached = true;
            if (focusProof && panel === focusProof.panel) evidence.proofAttached = true;
            var isChat = panel === context || panel.id === "Chat" || panel.paneltype === "CitadelChat";
            inspectTarget(panel, isChat, evidence);
        }
        if (evidence.label && evidence.nativeMode && evidence.label !== evidence.nativeMode) evidence.conflict = true;
        var status = inputStatus(view, evidence);
        if (status === "closed" && input.text !== expectedText) status = "draft";
        var chat = {
            status: status,
            expanded: evidence.open,
            channel: confirmedChannel(input, evidence, status),
            observed: evidence.css || evidence.nativeMode || evidence.label,
            target: evidence.target,
            ready: false
        };
        if (status !== "closed" || evidence.conflict || evidence.ambiguous || !permits(view) ||
            typeof $.DispatchEvent !== "function") {
            chat.target = null;
            return chat;
        }
        if (chat.channel === "unknown" && privateLabelMatches(view, label, evidence)) {
            chat.channel = desired === "team" ? "allies" : "party";
            chat.observed = desired;
        }
        if (desired === "team") chat.ready = chat.channel === "allies" || chat.channel === "native";
        else chat.ready = chat.channel === desired;
        var canRetarget = (desired === "party" && view.phase !== "lobby") ||
            (desired === "team" && view.phase === "practice");
        var consistentTarget = evidence.css && evidence.css === evidence.nativeMode && evidence.classPanel === evidence.target;
        if (evidence.label && !(canRetarget && consistentTarget)) chat.target = null;
        if (!chat.ready && canUseCommand(view)) {
            chat.channel = desired === "team" ? "teamcmd" : "allcmd";
            chat.ready = true;
        }
        return chat;
    }

    function trySwitch(view, chat, now) {
        if (!permits(view) || view.phase === "tools" || !valid(chat.target) || chat.observed === desired) return;
        if (now - lastAck >= REQUEST_TIMEOUT_MS || now < nextSwitchAt || switchAttempts >= MAX_SWITCH_ATTEMPTS) return;
        if (!sameView(view, readView())) return;
        var current = readChat(view, "");
        if (current.channel !== chat.channel || current.target !== chat.target || current.observed !== chat.observed) return;
        var previous = TARGETS[current.observed];
        if (!previous || nativeTarget(current.target) !== previous) return;
        var hasClass = current.target.BHasClass(previous);
        switchAttempts++;
        nextSwitchAt = now + SWITCH_DELAY_MS;
        awaitingClass = current.target;
        optionalApi(function () {
            current.target.chat_target = TARGETS[desired];
            if (hasClass && current.target.BHasClass(previous) && nativeTarget(current.target) === TARGETS[desired]) {
                current.target.chat_target = previous;
                switchAttempts = MAX_SWITCH_ATTEMPTS;
            }
        });
    }

    function stopChatInit(result) {
        var init = chatInit;
        if (!init) return;
        chatInit = null;
        waitName = "";
        waitSince = 0;
        if (valid(init.input)) optionalApi(function () { init.input.SetAcceptsFocus(true); });
        if (valid(context)) optionalApi(function () { context.style.opacity = init.opacity; });
        diagnose(init.route + " init " + result);
    }

    function probeStage(view) {
        if (view.phase === "pregame") return view.waiting ? "waiting" : "pregame";
        return view.scope === "game" ? "match" : view.phase;
    }

    function currentProbe(view) {
        return lastProbe && lastProbe.session === session && lastProbe.input === view.input &&
            lastProbe.route === desired && lastProbe.stage === probeStage(view) ? lastProbe : null;
    }

    function nativeReady(chat) {
        return chat.ready && chat.channel !== "teamcmd" && chat.channel !== "allcmd";
    }

    function keepPartyTarget(view, chat) {
        return view.inParty && chat.observed === "party" &&
            (chat.channel === "teamcmd" || chat.channel === "allcmd");
    }

    function canRequestChannel(view, chat) {
        if (view.phase === "tools" || !permits(view) || nativeReady(chat)) return false;
        if (chat.status !== "closed" || chat.channel === "conflict" || chat.channel === "ambiguous") return false;
        if (desired === "party") {
            return view.phase === "lobby" || view.inParty || chat.observed === "team" || chat.observed === "all";
        }
        return !keepPartyTarget(view, chat) || !!commandFailedAt;
    }

    function startChatInit(view, chat, now) {
        var input = view.input;
        idleChatSince = 0;
        if (!context.style || typeof input.SetAcceptsFocus !== "function" ||
            typeof input.BAcceptsFocus !== "function" || input.BAcceptsFocus() !== true) {
            diagnose(desired + " init unsupported");
            return;
        }
        chatInit = {
            input: input, route: desired, previous: chat.observed, opacity: context.style.opacity || "1",
            until: now + CHAT_INIT_MS, blurs: 0
        };
        try {
            input.SetAcceptsFocus(false);
            if (!chatInit || input.BAcceptsFocus() !== false || input.BHasKeyFocus() || input.text !== "" ||
                context.BHasClass("ChatExpanded")) return stopChatInit("busy");
            context.style.opacity = "0";
            lastProbe = {
                session: session, input: input, route: desired, stage: probeStage(view),
                retried: !!currentProbe(view), retryAt: 0
            };
            $.DispatchEvent("CitadelConCommand", desired === "all" ? "say_chat" : "say_chat_team");
        } catch (error) {
            stopChatInit("failed");
        }
    }

    function updateChatInit(view, chat, now) {
        var init = chatInit;
        if (init) {
            var input = init.input;
            if (view.input !== input || !valid(input) || input.text !== "" || input.BHasKeyFocus() ||
                input.BAcceptsFocus() !== false) return stopChatInit("interrupted");
            var expanded = context.BHasClass("ChatExpanded");
            var expired = now >= init.until || now < init.until - CHAT_INIT_MS;
            if (!expanded && (init.blurs || nativeReady(chat) || expired)) {
                var probe = currentProbe(view);
                var stale = init.previous && init.previous === chat.observed;
                if (probe && !probe.retried && !nativeReady(chat) && (stale || (expired && view.phase !== "lobby"))) {
                    probe.retryAt = now + CHAT_RETRY_MS;
                }
                return stopChatInit((expired ? "timeout" : chat.channel) + "." + chat.status);
            }
            if (expanded && (init.blurs < 2 || (init.blurs === 2 && now >= init.retryBlurAt))) {
                var receiver = init.blurs++ === 1 ? context : input;
                init.retryBlurAt = now + BLUR_RETRY_MS;
                optionalApi(function () { $.DispatchEvent("CitadelChatInputBlur", receiver); });
            }
            if (expired) stopChatInit("timeout." + chat.status);
            return;
        }
        if (permits(view) && !currentProbe(view)) lastProbe = null;
        if (nativeReady(chat) && sameRecipient(chat) && stable(now)) {
            lastProbe = null;
            commandFailedAt = 0;
        }
        if (!canRequestChannel(view, chat) ||
            (lastProbe && (!lastProbe.retryAt || now < lastProbe.retryAt)) ||
            connection !== "ok" || now - lastAck >= ACK_FRESH_MS ||
            typeof $.DispatchEvent !== "function") {
            idleChatSince = 0;
            return;
        }
        if (!idleChatSince) idleChatSince = now;
        if (now - idleChatSince >= READY_DELAY_MS) startChatInit(view, chat, now);
    }

    function onTitleChanged() {
        for (var index = 0; index < arguments.length; index++) {
            var value = arguments[index];
            if (typeof value === "string" && value.indexOf("VC3|") === 0) eventTitle = value;
        }
    }

    function connect(now) {
        if (valid(bridge)) return true;
        var panel = find(context, "DltBridge");
        if (!valid(panel)) {
            if (now < nextProbeAt) return false;
            nextProbeAt = now + RETRY_PANEL_MS;
            panel = $.CreatePanel("HTML", context, "VoiceTeamLocal");
            if (!valid(panel)) return false;
            panel.hittest = false;
            panel.style.width = "1px";
            panel.style.height = "1px";
            panel.style.opacity = "0";
            panel.style.position = "-10px -10px 0px";
        }
        if (typeof panel.SetURL !== "function") return false;
        optionalApi(function () { if (panel.SetAcceptsInput) panel.SetAcceptsInput(false); });
        optionalApi(function () { if (panel.SetAcceptsFocus) panel.SetAcceptsFocus(false); });
        ["HTMLChangedTitle", "HTMLTitle"].forEach(function (event) {
            optionalApi(function () { $.RegisterEventHandler(event, panel, onTitleChanged); });
        });
        bridge = panel;
        eventTitle = "";
        pending = null;
        return true;
    }

    function readReply(nonce) {
        var prefix = "VC3|" + nonce + "|";
        if (eventTitle.indexOf(prefix) === 0) return eventTitle;
        var title = optionalApi(function () { return bridge.title; });
        if (typeof title === "string" && title.indexOf(prefix) === 0) return title;
        title = optionalApi(function () { return bridge.GetTitle(); });
        if (typeof title === "string" && title.indexOf(prefix) === 0) return title;
        title = optionalApi(function () { return bridge.GetAttributeString("title", ""); });
        return typeof title === "string" && title.indexOf(prefix) === 0 ? title : "";
    }

    function sameRecipient(chat) {
        return readyChat && chat.ready && chat.channel === readyChat.channel &&
            chat.observed === readyChat.observed && chat.expanded === readyChat.expanded;
    }

    function stillReady(request, expectedText, deadline) {
        var view = readView();
        if (!sameView(request.view, view)) return false;
        var chat = readChat(view, expectedText);
        return sameRecipient(chat) && chat.channel === request.channel && Date.now() <= deadline;
    }

    function dispatch(request, event, argument) {
        var accepted = optionalApi(function () {
            return $.DispatchEvent(event, argument) !== false;
        });
        if (!accepted) diagnose("dispatch failed " + request.view.phase + "." + request.channel);
        else if (request.route === "all") {
            var transport = event === "CitadelConCommand" ? "command" : "native";
            diagnose("dispatch " + request.view.phase + ".all." + transport);
        }
        return accepted;
    }

    function sendCommand(request, text, now, before) {
        var view = request.view;
        var command = request.route === "team" ? "say_team" : "say";
        var preserveParty = keepPartyTarget(view, readyChat);
        if (view.phase === "practice" || preserveParty) command = "cmd " + command;
        var accepted = dispatch(request, "CitadelConCommand", command + ' "' + text + '"');
        if (liveAll(view)) preferAllTransport(accepted ? "command" : "native", accepted ? before : null);
        if (accepted) {
            commandFailedAt = 0;
            return;
        }
        var probe = currentProbe(view);
        if (!commandFailedAt && view.phase === "practice" && probe && !probe.retryAt) probe.retryAt = now;
        if (!commandFailedAt) commandFailedAt = now;
        if (readyChat && (!preserveParty || view.phase === "practice")) trySwitch(view, readyChat, now);
    }

    function deliver(request, encodedText, deadline, now) {
        if (deadline < now || deadline > now + COMMIT_WINDOW_MS || now - request.at > COMMIT_WINDOW_MS) return;
        if (now - lastSend < SEND_INTERVAL_MS) return;
        var text;
        try {
            text = decodeURIComponent(encodedText);
        } catch (error) {
            return;
        }
        if (!MESSAGE_PATTERN.test(text) || !LETTER_PATTERN.test(text)) return;
        var before = liveAll(request.view) ? chatTail() : null;
        if (!stillReady(request, "", deadline)) return;
        if (request.channel === "teamcmd" || request.channel === "allcmd" ||
            (request.channel === "all" && directAll(request.view, readyChat.expanded, before))) {
            lastSend = now;
            sendCommand(request, text, now, before);
            return;
        }
        var input = request.view.input;
        var submitted = false;
        try {
            input.text = text;
            if (!stillReady(request, text, deadline)) return;
            lastSend = now;
            var legacy = valid(find(context, "ChatLinesPanel")) && !valid(find(context, "ChatMessages"));
            submitted = dispatch(request, legacy ? "CitadelChatTextSubmitted" : "CitadelChatInputSubmitted", input);
        } finally {
            var unchanged = valid(input) && input.text === text;
            if (liveAll(request.view)) {
                if (!submitted || (!before && unchanged)) preferAllTransport("command");
                else preferAllTransport("native", before);
            }
            if (unchanged) input.text = "";
        }
    }

    function stable(now) {
        return readySince !== 0 && now - readySince >= READY_DELAY_MS && connection === "ok";
    }

    function consumeReply(title, request, now) {
        var fields = title.split("|");
        var mode = fields[3];
        var newRevision = fields[4];
        if (fields.length < 5 || fields[0] !== "VC3" || fields[1] !== request.nonce || fields[2] !== session) return;
        if (!/^(off|pause|team|all|party)$/.test(mode) || !TOKEN_PATTERN.test(newRevision)) return;
        if (now < request.at || now - request.at > MAX_REPLY_AGE_MS) return;
        lastAck = lastContact = now;
        connection = "ok";
        if (revision !== newRevision || desired !== mode) {
            if (request.ticket !== "0") usedTickets[request.ticket] = true;
            resetRoute(mode, newRevision);
            return;
        }
        if (!request.ready || !stable(now) || session === "0") return;
        if (request.revision !== revision || request.route !== desired) return;
        var token = fields[6];
        if (!TOKEN_PATTERN.test(token) || usedTickets[token]) return;
        if (fields[5] === "offer" && fields.length === 7 && request.ticket === "0") {
            ticket = token;
            nextPollAt = 0;
        } else if (fields[5] === "send" && fields.length === 9 && request.ticket === token) {
            usedTickets[token] = true;
            if (/^\d{13}$/.test(fields[7])) deliver(request, fields[8], Number(fields[7]), now);
        }
    }

    function sendRequest(view, chat, now) {
        var ready = chat.ready && stable(now) && now - lastAck < ACK_FRESH_MS;
        var report = [view.phase, chat.channel, chat.status, connection].join(".");
        pending = {
            nonce: now + "-" + (++requestNumber),
            view: view,
            ready: ready,
            at: now,
            route: ready ? desired : "blocked",
            revision: revision,
            ticket: ready ? ticket : "0",
            channel: chat.channel
        };
        ticket = "0";
        nextPollAt = now + (view.available ? POLL_MS : IDLE_POLL_MS);
        bridge.SetURL(BRIDGE_URL + [session, pending.route, report, pending.nonce, revision, pending.ticket].join("/"));
    }

    function poll(view, chat, now) {
        if (!connect(now)) return;
        if (pending) {
            var title = readReply(pending.nonce);
            if (title) {
                var request = pending;
                pending = null;
                consumeReply(title, request, now);
            } else if (now - pending.at > REQUEST_TIMEOUT_MS) {
                pending = null;
                connection = "timeout";
                blockDelivery();
            }
        }
        if (pending) return;
        // consumeReply can change desired. Never switch using the previous mode's evidence.
        if (!chatInit && !chat.ready && desired === "party" && (view.phase !== "lobby" || currentProbe(view))) {
            trySwitch(view, chat, now);
        }
        if (now >= nextPollAt) sendRequest(view, chat, now);
    }

    var badge = null;
    var lastBadge = "";
    var lastContact = 0;
    var waitSince = 0;
    var waitName = "";
    var reasonSince = 0;

    function waitReason(view, chat) {
        if (chat.ready) return "";
        if (view.phase === "lobby" && desired !== "party") return " PARTY";
        if (view.phase === "hidden" || view.phase === "bar") return " MENU";
        if (chat.status !== "closed") return " INPUT";
        if (chat.channel === "conflict" || chat.channel === "ambiguous") return " CONFLICT";
        return chat.observed !== desired ? " SWITCH" : "";
    }

    function waitingBadge(view, chat, now, name) {
        if (!waitSince || now < waitSince) waitSince = now;
        var localOnly = !view.available || chat.status === "disabled" || chat.status === "detached" ||
            (chat.status === "closed" && (chat.channel === "unknown" ||
                (view.phase !== "lobby" && desired === "party" && !chat.ready)));
        var waiting = name + "  /  WAIT";
        var label = localOnly ? OFF_BADGE : waiting + waitReason(view, chat);
        if (waitName !== label || now < reasonSince) {
            waitName = label;
            reasonSince = now;
        }
        if (now - reasonSince >= WAIT_DELAY_MS) {
            if (localOnly) diagnose("local " + [view.phase, chat.channel, chat.status].join("."));
            else if (label === waiting + " INPUT") diagnose("input " + [view.phase, desired, chat.status].join("."));
            else if (label === waiting + " SWITCH") diagnose("switch " + [view.phase, desired, chat.channel].join("."));
            return label;
        }
        if (chat.ready || now - waitSince < BADGE_GRACE_MS || lastBadge.indexOf(waiting) === 0) return "";
        return "VOICE  /  WAIT";
    }

    function createBadge() {
        var root = context;
        for (var depth = 0; depth < MAX_PANEL_DEPTH; depth++) {
            var parent = root.GetParent();
            if (!valid(parent)) break;
            root = parent;
        }
        var label = find(root, "VoiceMode") || $.CreatePanel("Label", root, "VoiceMode");
        label.hittest = false;
        label.hittestchildren = false;
        label.style.horizontalAlign = "right";
        label.style.verticalAlign = "center";
        label.style.marginRight = "16px";
        label.style.marginBottom = "260px";
        label.style.backgroundColor = "#101a24e0";
        label.style.padding = "5px 10px";
        label.style.fontSize = "16px";
        label.style.zIndex = "100";
        return label;
    }

    function updateBadge(view, chat, now) {
        if (!lastContact || now < lastContact) lastContact = now;
        var online = lastAck > 0 && now >= lastAck && now - lastAck < BADGE_GRACE_MS;
        if (!online && !view.escapeMenu && now - lastContact < BADGE_GRACE_MS) return;
        var active = online && !view.escapeMenu && desired !== "off" && desired !== "pause";
        var name = "VOICE  /  " + desired.toUpperCase();
        if (view.escapeMenu) name = OFF_BADGE;
        else if (!online) name = "VOICE  /  OFFLINE";
        else if (desired === "pause") name = "MIC  /  PAUSED";
        if (active && !stable(now)) {
            name = waitingBadge(view, chat, now, name);
            if (!name) return;
        } else {
            waitName = "";
            waitSince = 0;
            if (active && commandFailedAt && now - commandFailedAt >= WAIT_DELAY_MS) name += "  /  NO ACK";
        }
        if (!valid(badge)) {
            badge = createBadge();
            lastBadge = "";
        }
        if (name === lastBadge) return;
        badge.style.color = active && name !== OFF_BADGE ? CHANNEL_COLORS[desired] : "#c0c5d3";
        badge.text = name;
        lastBadge = name;
    }

    function tick() {
        if (!valid(context)) {
            stopChatInit("detached");
            if (valid(badge)) optionalApi(function () { badge.DeleteAsync(0); });
            return;
        }
        var now = Date.now();
        if (now < lastTick) {
            previousView = null;
            nextProbeAt = 0;
            resetConnection();
        } else if (now - lastTick > REQUEST_TIMEOUT_MS) {
            resetConnection();
        }
        lastTick = now;
        var view;
        var chat;
        try {
            view = readView();
        } catch (error) {
            view = { phase: "error" };
        }
        updateSession(view, now);
        try {
            chat = readChat(view, "");
            updateChatInit(view, chat, now);
            if (chatInit) chat.ready = false;
        } catch (error) {
            stopChatInit("error");
            focusProof = null;
            chat = { channel: "error", status: "error", ready: false };
        }
        if (!sameRecipient(chat)) blockDelivery();
        if (chat.ready) {
            readyChat = chat;
            if (!readySince) readySince = now;
            switchAttempts = 0;
            nextSwitchAt = 0;
        }
        try {
            poll(view, chat, now);
        } catch (error) {
            resetConnection();
            bridge = null;
            nextPollAt = now + IDLE_POLL_MS;
        }
        if (!chatInit || view.escapeMenu) optionalApi(function () { updateBadge(view, chat, now); });
        $.Schedule(chatInit ? 0.001 : TICK_SECONDS, tick);
    }

    $.Schedule(0.25, tick);
})();
