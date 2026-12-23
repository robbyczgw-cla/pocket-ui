// Embedded KWin 6 JavaScript bridge for unprivileged KDE Plasma 6 Desktop sessions.
// Loaded via Session D-Bus org.kde.KWin /Scripting and unloaded cleanly on bridge exit.

(function () {
    "use strict";

    var BUS_NAME = "__POCKET_KWIN_BUS__";
    var OBJ_PATH = "/Bridge";
    var IFACE = "xyz.pocketui.KwinBridge";
    var stopped = false;

    function outputNameOf(win) {
        if (win && win.output && win.output.name) {
            return String(win.output.name);
        }
        return "";
    }

    function snapshotWindows() {
        var list = workspace.windowList();
        var active = workspace.activeWindow;
        var out = [];
        for (var i = 0; i < list.length; i++) {
            var w = list[i];
            if (!w) {
                continue;
            }
            // Skip desktop/dock/notification surfaces; keep normal application windows.
            if (w.desktopWindow || w.dock || w.notification || w.criticalNotification || w.onScreenDisplay) {
                continue;
            }
            var appId = w.desktopFileName ? String(w.desktopFileName) : "";
            var resClass = w.resourceClass ? String(w.resourceClass) : "";
            if (!appId && resClass) {
                appId = resClass;
            }
            out.push({
                uuid: String(w.internalId),
                app_id: appId,
                class: resClass,
                title: w.caption ? String(w.caption) : "",
                pid: typeof w.pid === "number" ? w.pid : 0,
                active: active === w,
                fullscreen: !!w.fullScreen,
                minimized: !!w.minimized,
                keep_below: !!w.keepBelow,
                output: outputNameOf(w)
            });
        }
        return out;
    }

    function pushState() {
        if (stopped) {
            return;
        }
        var activeOut = workspace.activeScreen && workspace.activeScreen.name
            ? String(workspace.activeScreen.name)
            : "";
        var payload = JSON.stringify({
            focused_output: activeOut,
            windows: snapshotWindows()
        });
        callDBus(BUS_NAME, OBJ_PATH, IFACE, "UpdateState", payload);
    }

    function findWindow(uuid) {
        var list = workspace.windowList();
        for (var i = 0; i < list.length; i++) {
            if (list[i] && String(list[i].internalId) === uuid) {
                return list[i];
            }
        }
        return null;
    }

    function findScreen(name) {
        var screens = workspace.screens;
        for (var i = 0; i < screens.length; i++) {
            if (screens[i] && String(screens[i].name) === name) {
                return screens[i];
            }
        }
        return null;
    }

    function applyCommand(cmd) {
        if (!cmd || !cmd.op) {
            return;
        }
        if (cmd.op === "stop") {
            stopped = true;
            return;
        }
        if (cmd.op === "sync") {
            pushState();
            return;
        }
        var w = cmd.uuid ? findWindow(String(cmd.uuid)) : null;
        if (cmd.op === "focus" && w) {
            w.minimized = false;
            w.keepBelow = false;
            workspace.activeWindow = w;
            pushState();
        } else if (cmd.op === "fullscreen" && w) {
            w.fullScreen = !!cmd.enable;
            pushState();
        } else if (cmd.op === "close" && w) {
            w.closeWindow();
            pushState();
        } else if (cmd.op === "move_to_output" && w && cmd.output) {
            var target = findScreen(String(cmd.output));
            if (target) {
                if (typeof workspace.sendClientToScreen === "function") {
                    workspace.sendClientToScreen(w, target);
                } else {
                    w.output = target;
                }
                pushState();
            }
        } else if (cmd.op === "set_hidden" && w) {
            var hide = !!cmd.hidden;
            w.keepBelow = hide;
            w.minimized = hide;
            if (hide) {
                w.skipTaskbar = true;
                w.skipPager = true;
                w.skipSwitcher = true;
            }
            pushState();
        } else if (cmd.op === "no_focus" && w) {
            w.skipTaskbar = true;
            w.skipPager = true;
            w.skipSwitcher = true;
        }
    }

    function pollNextCommand() {
        if (stopped) {
            return;
        }
        callDBus(BUS_NAME, OBJ_PATH, IFACE, "NextCommand", "", function (replyJson) {
            if (stopped) {
                return;
            }
            if (replyJson && typeof replyJson === "string" && replyJson.length > 0) {
                try {
                    applyCommand(JSON.parse(replyJson));
                } catch (_err) {
                    // Ignore malformed command payloads and continue serving.
                }
            }
            if (!stopped) {
                pollNextCommand();
            }
        });
    }

    function connectWindowSignals(w) {
        if (!w) {
            return;
        }
        if (w.captionChanged) {
            w.captionChanged.connect(pushState);
        }
        if (w.fullScreenChanged) {
            w.fullScreenChanged.connect(pushState);
        }
        if (w.minimizedChanged) {
            w.minimizedChanged.connect(pushState);
        }
        if (w.outputChanged) {
            w.outputChanged.connect(pushState);
        }
    }

    var existing = workspace.windowList();
    for (var i = 0; i < existing.length; i++) {
        connectWindowSignals(existing[i]);
    }

    workspace.windowAdded.connect(function (w) {
        connectWindowSignals(w);
        pushState();
    });
    workspace.windowRemoved.connect(function () {
        pushState();
    });
    workspace.windowActivated.connect(function () {
        pushState();
    });
    if (workspace.screensChanged) {
        workspace.screensChanged.connect(function () {
            if (!stopped) {
                callDBus(BUS_NAME, OBJ_PATH, IFACE, "OutputsChanged", "");
            }
        });
    }

    pushState();
    pollNextCommand();
})();
