pragma Singleton
import QtQuick

/** Test stub of services/I18n.qml for the login's context: a string is its key, the C locale, no catalogue. */
QtObject {
    property string sessionLocale: ""
    readonly property string language: "en"
    readonly property var catalogTags: ["en"]
    readonly property var locale: Qt.locale("C")

    function tr(key, args) {
        return key;
    }

    function has(key) {
        return false;
    }
}
