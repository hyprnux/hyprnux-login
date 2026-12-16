import QtQuick
import QtQuick.Window
import Quickshell
import Quickshell.Wayland
import "../../services"
import "../../components/auth"
import "GreeterConfig.js" as GreeterConfig

/**
 * The login screen on one monitor: the backdrop on the Background
 * layer, and above it a full-screen window with the card (GreeterCard),
 * all bound to the one shared GreeterContext.
 *
 * The card window takes the exclusive keyboard focus, and only the screen
 * that shows the card has one (`screen.card`, GreeterContext.cardScreenName):
 * with "all" every screen has a card window and which one holds the focus
 * does not matter, the input lands in the shared context; with "primary" or
 * "pointer" the other screens show the backdrop alone, and "pointer" moves
 * the card window to Hyprland's focused monitor. The backdrop is on every
 * screen either way.
 *
 * The first frame a card draws while its window is up starts its arrival
 * animation and tells the context the screen is ready (the readiness file,
 * docs/hyprnux-login.md, « What it may write »).
 *
 * Once the login succeeded the whole screen fades to the boot splash's
 * colour before the session starts (`context.blackout`, GreeterHandoff), and
 * back if the start fails: one such layer per screen, on top of what the
 * screen shows (the card window's where the card shows, else the backdrop's).
 */
Scope {
    id: root

    /** The ShellScreen (Variants' model entry). */
    required property var modelData
    /** The shared state (GreeterContext). */
    required property QtObject context

    readonly property var _background: root.context.look.background
    /** This screen shows the card ("" = every screen does). */
    readonly property bool showsCard: root.context.cardScreenName === "" || root.modelData.name === root.context.cardScreenName
    readonly property real _pixelRatio: root.modelData.devicePixelRatio > 0 ? root.modelData.devicePixelRatio : 1

    /** The hand-off's layer (see the header): `level` is how much of it shows, 0 to 1. */
    component Blackout: Rectangle {
        property real level: 0
        anchors.fill: parent
        // The boot splash's colour, read from the same place as the arrival curtain's, not black.
        color: GreeterConfig.example().look.background.color
        opacity: level
        visible: opacity > 0
    }

    // -- Backdrop: the image, or the colour (also while the image loads or when it fails) --

    PanelWindow {
        screen: root.modelData
        WlrLayershell.namespace: "quickshell:greeter-background"
        WlrLayershell.layer: WlrLayer.Background
        WlrLayershell.exclusionMode: ExclusionMode.Ignore
        WlrLayershell.keyboardFocus: WlrKeyboardFocus.None
        anchors { top: true; bottom: true; left: true; right: true }
        color: root._background.color

        // Framed as the desktop frames its panorama on the first workspace (GreeterContext.pictureWidthFactor): the
        // window shows only the screen's part.
        Image {
            id: _image
            x: 0
            y: 0
            width: parent.width * root.context.pictureWidthFactor
            height: parent.height
            visible: status === Image.Ready
            source: root._background.mode === "image" && root._background.image ? "file://" + root._background.image : ""
            // Loaded at the size it is drawn (a smaller one would be stretched, and soft), from the screen's own size,
            // known before the window is laid out.
            sourceSize: Qt.size(Math.round(root.modelData.width * root.context.pictureWidthFactor * root._pixelRatio), Math.round(root.modelData.height * root._pixelRatio))
            fillMode: root.context.pictureFillMode
            asynchronous: true
            cache: false
        }

        // Arrival: the backdrop fades in from the boot splash's colour (the card follows, see GreeterCard.arrive).
        Rectangle {
            id: _curtain
            // Lit once the picture is ready (or failed: the colour shows), not before the first turn of the event loop.
            property bool _started: false
            readonly property bool _lit: _curtain._started && (root._background.mode !== "image" || !root._background.image
                || _image.status === Image.Ready || _image.status === Image.Error)
            anchors.fill: parent
            // The boot splash's colour (the plain background's default): the screen goes on from its last frame.
            color: GreeterConfig.example().look.background.color
            opacity: _curtain._lit ? 0 : 1
            visible: opacity > 0

            Behavior on opacity {
                NumberAnimation { duration: Appearance.reduceMotion ? 0 : 500; easing.type: Easing.OutCubic }
            }

            Component.onCompleted: Qt.callLater(() => { _curtain._started = true; })
        }

        // The hand-off to the session: where the card window is not (it covers this one), this layer takes the splash's colour.
        Blackout { level: root.showsCard ? 0 : root.context.blackout }
    }

    // -- The card --

    PanelWindow {
        id: _window

        property bool _reported: false

        /** A frame of the window with the card in it has started (latched): the next one proves it was handed to the render thread. */
        property bool _started: false

        // Mapped only where the card shows: an unmapped window takes no keyboard.
        visible: root.showsCard
        screen: root.modelData
        WlrLayershell.namespace: "quickshell:greeter"
        WlrLayershell.layer: WlrLayer.Overlay
        WlrLayershell.exclusionMode: ExclusionMode.Ignore
        WlrLayershell.keyboardFocus: WlrKeyboardFocus.Exclusive
        anchors { top: true; bottom: true; left: true; right: true }
        color: "transparent"

        GreeterCard {
            id: _card
            anchors.fill: parent
            focus: true
            context: root.context
            // The arrival is timed from the backdrop's fade (the other window).
            backdropLit: _curtain._lit
            // A picture that failed to load leaves the colour, and the colour's ink.
            backdropPicture: _image.visible
        }

        // The hand-off to the session: the whole screen, card and backdrop, goes to the splash's colour before the session starts.
        Blackout { level: root.context.blackout }

        // The window's own frames, read on the main thread (the item's QQuickWindow, not the QsWindow wrapper, which has
        // none): no guess-timer for "the card is up", and no connection to a signal of the render thread. The first frame
        // the window starts with the card in it asks for the next one, which proves the first was handed to the render thread.
        Connections {
            target: _card.Window.window
            ignoreUnknownSignals: true

            // A card that returns (the pointer moved here) takes the focus back for its field.
            function onVisibleChanged() {
                if (_card.Window.window && _card.Window.window.visible) Qt.callLater(_card.takeFocus);
            }
        }

        Connections {
            target: _card.Window.window
            enabled: !_window._reported
            ignoreUnknownSignals: true

            function onAfterAnimating() {
                if (_window._reported || !_window.backingWindowVisible || _card.width <= 0 || _card.height <= 0) return;
                if (!_window._started) {
                    _window._started = true;
                    if (_card.Window.window) _card.Window.window.update();
                    return;
                }
                _window._reported = true;
                _card.arrive();
                root.context.markReady();
            }
        }
    }
}
