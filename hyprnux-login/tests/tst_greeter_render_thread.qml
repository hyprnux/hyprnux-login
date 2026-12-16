import QtQuick
import QtTest
import Qt.labs.folderlistmodel

/**
 * The login screen's windows read their frames on the main thread: no QML file of modules/ listens to a signal the
 * scene graph's render thread emits.
 *
 * Why: the window's render thread emits those signals and cleans up the window's orphaned connections while the main
 * thread makes and unmakes connections on the same window. The card's window reads its frames from `afterAnimating`,
 * which the window emits on the main thread: the first frame it starts with the card in it asks for the next one
 * (`window.update()`), the second proves the first was handed to the render thread and reports the card ready, and
 * the listening stops there.
 *
 * - The text rule reads every QML file of modules/ (comments dropped) and refuses a handler or a connect on any of
 *   those signals; the detector is checked on samples first.
 * - GreeterScreen needs Quickshell, which qmltestrunner lacks (tests/run.sh): its frame wiring is read in its source.
 */
TestCase {
    id: testCase
    name: "GreeterRenderThread"

    /** The signals of QQuickWindow the render thread emits. */
    readonly property var renderThreadSignals: [
        "frameSwapped", "sceneGraphInitialized", "sceneGraphInvalidated", "sceneGraphAboutToStop", "sceneGraphError",
        "beforeSynchronizing", "afterSynchronizing", "beforeRendering", "afterRendering",
        "beforeRenderPassRecording", "afterRenderPassRecording", "beforeFrameBegin", "afterFrameEnd"
    ]

    function readText(url) {
        const xhr = new XMLHttpRequest();
        xhr.open("GET", Qt.resolvedUrl(url), false);
        xhr.send();
        if (!xhr.responseText) fail("could not read " + url + " - run through tests/run.sh (QML_XHR_ALLOW_FILE_READ=1)");
        return xhr.responseText;
    }

    /** The code of `text`: block comments and `//` comments dropped. */
    function code(text) {
        return text.replace(/\/\*[\s\S]*?\*\//g, "").replace(/(^|\s)\/\/[^\n]*/g, "$1");
    }

    /** Every `.qml` file under `relativeDir` (ending in `/`), its subfolders included. */
    function qmlFilesUnder(relativeDir) {
        const listing = Qt.createQmlObject("import Qt.labs.folderlistmodel; FolderListModel { showDirs: true; nameFilters: [\"*.qml\"]; folder: "
                                           + JSON.stringify(Qt.resolvedUrl(relativeDir).toString()) + " }", testCase);
        tryCompare(listing, "status", FolderListModel.Ready);
        let files = [];
        const dirs = [];
        for (let i = 0; i < listing.count; i++) {
            const name = listing.get(i, "fileName");
            if (listing.get(i, "fileIsDir")) dirs.push(name);
            else files.push(relativeDir + name);
        }
        listing.destroy();
        for (const dir of dirs) files = files.concat(qmlFilesUnder(relativeDir + dir + "/"));
        return files;
    }

    /** The render-thread signals a QML source names in its code: a handler (`onX`, `function onX`) or the signal itself (`x.connect`). */
    function renderThreadListening(text) {
        const found = [];
        const source = code(text);
        for (const name of testCase.renderThreadSignals) {
            const handler = "on" + name.charAt(0).toUpperCase() + name.slice(1);
            if (new RegExp("\\b(?:" + name + "|" + handler + ")\\b").test(source)) found.push(name);
        }
        return found;
    }

    // -- The text rule --

    function test_the_detector_sees_a_handler_and_a_connect_and_not_a_comment() {
        compare(renderThreadListening("Connections { target: w; function onFrameSwapped() {} }"), ["frameSwapped"]);
        compare(renderThreadListening("Window { onAfterRendering: x() }"), ["afterRendering"]);
        compare(renderThreadListening("Component.onCompleted: window.beforeRendering.connect(f)"), ["beforeRendering"]);
        compare(renderThreadListening("onAfterFrameEnd: {} onSceneGraphInvalidated: {}"), ["sceneGraphInvalidated", "afterFrameEnd"]);
        compare(renderThreadListening("// frameSwapped is the render thread's\n/* afterRendering */ Item {}"), [], "comments say it, code does not");
        compare(renderThreadListening("function onAfterAnimating() {}"), [], "afterAnimating is the main thread's");
    }

    function test_no_qml_file_of_the_login_screen_listens_to_the_render_thread() {
        const files = qmlFilesUnder("../modules/greeter/");
        verify(files.length >= 20, "the login screen's QML files: " + files.length);
        verify(files.indexOf("../modules/greeter/GreeterScreen.qml") >= 0, "the card's window is among them");
        verify(files.indexOf("../modules/greeter/GreeterWizard.qml") >= 0, "so is the wizard");
        verify(files.indexOf("../modules/greeter/wizard/WizardFlow.qml") >= 0, "so are the files of the subfolders");
        for (const path of files) compare(renderThreadListening(readText(path)), [], path + " listens to a signal of the render thread");
    }

    // -- The card's window --

    function test_the_card_reads_its_frames_from_the_main_thread_and_stops_listening_once_ready() {
        const source = code(readText("../modules/greeter/GreeterScreen.qml"));
        verify(/function onAfterAnimating\(\)/.test(source), "the card follows the window's frames from the main thread");
        verify(/enabled:\s*!_window\._reported\b/.test(source), "the listening stops once the card is reported");
        const first = source.search(/_window\._started\s*=\s*true/);
        const update = source.search(/Window\.window\.update\(\)/);
        const report = source.search(/_window\._reported\s*=\s*true/);
        verify(first >= 0, "the first frame is noted");
        verify(update > first, "the first frame asks for the next one");
        verify(report > update, "the next frame reports the card");
        verify(!/Timer\b/.test(source.slice(source.indexOf("function onAfterAnimating"))), "no timer waits for a frame");
    }
}
