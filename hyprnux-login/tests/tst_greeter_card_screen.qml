import QtQuick
import QtTest
import "../modules/greeter/CardScreen.js" as CardScreen

/** modules/greeter/CardScreen.js: which output shows the login card. */
TestCase {
    name: "CardScreen"

    property var mons: [{ name: "DP-2", id: 1 }, { name: "eDP-1", id: 0 }, { name: "HDMI-A-1", id: 2 }]

    function test_all_shows_everywhere() {
        compare(CardScreen.pick("all", mons, "DP-2"), "");
        compare(CardScreen.pick("all", [], ""), "");
    }

    function test_primary_is_the_lowest_id_whatever_the_order() {
        compare(CardScreen.pick("primary", mons, "HDMI-A-1"), "eDP-1");
        compare(CardScreen.pick("primary", [{ name: "b", id: 5 }, { name: "a", id: 3 }, { name: "c", id: 9 }], ""), "a");
    }

    function test_pointer_follows_the_focused_monitor() {
        compare(CardScreen.pick("pointer", mons, "HDMI-A-1"), "HDMI-A-1");
        compare(CardScreen.pick("pointer", mons, "DP-2"), "DP-2");
    }

    function test_pointer_without_a_usable_focus_acts_as_primary() {
        compare(CardScreen.pick("pointer", mons, ""), "eDP-1");
        compare(CardScreen.pick("pointer", mons, "GONE-1"), "eDP-1");
        compare(CardScreen.pick("pointer", mons, undefined), "eDP-1");
        compare(CardScreen.pick("pointer", mons, null), "eDP-1");
    }

    function test_no_monitors_means_every_screen() {
        compare(CardScreen.pick("primary", [], "x"), "");
        compare(CardScreen.pick("pointer", [], "x"), "");
        compare(CardScreen.pick("primary", null, ""), "");
        compare(CardScreen.pick("pointer", undefined, ""), "");
    }

    function test_an_unknown_mode_means_every_screen() {
        compare(CardScreen.pick("bogus", mons, "DP-2"), "");
    }

    function test_a_single_monitor() {
        compare(CardScreen.pick("primary", [{ name: "eDP-1", id: 0 }], ""), "eDP-1");
        compare(CardScreen.pick("pointer", [{ name: "eDP-1", id: 0 }], "eDP-1"), "eDP-1");
    }

    // -- Only outputs Quickshell has a screen for --

    function test_a_monitor_without_a_screen_is_never_picked() {
        // eDP-1 has the lowest id but Quickshell has no screen for it yet.
        compare(CardScreen.pick("primary", mons, "", ["DP-2", "HDMI-A-1"]), "DP-2");
        compare(CardScreen.pick("pointer", mons, "eDP-1", ["DP-2", "HDMI-A-1"]), "DP-2");
        compare(CardScreen.pick("pointer", mons, "HDMI-A-1", ["DP-2", "HDMI-A-1"]), "HDMI-A-1");
    }

    function test_no_monitor_with_a_screen_means_every_screen() {
        compare(CardScreen.pick("primary", mons, "", ["OTHER-1"]), "");
        compare(CardScreen.pick("pointer", mons, "DP-2", []), "");
    }

    function test_all_screens_known_changes_nothing() {
        compare(CardScreen.pick("primary", mons, "", ["DP-2", "eDP-1", "HDMI-A-1"]), "eDP-1");
        compare(CardScreen.pick("all", mons, "", ["DP-2"]), "");
    }
}
