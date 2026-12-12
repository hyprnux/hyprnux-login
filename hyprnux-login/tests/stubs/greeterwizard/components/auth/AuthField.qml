import QtQuick

/**
 * components/auth/AuthField.qml's outside, for the wizard's screens in tests/tst_greeter_wizard_texts.qml: what they
 * set on it, and a field's height (44 px, the real one's at textGrowth 1).
 */
Item {
    property bool secret: false
    property bool clipboard: true
    property int maxLength: 32767
    property Item frost: null
    property bool nested: false
    property bool failed: false
    property string placeholder: ""
    property string text: ""
    signal accepted()
    implicitHeight: 44
}
