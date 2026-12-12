import QtQuick
import QtTest
import "../modules/greeter/UserList.js" as UserList

/**
 * modules/greeter/UserList.js: the shown users (docs/hyprnux-login.md, « `greeter.json` »), avatar
 * lookup, initials and the avatar row's stepping.
 */
TestCase {
    name: "GreeterUserList"

    readonly property string shells: "# comment\n/bin/bash\n/usr/bin/zsh\n\n/usr/bin/nologin\n/usr/bin/git-shell\n/usr/bin/false\n"

    function passwd(lines) { return lines.join("\n") + "\n"; }

    function test_a_normal_account_is_shown() {
        let r = UserList.parse(passwd(["jane:x:1000:1000:Jane Doe,,,:/home/jane:/bin/bash"]), shells, 1000, 60000);
        compare(r.length, 1);
        compare(r[0].name, "jane");
        compare(r[0].uid, 1000);
        compare(r[0].shell, "/bin/bash");
        compare(r[0].displayName, "Jane Doe");
    }

    function test_uid_bounds_are_inclusive() {
        let text = passwd([
            "low:x:999:999::/home/low:/bin/bash",
            "min:x:1000:1000::/home/min:/bin/bash",
            "max:x:60000:60000::/home/max:/bin/bash",
            "high:x:60001:60001::/home/high:/bin/bash"
        ]);
        compare(UserList.parse(text, shells, 1000, 60000).map(u => u.name), ["max", "min"]);
    }

    function test_uid_range_comes_from_the_arguments() {
        let text = passwd(["a:x:500:500::/home/a:/bin/bash", "b:x:1000:1000::/home/b:/bin/bash"]);
        compare(UserList.parse(text, shells, 500, 600).map(u => u.name), ["a"]);
    }

    function test_a_shell_missing_from_etc_shells_hides_the_account() {
        let text = passwd(["a:x:1000:1000::/home/a:/bin/fish"]);
        compare(UserList.parse(text, shells, 1000, 60000).length, 0);
    }

    function test_nologin_false_and_git_shell_hide_the_account_even_when_listed() {
        let text = passwd([
            "a:x:1000:1000::/h:/usr/bin/nologin",
            "b:x:1001:1001::/h:/usr/bin/false",
            "c:x:1002:1002::/h:/usr/bin/git-shell"
        ]);
        compare(UserList.parse(text, shells, 1000, 60000).length, 0);
    }

    function test_the_basename_rule_catches_other_paths_of_a_denied_shell() {
        let listed = shells + "/sbin/nologin\n";
        let text = passwd(["a:x:1000:1000::/h:/sbin/nologin"]);
        compare(UserList.parse(text, listed, 1000, 60000).length, 0);
    }

    function test_display_name_is_gecos_first_field_else_the_name() {
        compare(UserList.displayName("jane", "Jane Doe,Room 4,555,555"), "Jane Doe");
        compare(UserList.displayName("jane", ""), "jane");
        compare(UserList.displayName("jane", ",Room 4"), "jane");
        compare(UserList.displayName("jane", undefined), "jane");
    }

    function test_the_list_is_sorted_by_display_name() {
        let text = passwd([
            "zed:x:1000:1000:Adam Zed:/h:/bin/bash",
            "amy:x:1001:1001:Zoe Amy:/h:/bin/bash",
            "bob:x:1002:1002::/h:/bin/bash"
        ]);
        compare(UserList.parse(text, shells, 1000, 60000).map(u => u.displayName), ["Adam Zed", "bob", "Zoe Amy"]);
    }

    function test_malformed_lines_are_skipped() {
        let text = passwd(["", "short:x:1000", "nouid:x:abc:1000::/h:/bin/bash", ":x:1000:1000::/h:/bin/bash", "ok:x:1001:1001::/h:/bin/bash"]);
        compare(UserList.parse(text, shells, 1000, 60000).map(u => u.name), ["ok"]);
    }

    function test_empty_input_gives_no_users() {
        compare(UserList.parse("", "", 1000, 60000), []);
        compare(UserList.parse(undefined, undefined, 1000, 60000), []);
    }

    function test_etc_shells_comments_and_blanks_are_dropped() {
        let set = UserList.parseShells("# no\n\n  /bin/sh  \n#/bin/hidden\n");
        verify(set["/bin/sh"]);
        verify(!set["/bin/hidden"]);
        verify(!set["# no"]);
    }

    function test_avatar_path_only_answers_for_own_keys() {
        let avatars = { jane: "/run/hyprnux-login/avatars/jane" };
        compare(UserList.avatarPath(avatars, "jane"), "/run/hyprnux-login/avatars/jane");
        compare(UserList.avatarPath(avatars, "bob"), "");
        compare(UserList.avatarPath(avatars, "constructor"), "");
        compare(UserList.avatarPath(avatars, "toString"), "");
        compare(UserList.avatarPath(avatars, "__proto__"), "");
        compare(UserList.avatarPath(null, "jane"), "");
        compare(UserList.avatarPath({ a: 5 }, "a"), "");
    }

    function test_initials() {
        compare(UserList.initials("Jane Doe"), "JD");
        compare(UserList.initials("jane"), "J");
        compare(UserList.initials("Jane Q. Doe"), "JQ");
        compare(UserList.initials("  élodie   dupont "), "ÉD");
        compare(UserList.initials(""), "");
        compare(UserList.initials(undefined), "");
        compare(UserList.initials("\uD83D\uDE00 smile"), "\uD83D\uDE00S");
    }

    function test_step_clamps_at_both_ends() {
        compare(UserList.step(3, 0, -1), 0);
        compare(UserList.step(3, 2, 1), 2);
        compare(UserList.step(3, 0, 1), 1);
        compare(UserList.step(3, 2, -1), 1);
        compare(UserList.step(3, 1, 5), 2);
        compare(UserList.step(0, 0, 1), -1);
    }

    function test_hidden_accounts_are_left_out_of_the_list() {
        let passwd = "alice:x:1000:1000:Alice:/home/alice:/bin/bash\nbob:x:1001:1001:Bob:/home/bob:/bin/bash\n";
        let users = UserList.parse(passwd, shells, 1000, 60000, ["bob"]);
        compare(users.length, 1);
        compare(users[0].name, "alice");
        compare(UserList.parse(passwd, shells, 1000, 60000, undefined).length, 2, "no list hides nothing");
        compare(UserList.parse(passwd, shells, 1000, 60000, ["constructor", "__proto__"]).length, 2);
    }
}
