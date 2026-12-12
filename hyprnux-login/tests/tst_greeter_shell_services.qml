import QtQuick
import QtTest

/**
 * What the login screen never reaches of the desktop shell. The files of greeter.files (greeter.qml, modules/greeter
 * and the shell files it borrows) are read as text, since Quickshell is not there under qmltestrunner: none of them reaches the
 * reload hold, the app menu service, the Bluetooth pairing prompt or the window snap preview, and none of the login's fields
 * sets a key gate (the lock's). hyprnux-shell checks the same of the files it guarantees to the login screen
 * (greeter-export.files: tst_lock_reload, tst_app_menu_helper, tst_bluetooth_pair_prompt, tst_snap_preview, tst_lock_wake_key);
 * this side holds the login's own files, which the shell no longer has.
 */
TestCase {
    name: "GreeterShellServices"

    function readFile(relativeUrl) {
        const xhr = new XMLHttpRequest();
        xhr.open("GET", Qt.resolvedUrl(relativeUrl), false);
        xhr.send();
        if (!xhr.responseText) fail("could not read " + relativeUrl + " - run through tests/run.sh (QML_XHR_ALLOW_FILE_READ=1)");
        return xhr.responseText;
    }

    /** A source without its comments. */
    function code(relativePath) {
        return readFile(relativePath).replace(/\/\*[\s\S]*?\*\//g, "").replace(/\/\/[^\n]*/g, "");
    }

    /** The paths of greeter.files. */
    function listed() {
        return readFile("../greeter.files").split("\n").map(l => l.trim()).filter(l => l !== "" && l[0] !== "#");
    }

    function test_the_list_holds_the_login_screen() {
        const list = listed();
        verify(list.length > 20, "greeter.files lists the login screen's files");
        verify(list.indexOf("greeter.qml") >= 0);
        verify(list.indexOf("modules/greeter/GreeterRoot.qml") >= 0);
    }

    function test_the_login_screen_does_not_reach_the_hold() {
        // greeter.qml never watches its files (settings.watchFiles: false) and has no lock to hold a reload for.
        for (const f of listed()) {
            verify(!/ReloadHold/.test(f), f + " is the reload hold");
            if (f.endsWith(".qml")) verify(!/\bReloadHold\b/.test(readFile("../" + f)), f + " reaches the reload hold");
        }
    }

    function test_the_login_screen_does_not_reach_the_service() {
        for (const f of listed()) {
            verify(!/AppMenu|appmenu/.test(f), f + " is an app menu file in the login screen");
            if (f.endsWith(".qml")) verify(!/\bAppMenus\b|AppMenuHelper/.test(readFile("../" + f)), f + " reaches the app menu service");
        }
    }

    function test_the_login_screen_never_reaches_the_bluetooth_prompt() {
        for (const name of ["../greeter.qml", "../greeter.files"]) {
            const text = readFile(name);
            verify(text.indexOf("BluetoothAgent") < 0 && text.indexOf("bluetooth/") < 0 && text.indexOf("BluetoothPair") < 0, name);
        }
    }

    function test_the_login_screen_never_draws_the_snap_preview() {
        for (let name of ["../greeter.qml", "../greeter.files"]) {
            const text = readFile(name);
            verify(text.indexOf("SnapPreview") < 0 && text.indexOf("snappreview") < 0, name + ": the login screen never draws it");
        }
    }

    function test_the_login_screen_drops_no_key() {
        // The gate is the lock's: the login screen's fields keep every key.
        for (let file of ["GreeterUserArea.qml", "GreeterWizardAccount.qml", "GreeterWizardList.qml",
                          "GreeterWizardPassphrase.qml", "GreeterWizardBody.qml"])
            verify(!/keyGate/.test(code("../modules/greeter/" + file)), file + " sets no key gate");
    }
}
