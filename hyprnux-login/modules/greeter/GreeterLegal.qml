import QtQuick
import QtQuick.Layouts
import "../../services"
import "../../components/auth"
import "../../components/popout"

/**
 * The legal notice of the login screen (`legal.*` of greeter.json; docs/hyprnux-login.md, « `greeter.json` »),
 * shown instead of the user area until the user agrees: a glass (or frosted, see
 * FrostSurface) panel with
 * the title, the text in a scrolling area and an "I agree" button.
 *
 * The title and the text are admin text, drawn as plain text and in a style
 * of their own: a heading over body text on the panel, never inside a
 * field-like box, so the notice cannot pass for the password field.
 *
 * Keyboard: the button has the focus (`focusAgree()`); Return, Enter and
 * Space press it; Up, Down, PageUp, PageDown, Home and End scroll the text;
 * Tab goes on to the buttons beside it. `accepted` is not emitted while
 * `locked` (the screen is folded away or just woke up: a key must not accept
 * a notice nobody saw).
 */
FrostSurface {
    id: root

    property string title: ""
    property string text: ""
    /** Ignore the button: the screen is folded, or just woke up. */
    property bool locked: false
    /** The widest the panel may be, px (the card passes 90% of its screen). */
    property real maxWidth: Appearance.spacingXxl * 40
    /** The tallest the text area may be, px (45% of the screen). */
    property real maxTextHeight: Appearance.spacingXxl * 8

    /** "I agree". */
    signal accepted()

    /** Put the keyboard focus on the button. */
    function focusAgree() {
        _agree.forceActiveFocus(Qt.TabFocusReason);
    }

    readonly property real _u: Appearance.textGrowth
    readonly property real _pad: Appearance.spacingXl

    /**
     * The panel's height without the text area (padding, title, button, gaps),
     * so the card can size the text area to the room that is left. It never
     * depends on the text area, hence no binding loop.
     */
    readonly property real chromeHeight: 2 * root._pad + _title.height + _agree.height + 2 * Appearance.spacingMd

    width: Math.min(560 * root._u, root.maxWidth)
    height: _content.implicitHeight + 2 * root._pad
    radius: Appearance.radiusLg

    Accessible.role: Accessible.Dialog
    Accessible.name: root.title

    // Scrolls the text (clamped to its ends).
    function _scrollBy(dy: real) {
        let top = _flick.originY;
        let bottom = Math.max(top, _flick.originY + _flick.contentHeight - _flick.height);
        _flick.contentY = Math.max(top, Math.min(bottom, _flick.contentY + dy));
    }

    // Keys the button does not take reach the panel from it.
    Keys.onPressed: (event) => {
        let line = Appearance.fontSizeBody * 2;
        let page = _flick.height * 0.9;
        if (event.key === Qt.Key_Down) root._scrollBy(line);
        else if (event.key === Qt.Key_Up) root._scrollBy(-line);
        else if (event.key === Qt.Key_PageDown) root._scrollBy(page);
        else if (event.key === Qt.Key_PageUp) root._scrollBy(-page);
        else if (event.key === Qt.Key_Home) _flick.contentY = _flick.originY;
        else if (event.key === Qt.Key_End) root._scrollBy(_flick.contentHeight);
        else return;
        event.accepted = true;
    }

    ColumnLayout {
        id: _content
        x: root._pad
        y: root._pad
        width: parent.width - 2 * root._pad
        spacing: Appearance.spacingMd

        Text {
            id: _title
            Layout.fillWidth: true
            // Stacked combining marks paint outside the line: never past its box.
            clip: true
            textFormat: Text.PlainText
            text: root.title
            wrapMode: Text.Wrap
            color: Appearance.textPrimary
            font.family: Appearance.fontFamily
            font.pixelSize: Appearance.fontSizeHeadingSmall
            font.weight: Appearance.fontWeightSemibold
        }

        // The text and its scroll bar.
        Item {
            id: _area
            Layout.fillWidth: true
            Layout.preferredHeight: _flick.height

            Flickable {
                id: _flick
                width: parent.width
                height: Math.min(_body.height, root.maxTextHeight)
                contentWidth: width
                contentHeight: _body.height
                clip: true
                boundsBehavior: Flickable.StopAtBounds
                interactive: contentHeight > height

                Text {
                    id: _body
                    // A constant strip on the right, for the scroll bar: the wrap never depends on it.
                    width: _flick.width - Appearance.spacingSm
                    textFormat: Text.PlainText
                    text: root.text
                    wrapMode: Text.Wrap
                    color: Appearance.textPrimary
                    font.family: Appearance.fontFamily
                    font.pixelSize: Appearance.fontSizeBody
                }
            }

            PopoutScrollBar {
                anchors.fill: _flick
                flickable: _flick
                hovered: _hover.hovered
                draggable: true
            }

            HoverHandler { id: _hover }
        }

        GreeterButton {
            id: _agree
            Layout.alignment: Qt.AlignHCenter
            primary: true
            text: I18n.tr("shell.ui.greeter.legal.accept")
            onClicked: if (!root.locked) root.accepted()
        }
    }
}
