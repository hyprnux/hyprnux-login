import QtQuick
import Quickshell
import Quickshell.Io
import Quickshell.Services.Greetd

import "services"
import "modules/greeter"
import "modules/greeter/GreeterConfig.js" as GreeterConfig

/**
 * The Hyprnux login screen — root entry point (docs/hyprnux-login.md, « The greeter contract »).
 * Started by the login compositor as `qs -p .../greeter.qml`, next to
 * shell.qml but sharing only services/ and components/ with it: no session
 * module, no IPC, nothing that needs a user session.
 *
 * Start order matters (the launcher relies on it): greetd's socket, then
 * greeter.json, and only then the windows and the readiness file. Anything
 * missing or invalid exits 69 (« Exit codes of `qs` »), which starts the text login.
 *
 * Exits: 69 here and from GreeterContext (greetd silent); 0 only by
 * Quickshell itself once greetd accepted the launch. Never Qt.quit().
 */
ShellRoot {
    id: root

    // A package upgrade must not reload the screen under someone typing.
    settings.watchFiles: false

    /** The checked greeter.json, handed to GreeterRoot once it exists. */
    property var _config: null

    FileView {
        id: _configFile
        path: Quickshell.env("HYPRNUX_GREETER_CONFIG") || "/run/hyprnux-login/greeter.json"
        preload: false
        blockAllReads: true
        printErrors: false
    }

    /**
     * Ask for the text login (docs/hyprnux-login.md, « Exit codes of `qs` »). Deferred: an exit requested before the
     * first event-loop turn is dropped by Quickshell (nothing listens yet).
     */
    function _fallback(reason: string) {
        console.warn("[Greeter]", reason);
        Qt.callLater(() => Qt.exit(69));
    }

    Component.onCompleted: {
        if (!Greetd.available) {
            root._fallback("GREETD_SOCK is not set");
            return;
        }
        let parsed = GreeterConfig.parse(_configFile.text());
        if (!parsed.ok) {
            root._fallback("greeter.json: " + parsed.reason);
            return;
        }
        // The accessibility switches ride along with the look: DesktopAppearance.get reads flat keys from it.
        let look = {
            theme: parsed.config.look.theme,
            reduceMotion: parsed.config.a11y.reduceMotion,
            increaseContrast: parsed.config.a11y.highContrast
        };
        if (parsed.config.look.accentColor !== null) look.accentColor = parsed.config.look.accentColor;
        DesktopAppearance.setGreeterLook(look);
        root._config = parsed.config;
        _screens.active = true;
    }

    // Loaded by URL, after the checks: the windows' types cannot even be
    // resolved without a compositor. Its item only exists a turn after
    // `active` is set in onCompleted, so the config is handed over here.
    LazyLoader {
        id: _screens
        source: Qt.resolvedUrl("modules/greeter/GreeterRoot.qml")
        onItemChanged: if (item) item.config = root._config
    }
}
