pragma ComponentBehavior: Bound

import QtQuick
import "../../services"
import "../../components/auth"
import "../../components/popout"

/**
 * A searchable list of the first-boot wizard (languages, keyboard layouts
 * and variants, time zones): a search field over a scrolling list. The state
 * is the flow's (WizardFlow: `query`, `rows`, `selected`), so every screen of
 * a multi-screen login shows the same list; this item only draws it and
 * turns keys and clicks into the flow's calls.
 *
 * Keyboard: the search field keeps the focus, so typing searches; Up and Down
 * (and Page Up and Page Down) move the selection in the list, Enter accepts
 * (`accepted`, the wizard's Next), Escape is the card's. A click selects a
 * row, a double click accepts it.
 *
 * Every row is drawn as plain text: a label, a caption at the right (a
 * locale's id, a layout's, a zone's region and offset from UTC), and a small
 * heading over the first row of a group.
 */
FocusScope {
    id: root

    /** The wizard's flow (WizardFlow). */
    property QtObject flow: null
    /** AuthFrost of the window, for the field and the list's surface (null: plain glass). */
    property Item frost: null
    /** The list sits on a card: its surfaces are only overlays. */
    property bool nested: false
    /** How many rows show at once. */
    property int visibleRows: 6
    /** The list frame's own height, px: the room of `visibleRows` rows unless the body gives it another. */
    property real boxHeight: root.fullBoxHeight
    /** One row's height, and the search field's, px. */
    readonly property real rowHeight: root._rowHeight
    readonly property real searchHeight: _field.implicitHeight

    /** Enter in the search field, or a double click on a row. */
    signal accepted

    /** Puts the keyboard focus on the search field. */
    function focusSearch() {
        _field.forceActiveFocus(Qt.TabFocusReason);
    }

    readonly property real _u: Appearance.textGrowth
    readonly property real _rowHeight: Math.round(40 * root._u)
    readonly property real _headingHeight: Math.round(26 * root._u)

    /** The height of the item with `visibleRows` rows: what every step's body keeps, so the panel never resizes. */
    readonly property real fullHeight: _field.implicitHeight + Appearance.spacingXs + root.fullBoxHeight
    readonly property real fullBoxHeight: root.visibleRows * root._rowHeight + 2 * Appearance.spacingXxs

    implicitHeight: _field.implicitHeight + Appearance.spacingXs + root.boxHeight
    implicitWidth: Appearance.spacingXxl * 9

    // Up and Down the list; every other key is the field's.
    Keys.onPressed: event => {
        if (root.flow === null)
            return;
        if (event.key === Qt.Key_Down)
            root.flow.moveSelection(1);
        else if (event.key === Qt.Key_Up)
            root.flow.moveSelection(-1);
        else if (event.key === Qt.Key_PageDown)
            root.flow.moveSelection(root._page());
        else if (event.key === Qt.Key_PageUp)
            root.flow.moveSelection(-root._page());
        else
            return;
        event.accepted = true;
    }

    AuthField {
        id: _field
        anchors.top: parent.top
        anchors.left: parent.left
        anchors.right: parent.right
        frost: root.frost
        nested: root.nested
        maxLength: 64
        placeholder: I18n.tr("shell.ui.greeter.wizard.search")
        onTextChanged: if (root.flow !== null && root.flow.query !== text)
            root.flow.setQuery(text)
        onAccepted: root.accepted()
    }

    // The flow clears the search when a step opens: the field follows.
    Connections {
        target: root.flow
        ignoreUnknownSignals: true

        function onQueryChanged() {
            if (_field.text !== root.flow.query)
                _field.text = root.flow.query;
        }
        function onSelectedChanged() {
            root._reveal();
        }
        function onRowsChanged() {
            Qt.callLater(root._reveal);
        }
    }

    /** The rows a Page Up or Page Down moves over: the list's height, less one. */
    function _page(): int {
        return Math.max(1, Math.floor(_list.height / root._rowHeight) - 1);
    }

    // Brings the selected row into view.
    function _reveal() {
        if (root.flow === null)
            return;
        let rows = root.flow.rows;
        for (let i = 0; i < rows.length; i++) {
            if (rows[i].id === root.flow.selected) {
                _list.positionViewAtIndex(i, ListView.Contain);
                return;
            }
        }
    }

    FrostSurface {
        id: _box
        anchors.top: _field.bottom
        anchors.topMargin: Appearance.spacingXs
        anchors.left: parent.left
        anchors.right: parent.right
        height: root.boxHeight
        frost: root.frost
        nested: root.nested
        radius: Appearance.radiusMd
        tintAlpha: 0.3
        glassAlpha: 0.5

        ListView {
            id: _list
            anchors.fill: parent
            anchors.margins: Appearance.spacingXxs
            clip: true
            boundsBehavior: Flickable.StopAtBounds
            model: root.flow !== null ? root.flow.rows : []
            // The scroll bar's strip sits on the right and the rows stop short of it.
            rightMargin: Appearance.spacingXs

            delegate: Item {
                id: _row

                required property var modelData

                readonly property bool _selected: root.flow !== null && root.flow.selected === _row.modelData.id

                width: ListView.view.width - ListView.view.rightMargin
                height: (_row.modelData.heading !== "" ? root._headingHeight : 0) + root._rowHeight

                Text {
                    visible: _row.modelData.heading !== ""
                    x: Appearance.spacingSm
                    y: Appearance.spacingXxs
                    width: parent.width - 2 * Appearance.spacingSm
                    textFormat: Text.PlainText
                    elide: Text.ElideRight
                    text: _row.modelData.heading
                    color: Appearance.textSecondary
                    font.family: Appearance.fontFamilySmall
                    font.pixelSize: Appearance.fontSizeCaption
                    font.weight: Appearance.fontWeightSemibold
                }

                Rectangle {
                    id: _body
                    y: _row.modelData.heading !== "" ? root._headingHeight : 0
                    width: parent.width
                    height: root._rowHeight
                    radius: Appearance.radiusSm
                    color: _row._selected ? Appearance.accentAlpha(Appearance.darkMode ? 0.34 : 0.26)
                        : _hover.hovered ? Appearance.hoverOverlay : "transparent"

                    // Half the row at most: a zone's region and its offset from UTC fit beside its city.
                    Text {
                        id: _caption
                        anchors.right: parent.right
                        anchors.rightMargin: Appearance.spacingSm
                        anchors.verticalCenter: parent.verticalCenter
                        width: Math.min(implicitWidth, parent.width * 0.5)
                        horizontalAlignment: Text.AlignRight
                        textFormat: Text.PlainText
                        elide: Text.ElideRight
                        text: _row.modelData.caption
                        color: Appearance.textSecondary
                        font.family: Appearance.fontFamilySmall
                        font.pixelSize: Appearance.fontSizeCaption
                    }

                    Text {
                        anchors.left: parent.left
                        anchors.leftMargin: Appearance.spacingSm
                        anchors.right: _caption.text !== "" ? _caption.left : parent.right
                        anchors.rightMargin: Appearance.spacingSm
                        anchors.verticalCenter: parent.verticalCenter
                        textFormat: Text.PlainText
                        elide: Text.ElideRight
                        text: _row.modelData.label
                        color: Appearance.textPrimary
                        font.family: Appearance.fontFamily
                        font.pixelSize: Appearance.fontSizeBody
                        font.weight: _row._selected ? Appearance.fontWeightMedium : Appearance.fontWeightRegular
                    }

                    Accessible.role: Accessible.ListItem
                    Accessible.name: _row.modelData.label
                    Accessible.selected: _row._selected

                    HoverHandler {
                        id: _hover
                        cursorShape: Qt.PointingHandCursor
                    }
                    TapHandler {
                        gesturePolicy: TapHandler.ReleaseWithinBounds
                        onTapped: if (root.flow !== null)
                            root.flow.select(_row.modelData.id)
                        onDoubleTapped: {
                            if (root.flow === null)
                                return;
                            root.flow.select(_row.modelData.id);
                            root.accepted();
                        }
                    }
                }
            }
        }

        PopoutScrollBar {
            anchors.fill: _list
            flickable: _list
            hovered: _boxHover.hovered
            draggable: true
        }

        HoverHandler {
            id: _boxHover
        }

        // What the list says when it has no rows: waiting for the engine, or nothing matches.
        Text {
            anchors.centerIn: parent
            visible: root.flow !== null && root.flow.rows.length === 0 && root.flow.errorKey === ""
            textFormat: Text.PlainText
            text: root.flow !== null && root.flow.loading ? I18n.tr("shell.ui.greeter.wizard.loading")
                : I18n.tr("shell.ui.greeter.wizard.noMatch")
            color: Appearance.textSecondary
            font.family: Appearance.fontFamilySmall
            font.pixelSize: Appearance.fontSizeBody
        }
    }
}
