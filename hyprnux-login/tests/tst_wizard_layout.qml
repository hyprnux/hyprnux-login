import QtQuick
import QtTest
import "../modules/greeter/wizard/WizardLayout.mjs" as Layout

/**
 * modules/greeter/wizard/WizardLayout.mjs: the first-boot wizard's panel never
 * reaches the power buttons under it. Its room is what the card has between the
 * clock column and the buttons (the greeter's gap included), its height is what
 * it wants held to that room, and nothing tightens while it fits.
 */
TestCase {
    id: testCase
    name: "WizardLayout"

    function readSource(path) {
        let xhr = new XMLHttpRequest();
        xhr.open("GET", Qt.resolvedUrl(path), false);
        xhr.send();
        return xhr.responseText;
    }

    // -- The room --

    function test_the_room_is_what_lies_between_the_clock_column_and_the_limit() {
        compare(Layout.maxHeight(604, 205, 240), 399, "1280x720: the card's bottom limit less its top");
        compare(Layout.maxHeight(1000, 400, 240), 600);
    }

    function test_the_room_never_falls_under_the_minimum() {
        compare(Layout.maxHeight(300, 200, 240), 240);
        compare(Layout.maxHeight(100, 200, 240), 240);
    }

    // -- The height --

    function test_a_panel_that_fits_keeps_its_height_and_nothing_is_tight() {
        compare(Layout.isCramped(444, 600), false);
        compare(Layout.isCramped(600, 600), false, "exactly the room fits");
        compare(Layout.panelHeight(444, 380, 600), 444);
        compare(Layout.panelHeight(600, 500, 600), 600);
        compare(Layout.verticalPad(26, false, 12), 26);
    }

    function test_a_panel_that_wants_too_much_is_held_to_the_room() {
        compare(Layout.isCramped(516, 399), true);
        compare(Layout.panelHeight(516, 420, 399), 399, "even tight it wants more: the room is the bound");
    }

    function test_a_panel_that_fits_once_tight_is_no_taller_than_that() {
        compare(Layout.panelHeight(450, 380, 400), 380, "no empty strip left at the bottom");
    }

    function test_the_height_never_exceeds_the_room_when_it_is_cramped_for_any_input() {
        for (let max = 240; max <= 1400; max += 37) {
            for (let natural = 200; natural <= 1500; natural += 53) {
                const h = Layout.panelHeight(natural, natural - 60, max);
                if (Layout.isCramped(natural, max)) verify(h <= max, "natural " + natural + " room " + max);
                else compare(h, natural);
            }
        }
    }

    function test_the_padding_only_tightens() {
        compare(Layout.verticalPad(26, true, 12), 12);
        compare(Layout.verticalPad(10, true, 12), 10, "a smaller padding is never widened");
    }

    // -- The account screen --

    function test_the_account_screens_heights_are_the_columns() {
        // 4 fields of 44, a 2-line error (34) and 4 gaps of 8; packed: 4 gaps of 4 and a 1-line error (20).
        const h = Layout.accountHeights(4, 44, 8, 4, 34, 20);
        compare(h.full, 4 * 44 + 34 + 4 * 8);
        compare(h.compact, 4 * 44 + 20 + 4 * 4);
        verify(h.compact < h.full);
        compare(Layout.accountHeights(3, 44, 8, 4, 34, 20).full, 3 * 44 + 34 + 3 * 8, "the name is shown, not asked");
    }

    function test_the_account_screen_packs_only_under_its_full_height() {
        compare(Layout.accountCompact(242, 242), false);
        compare(Layout.accountCompact(300, 242), false);
        compare(Layout.accountCompact(241, 242), true);
        compare(Layout.accountCompact(1e9, 242), false, "no room given: the usual height");
    }

    // -- The badge --

    function test_the_badge_constants_are_56_and_32() {
        compare(Layout.BADGE_SIZE, 56);
        compare(Layout.BADGE_MIN, 32);
    }

    function test_the_badge_is_full_size_with_no_shortage() {
        compare(Layout.badgeHeight(0, 56, 32), 56);
        compare(Layout.badgeHeight(-10, 56, 32), 56, "a negative shortage is none");
    }

    function test_the_badge_shrinks_by_exactly_the_shortage() {
        compare(Layout.badgeHeight(10, 56, 32), 46);
        compare(Layout.badgeHeight(23, 56, 32), 33);
    }

    function test_the_badge_stops_at_its_minimum() {
        compare(Layout.badgeHeight(24, 56, 32), 32);
        compare(Layout.badgeHeight(500, 56, 32), 32);
    }

    function test_the_body_keeps_its_height_while_the_badge_can_still_give_way() {
        compare(Layout.bodyHeight(242, 0, 56, 32), 242);
        compare(Layout.bodyHeight(242, 24, 56, 32), 242, "the badge took all of it");
    }

    function test_the_body_takes_the_rest_once_the_badge_is_at_its_floor() {
        compare(Layout.bodyHeight(242, 30, 56, 32), 236);
        compare(Layout.bodyHeight(242, 100, 56, 32), 166);
        compare(Layout.bodyHeight(242, 1000, 56, 32), 0, "never negative");
    }

    function test_the_badge_and_the_body_together_take_the_whole_shortage() {
        for (let shortage = 0; shortage <= 120; shortage += 7) {
            const taken = (56 - Layout.badgeHeight(shortage, 56, 32))
                + (242 - Layout.bodyHeight(242, shortage, 56, 32));
            compare(taken, shortage, "shortage " + shortage);
        }
    }

    // -- Scrolling a field into view --

    function test_a_visible_item_does_not_scroll() {
        compare(Layout.revealY(60, 44, 40, 100), 40);
        compare(Layout.revealY(40, 44, 40, 100), 40, "flush with the top");
        compare(Layout.revealY(96, 44, 40, 100), 40, "flush with the bottom");
    }

    function test_an_item_above_the_view_scrolls_up_to_it() {
        compare(Layout.revealY(10, 44, 40, 100), 10);
    }

    function test_an_item_below_the_view_scrolls_down_just_enough() {
        compare(Layout.revealY(120, 44, 40, 100), 64);
    }

    // -- The sources use it --

    function test_the_card_gives_the_wizard_its_room_through_the_helper() {
        const card = readSource("../modules/greeter/GreeterCard.qml");
        verify(/maxHeight: WizardLayout\.maxHeight\(root\._bottomLimit, root\._belowClock,/.test(card));
        verify(/_bottomLimit: root\._floor - Appearance\.spacingXl/.test(card),
            "the limit keeps the gap above the power buttons");
    }

    function test_the_panel_height_is_always_bound_by_the_room() {
        const wizard = readSource("../modules/greeter/GreeterWizard.qml");
        verify(/WizardLayout\.panelHeight\(root\._natural, root\._tightNatural, root\.maxHeight\)/.test(wizard));
        verify(!/height: .*_main\.implicitHeight/.test(wizard), "the height is not read back from the layout");
    }
}
