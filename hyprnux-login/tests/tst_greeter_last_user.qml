import QtQuick
import QtTest
import "../modules/greeter/LastUser.js" as LastUser

/**
 * modules/greeter/LastUser.js: what `last-user` may select
 * (docs/hyprnux-login.md, « What it may write ») and what the greeter writes back.
 */
TestCase {
    name: "GreeterLastUser"

    readonly property var shown: [{ name: "jane" }, { name: "bob-2" }, { name: "_svc$" }]

    function test_a_shown_user_is_accepted_with_or_without_the_newline() {
        compare(LastUser.validate("jane\n", shown), "jane");
        compare(LastUser.validate("jane", shown), "jane");
        compare(LastUser.validate("jane\r\n", shown), "jane");
    }

    function test_accounts_with_dash_underscore_digit_and_dollar_are_accepted() {
        compare(LastUser.validate("bob-2\n", shown), "bob-2");
        compare(LastUser.validate("_svc$\n", shown), "_svc$");
    }

    function test_a_user_who_is_not_shown_is_ignored() {
        compare(LastUser.validate("root\n", shown), null);
        compare(LastUser.validate("alice\n", shown), null);
    }

    function test_names_failing_the_regex_are_ignored_even_when_shown() {
        let odd = [{ name: "Jane" }, { name: "1st" }, { name: "a b" }, { name: "a\nb" }];
        compare(LastUser.validate("Jane\n", odd), null);
        compare(LastUser.validate("1st\n", odd), null);
        compare(LastUser.validate("a b\n", odd), null);
        compare(LastUser.validate("a\nb\n", odd), null);
    }

    function test_more_than_one_line_is_ignored() {
        compare(LastUser.validate("jane\nbob-2\n", shown), null);
        compare(LastUser.validate("jane\n\n", shown), null);
    }

    function test_names_over_32_characters_are_ignored() {
        let ok = "a".repeat(32);
        let long = "a".repeat(33);
        compare(LastUser.validate(ok + "\n", [{ name: ok }]), ok);
        compare(LastUser.validate(long + "\n", [{ name: long }]), null);
    }

    function test_empty_and_non_string_content_is_ignored() {
        compare(LastUser.validate("", shown), null);
        compare(LastUser.validate("\n", shown), null);
        compare(LastUser.validate(undefined, shown), null);
        compare(LastUser.validate(null, shown), null);
        compare(LastUser.validate(5, shown), null);
    }

    function test_path_like_and_option_like_content_is_ignored() {
        compare(LastUser.validate("../jane\n", shown), null);
        compare(LastUser.validate("-jane\n", shown), null);
        compare(LastUser.validate("jane/\n", shown), null);
    }

    function test_an_empty_list_accepts_nothing() {
        compare(LastUser.validate("jane\n", []), null);
    }

    function test_serialize_writes_the_name_and_a_newline_for_a_shown_user() {
        compare(LastUser.serialize("jane", shown), "jane\n");
    }

    function test_serialize_refuses_what_would_not_validate_on_read() {
        compare(LastUser.serialize("alice", shown), null);
        compare(LastUser.serialize("", shown), null);
        compare(LastUser.serialize("jane\nx", shown), null);
        compare(LastUser.serialize("root", shown), null);
    }
}
