import QtQuick
import Quickshell

/**
 * Everything the login screen creates once greeter.json checked out: the
 * shared GreeterContext and one GreeterScreen per monitor. greeter.qml loads
 * this file by URL only after its checks and sets `config` (windows cannot
 * exist before the checks; they cannot exist without a compositor either,
 * so a windowless run still reaches its exit code).
 */
Scope {
    id: root

    /** GreeterConfig.parse()'s config; nothing exists until it is set. */
    property var config: null

    LazyLoader {
        active: root.config !== null

        Scope {
            GreeterContext {
                id: _context
                config: root.config
            }

            Variants {
                model: Quickshell.screens

                GreeterScreen {
                    context: _context
                }
            }
        }
    }
}
