pragma Singleton
import QtQuick

/**
 * The catalog's key as the text, for tests/tst_greeter_wizard_height.qml; once a test gives it a catalogue
 * (`catalog`, a locales/*.json parsed), that catalogue's text, the key for one it does not have
 * (tests/tst_greeter_wizard_texts.qml).
 */
QtObject {
    property var catalog: null

    function tr(key, args) {
        if (catalog === null)
            return key;
        let at = catalog;
        for (const part of key.split("."))
            at = at !== undefined && at !== null ? at[part] : undefined;
        return typeof at === "string" ? at : key;
    }
}
