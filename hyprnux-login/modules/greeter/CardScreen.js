.pragma library

/**
 * Which screen shows the login card (`screen.card`). Pure: takes Hyprland's
 * monitors as plain data.
 */

/**
 * @param {string} mode "all" | "primary" | "pointer"
 * @param {Array<{name: string, id: number}>} monitors Hyprland's monitors
 * @param {string} focusedName name of the focused monitor ("" when unknown)
 * @param {Array<string>} [screenNames] the outputs Quickshell really has a
 *   screen for: a monitor Hyprland knows without one (hot-plug, an IPC event
 *   ahead of Quickshell) is never picked, or no window would show the card.
 *   Omitted: every monitor counts.
 * @returns {string} the output name that shows the card, or "" for every screen
 *   (also when no monitor is usable: never zero cards).
 */
function pick(mode, monitors, focusedName, screenNames) {
    if (mode !== "primary" && mode !== "pointer") return "";
    if (!Array.isArray(monitors)) return "";
    let usable = [];
    for (let i = 0; i < monitors.length; i++) {
        let m = monitors[i];
        if (!m || typeof m.name !== "string" || m.name === "") continue;
        if (Array.isArray(screenNames) && screenNames.indexOf(m.name) < 0) continue;
        usable.push(m);
    }
    if (usable.length === 0) return "";
    if (mode === "pointer" && typeof focusedName === "string") {
        for (let i = 0; i < usable.length; i++) {
            if (usable[i].name === focusedName) return focusedName;
        }
    }
    let best = usable[0];
    for (let i = 1; i < usable.length; i++) {
        if (usable[i].id < best.id) best = usable[i];
    }
    return best.name;
}
