import QtQuick

/** modules/greeter/GreeterRevealToggle.qml's outside, for the wizard's screens in tests/tst_greeter_wizard_texts.qml. */
Item {
    property bool shown: false
    property string label: ""
    signal toggled()
}
