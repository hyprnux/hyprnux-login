/**
 * How tall the first-boot wizard's panel may be, and how its parts give way
 * when the screen is short. Pure: numbers in, numbers out (px), no QML.
 *
 * The panel must never reach the greeter's power buttons or any other chrome
 * under it: its height is the smaller of what it wants (`natural`) and the room
 * the card has between the clock column and the buttons (`maxHeight`). When it
 * wants more than that (`cramped`), its padding and the gaps between its parts
 * tighten, then the badge and the body shrink (lists by rows, the account
 * screen by packing its fields and, last, a scroll). Nothing changes while the
 * panel fits.
 */

/**
 * The step's round icon badge, px before the greeter's text scale: its size
 * when there is room, and the least it shrinks to.
 */
export const BADGE_SIZE = 56;
export const BADGE_MIN = 32;

/**
 * The room the panel has: from `top` (under the clock column) down to `bottomLimit` (above the
 * power buttons, with the greeter's gap), never under `minimum`.
 */
export function maxHeight(bottomLimit, top, minimum) {
    return Math.max(minimum, bottomLimit - top);
}

/** The panel wants more than it may have. */
export function isCramped(natural, max) {
    return natural > max;
}

/**
 * The panel's height: what it wants (`natural`) when that fits `max`; else what it wants with the
 * padding and the gaps at their tightest (`tight`), and never more than `max`.
 */
export function panelHeight(natural, tight, max) {
    return natural <= max ? natural : Math.min(tight, max);
}

/** The panel's top and bottom padding: tightened (never widened) while it is cramped. */
export function verticalPad(pad, cramped, tightPad) {
    return cramped ? Math.min(pad, tightPad) : pad;
}

/**
 * The account screen's heights: `full` (the usual spacing and a two-line error line) and `compact`
 * (tight spacing, a one-line error line). `fields` is how many rows of `fieldHeight` it has (4 for
 * a new account, 3 when the name is shown, not asked); one error line sits under them.
 */
export function accountHeights(fields, fieldHeight, gap, tightGap, errorHeight, tightErrorHeight) {
    return {
        full: fields * fieldHeight + errorHeight + fields * gap,
        compact: fields * fieldHeight + tightErrorHeight + fields * tightGap
    };
}

/** The account screen is compact when the room it has is under its full height. */
export function accountCompact(room, full) {
    return room < full;
}

/**
 * The badge's height when the panel is `shortage` px too tall even at its tightest: the badge gives
 * way first, by exactly the shortage, never under `min` (`size` and `min` already scaled).
 */
export function badgeHeight(shortage, size, min) {
    return size - Math.min(Math.max(0, shortage), size - min);
}

/**
 * The body's height: what it wants (`natural`) less what the badge could not give. Never negative,
 * and it is not floored at a minimum: the panel's bound comes first, the body scrolls.
 */
export function bodyHeight(natural, shortage, size, min) {
    return Math.max(0, natural - Math.max(0, shortage - (size - min)));
}

/**
 * The scroll position that brings an item (`itemY`, `itemHeight`, in the content's coordinates) into a
 * view of `viewHeight` scrolled to `contentY`: unchanged when it is visible, else the least move.
 */
export function revealY(itemY, itemHeight, contentY, viewHeight) {
    if (itemY < contentY) return itemY;
    if (itemY + itemHeight > contentY + viewHeight) return itemY + itemHeight - viewHeight;
    return contentY;
}
