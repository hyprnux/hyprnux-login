pragma Singleton
import QtQuick

/** Test stub of services/HyprlandData.qml: dispatch() only records what it was given. */
QtObject {
    property var dispatched: []

    function dispatch(request) {
        dispatched = dispatched.concat([request]);
    }
}
