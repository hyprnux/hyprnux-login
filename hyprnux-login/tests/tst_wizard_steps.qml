import QtQuick
import QtTest
import "../modules/greeter/wizard/WizardProtocol.mjs" as P
import "../modules/greeter/wizard/WizardSteps.mjs" as S

/**
 * modules/greeter/wizard/WizardSteps.mjs: the wizard's plan from a parsed
 * `status` (which settings are asked, confirmed, skipped or done, the
 * passphrase only when the disk needs it, the account always, the computer
 * name after it, the password alone while one is pending, `finish` once the
 * account is ready) and what the screen does with every reply.
 */
TestCase {
    name: "WizardSteps"

    readonly property var everything: {
        "language": "fr_FR.UTF-8", "keyboard": "fr", "timezone": "Europe/Paris", "hostname": "ws001",
        "name": "ada", "full_name": "Ada Admin"
    }

    // -- Helpers --

    /** A status the way the protocol parser hands it over (so the plan only ever sees real ones). */
    function status(fields) {
        const raw = Object.assign({ ok: true, phase: "fresh", user: null, applied: [] }, fields || {});
        const parsed = P.parseReply(JSON.stringify(raw), "status");
        verify(parsed.ok, "the test's own status must parse: " + JSON.stringify(raw));
        return parsed;
    }

    function states(plan) {
        return plan.steps.map((step) => step.id + ":" + step.state);
    }

    function step(plan, id) {
        return plan.steps.find((s) => s.id === id);
    }

    function engine(code) {
        return { ok: false, error: code, client: false };
    }

    function client(code) {
        return P.failure(code);
    }

    function react(op, result, busyBefore, lostCall) {
        const r = S.afterReply(op, result, busyBefore, lostCall);
        return r.action + "|" + r.key + "|" + r.busy;
    }

    /** What `react` returns for an action, the error whose string it shows ("" for none) and the busy count. */
    function out(action, code, busy) {
        return action + "|" + (code === "" ? "" : "shell.ui.greeter.wizard.error." + code) + "|" + busy;
    }

    // -- The plan: a fresh machine --

    function test_nothing_answered_asks_the_four_settings_and_the_account() {
        const plan = S.plan(status());
        compare(states(plan), ["language:ask", "keyboard:ask", "timezone:ask", "account:ask", "hostname:ask"]);
        compare(plan.current, "language");
        compare(plan.pending, ["language", "keyboard", "timezone", "account", "hostname"]);
        compare(plan.phase, "fresh");
        compare(plan.user, null);
        compare(step(plan, "account").name, "");
        compare(step(plan, "account").fullName, "");
        compare(step(plan, "account").nameLocked, false);
    }

    function test_the_passphrase_is_asked_only_when_the_disk_needs_it() {
        compare(states(S.plan(status({ disk: "needed" }))),
                ["language:ask", "keyboard:ask", "timezone:ask", "passphrase:ask", "account:ask", "hostname:ask"]);
        compare(states(S.plan(status({ disk: "not-needed" }))).indexOf("passphrase:ask"), -1);
        compare(states(S.plan(status())).indexOf("passphrase:ask"), -1, "no disk key at all");
    }

    function test_an_applied_passphrase_stays_in_the_list_as_done() {
        const plan = S.plan(status({ disk: "needed", applied: ["passphrase"] }));
        compare(step(plan, "passphrase").state, "done");
        // Once changed, the engine may stop reporting the disk as needing it: the step stays, done.
        compare(step(S.plan(status({ disk: "not-needed", applied: ["passphrase"] })), "passphrase").state, "done");
        compare(S.plan(status({ disk: "needed" })).steps.map((s) => s.id).indexOf("passphrase"), 3);
    }

    function test_the_passphrase_step_is_shown_exactly_when_the_engine_says_the_disk_is_needed() {
        // Only the engine's word `needed` shows it: any other word, or none, is no step (the engine asks the disk
        // itself, the greeter never guesses).
        for (const disk of ["not-needed", "", "Needed", "needed ", "yes", "true", true, 1, null, undefined]) {
            const plan = S.plan(Object.assign({}, status(), { disk: disk }));
            compare(plan.steps.map((s) => s.id).indexOf("passphrase"), -1, "disk " + JSON.stringify(disk));
        }
        const needed = S.plan(status({ disk: "needed" }));
        compare(needed.steps.map((s) => s.id).indexOf("passphrase"), 3);
        compare(needed.pending.indexOf("passphrase"), 3, "and it is walked");
    }

    function test_the_passphrase_step_has_no_state_that_lets_it_be_skipped() {
        // Asked until the engine recorded the change (`done`); never `skip` or `confirm`, whatever else was answered.
        for (const disk of ["needed", "not-needed"]) {
            for (const applied of [[], ["passphrase"], ["language", "keyboard", "timezone", "hostname"],
                                   ["language", "keyboard", "timezone", "hostname", "passphrase"]]) {
                for (const prefill of [undefined, everything]) {
                    const fields = { disk: disk, applied: applied };
                    if (prefill !== undefined) fields.prefill = prefill;
                    const plan = S.plan(status(fields));
                    const found = step(plan, "passphrase");
                    const label = JSON.stringify(fields);
                    if (found === undefined) {
                        verify(disk === "not-needed" && applied.indexOf("passphrase") < 0, label);
                        continue;
                    }
                    compare(found.state, applied.indexOf("passphrase") >= 0 ? "done" : "ask", label);
                    compare(plan.pending.indexOf("passphrase") >= 0, found.state === "ask", label);
                }
            }
        }
    }

    // -- The plan: what the install answered --

    function test_a_prefilled_setting_the_install_applied_is_skipped() {
        const plan = S.plan(status({ prefill: everything }));
        compare(states(plan), ["language:skip", "keyboard:skip", "timezone:skip", "account:ask", "hostname:skip"]);
        compare(plan.current, "account");
        compare(plan.pending, ["account"]);
        compare(step(plan, "language").value, "fr_FR.UTF-8");
    }

    function test_a_prefilled_setting_to_confirm_is_shown_filled_in() {
        const plan = S.plan(status({ prefill: everything, confirm: ["timezone"] }));
        compare(states(plan), ["language:skip", "keyboard:skip", "timezone:confirm", "account:ask", "hostname:skip"]);
        compare(step(plan, "timezone").value, "Europe/Paris");
        compare(plan.current, "timezone");
        compare(plan.pending, ["timezone", "account"]);
    }

    function test_every_setting_may_be_confirmed() {
        const plan = S.plan(status({ prefill: everything, confirm: ["hostname", "language", "keyboard", "timezone"] }));
        compare(states(plan), ["language:confirm", "keyboard:confirm", "timezone:confirm", "account:ask",
            "hostname:confirm"]);
        compare(plan.current, "language");
        compare(plan.pending, ["language", "keyboard", "timezone", "account", "hostname"]);
        compare(step(plan, "keyboard").value, "fr");
        compare(step(plan, "hostname").value, "ws001");
    }

    function test_a_setting_that_is_not_prefilled_is_asked_among_skipped_ones() {
        const plan = S.plan(status({ prefill: { language: "fr_FR.UTF-8", hostname: "ws001" } }));
        compare(states(plan), ["language:skip", "keyboard:ask", "timezone:ask", "account:ask", "hostname:skip"]);
        compare(plan.current, "keyboard");
        compare(step(plan, "keyboard").value, "");
    }

    function test_the_account_is_always_shown_prefilled_with_the_name_and_the_full_name() {
        let account = step(S.plan(status({ prefill: everything })), "account");
        compare(account.state, "ask");
        compare(account.name, "ada");
        compare(account.fullName, "Ada Admin");
        compare(account.nameLocked, false);
        account = step(S.plan(status({ prefill: { name: "ada" } })), "account");
        compare(account.name, "ada");
        compare(account.fullName, "");
        account = step(S.plan(status({ prefill: { full_name: "Ada Admin" } })), "account");
        compare(account.name, "");
        compare(account.fullName, "Ada Admin");
        // name and full_name never skip or confirm anything else.
        compare(states(S.plan(status({ prefill: { name: "ada", full_name: "Ada Admin" } }))),
                ["language:ask", "keyboard:ask", "timezone:ask", "account:ask", "hostname:ask"]);
    }

    // -- The plan: resuming --

    function test_a_step_already_applied_is_done() {
        const plan = S.plan(status({ applied: ["language", "keyboard"] }));
        compare(states(plan), ["language:done", "keyboard:done", "timezone:ask", "account:ask", "hostname:ask"]);
        compare(plan.current, "timezone");
        compare(plan.pending, ["timezone", "account", "hostname"]);
    }

    function test_applied_wins_over_the_prefill() {
        const plan = S.plan(status({ prefill: everything, confirm: ["language", "timezone"], applied: ["language"] }));
        compare(states(plan), ["language:done", "keyboard:skip", "timezone:confirm", "account:ask", "hostname:skip"]);
        compare(plan.current, "timezone");
    }

    function test_everything_applied_leaves_the_account() {
        const plan = S.plan(status({ applied: ["language", "keyboard", "timezone", "hostname"] }));
        compare(states(plan), ["language:done", "keyboard:done", "timezone:done", "account:ask", "hostname:done"]);
        compare(plan.current, "account");
        compare(plan.pending, ["account"]);
        const withDisk = S.plan(status({ disk: "needed", applied: ["language", "keyboard", "timezone", "hostname"] }));
        compare(withDisk.current, "passphrase");
    }

    function test_the_computer_name_is_asked_last_after_the_account() {
        compare(S.plan(status({ disk: "needed" })).pending,
                ["language", "keyboard", "timezone", "passphrase", "account", "hostname"]);
        // Applied or answered by the install, it is not walked: the account's card is the last one. Shown to be
        // confirmed, it is the last card, after the account's.
        const cases = [
            [{ applied: ["hostname"] }, "account"],
            [{ prefill: { hostname: "ws001" } }, "account"],
            [{ prefill: { hostname: "ws001" }, confirm: ["hostname"] }, "hostname"],
            [{ prefill: { hostname: "ws001" }, confirm: ["hostname"], applied: ["hostname"] }, "account"]
        ];
        for (const [fields, last] of cases) {
            const plan = S.plan(status(fields));
            compare(plan.pending[plan.pending.length - 1], last, JSON.stringify(fields));
            compare(plan.steps[plan.steps.length - 1].id, "hostname", "listed last: " + JSON.stringify(fields));
            compare(plan.pending.indexOf("account"), plan.pending.length - (last === "hostname" ? 2 : 1));
        }
    }

    function test_a_pending_password_asks_the_password_only_for_the_named_account() {
        const plan = S.plan(status({ phase: "pending-password", user: "ada", applied: ["language"],
            prefill: everything }));
        compare(plan.steps.length, 1);
        compare(plan.steps[0].id, "account");
        compare(plan.steps[0].state, "password");
        compare(plan.steps[0].name, "ada");
        compare(plan.steps[0].nameLocked, true);
        compare(plan.current, "account");
        compare(plan.pending, ["account"]);
        compare(plan.phase, "pending-password");
        compare(plan.user, "ada");
    }

    function test_the_name_shown_is_the_engines_not_the_prefill() {
        const plan = S.plan(status({ phase: "pending-password", user: "grace", prefill: { name: "ada" } }));
        compare(plan.steps[0].name, "grace");
    }

    function test_an_account_ready_leaves_finish_only() {
        const applied = ["language", "keyboard", "timezone", "hostname"];
        const plan = S.plan(status({ phase: "account-ready", user: "ada", applied: applied }));
        compare(states(plan), ["finish:ask"]);
        compare(plan.current, "finish");
        compare(plan.pending, ["finish"]);
        compare(plan.user, "ada");
    }

    function test_something_that_is_not_a_status_has_no_plan() {
        compare(S.plan(null), null);
        compare(S.plan(undefined), null);
        compare(S.plan("fresh"), null);
        compare(S.plan({}), null);
        compare(S.plan(client("timeout")), null);
        compare(S.plan(engine("busy")), null);
        compare(S.plan({ ok: true }), null);
        compare(S.plan({ ok: true, phase: "done" }), null);
    }

    function test_the_current_step_always_exists() {
        const done = P.STEPS.slice(0, 4);
        const cases = [status(), status({ prefill: everything }), status({ applied: done, disk: "needed" }),
                       status({ phase: "pending-password", user: "ada" }),
                       status({ phase: "account-ready", user: "ada" }),
                       status({ disk: "needed", applied: P.STEPS.slice() })];
        for (const parsed of cases) verify(S.plan(parsed).current !== "", JSON.stringify(parsed));
    }

    // -- What to do with a reply --

    function test_a_success_advances_whatever_the_operation_but_finish() {
        for (const op of P.OPERATIONS) {
            if (op === "finish") continue;
            compare(react(op, { ok: true }), out("advance", "", 0), op);
        }
    }

    function test_a_finished_first_boot_is_a_normal_login_with_nothing_more_to_ask() {
        compare(react("finish", { ok: true }), out("login", "", 0));
        compare(react("finish", { ok: true }, 1), out("login", "", 0), "and it ends a busy streak");
    }

    function test_an_internal_error_from_finish_asks_status_to_see_whether_it_closed() {
        compare(react("finish", engine("internal")), out("recheck", "", 0));
        compare(react("finish", engine("internal"), 1), out("recheck", "", 0));
        // Any other operation's internal error is the console, except the password's and the passphrase's (below).
        for (const op of P.OPERATIONS) {
            if (op !== "finish" && op !== "set_password" && op !== "change_passphrase")
                compare(react(op, engine("internal")), out("console", "internal", 0), op);
        }
    }

    function test_an_internal_error_from_set_password_means_the_account_was_removed_so_the_status_is_asked() {
        compare(react("set_password", engine("internal")), out("reload", "", 0));
        compare(react("set_password", engine("internal"), 1), out("reload", "", 0));
    }

    function test_an_engine_that_went_away_under_the_account_or_the_passphrase_is_asked_where_it_is() {
        for (const op of ["create_account", "set_password", "change_passphrase"]) {
            compare(react(op, client("timeout")), out("reload", "", 0), op);
            compare(react(op, client("invalid-reply")), out("reload", "", 0), op);
        }
        // Everywhere else the same failure is the console, and `status` itself getting none ends it.
        for (const op of ["status", "catalog", "apply", "finish"]) {
            compare(react(op, client("timeout")), out("console", "timeout", 0), op);
            compare(react(op, client("invalid-reply")), out("console", "invalid-reply", 0), op);
        }
    }

    function test_already_configured_is_a_normal_login_from_any_operation() {
        for (const op of P.OPERATIONS) compare(react(op, engine("already-configured")), out("login", "", 0), op);
        compare(react("status", engine("already-configured"), 1), out("login", "", 0), "and it ends a busy streak");
    }

    function test_busy_is_retried_once_then_given_up() {
        compare(react("status", engine("busy")), out("retry", "", 1));
        compare(react("status", engine("busy"), 0), out("retry", "", 1));
        compare(react("status", engine("busy"), 1), out("console", "busy", 2));
        compare(react("apply", engine("busy"), 5), out("console", "busy", 6));
        compare(react("apply", engine("busy"), -1), out("retry", "", 1));
        compare(react("apply", engine("busy"), "x"), out("retry", "", 1));
    }

    function test_busy_after_a_lost_call_is_waited_out_and_counts_nothing() {
        compare(react("status", engine("busy"), 0, true), out("wait", "", 0));
        compare(react("status", engine("busy"), 1, true), out("wait", "", 1), "the streak is left as it was");
        compare(react("status", engine("busy"), "x", true), out("wait", "", 0));
        compare(react("status", engine("busy"), 0, false), out("retry", "", 1), "no lost call: the usual once");
        compare(react("status", engine("busy"), 0, "yes"), out("retry", "", 1), "only true means a lost call");
        // Only `busy` is waited out: any other reply is what it always is.
        compare(react("status", { ok: true }, 0, true), out("advance", "", 0));
        compare(react("status", client("timeout"), 0, true), out("console", "timeout", 0));
        compare(react("status", engine("internal"), 0, true), out("console", "internal", 0));
    }

    function test_any_other_reply_ends_a_busy_streak() {
        compare(react("status", { ok: true }, 1), out("advance", "", 0));
        compare(react("status", engine("wrong-state"), 1), out("console", "wrong-state", 0));
        compare(react("apply", engine("wrong-state"), 1), out("reload", "", 0));
        compare(react("apply", engine("invalid-value"), 1), out("stay", "invalid-value", 0));
    }

    function test_a_wrong_state_reloads_the_status() {
        for (const op of ["catalog", "apply", "change_passphrase", "create_account", "set_password", "finish"])
            compare(react(op, engine("wrong-state")), out("reload", "", 0), op);
    }

    function test_a_wrong_state_to_status_itself_gives_up() {
        // Status is allowed in every phase: reloading it again would loop.
        compare(react("status", engine("wrong-state")), out("console", "wrong-state", 0));
    }

    function test_a_bad_value_stays_on_the_step() {
        for (const op of ["catalog", "apply", "change_passphrase", "create_account", "set_password"])
            compare(react(op, engine("invalid-value")), out("stay", "invalid-value", 0), op);
        for (const op of ["status", "finish"])
            compare(react(op, engine("invalid-value")), out("console", "invalid-value", 0), op);
    }

    function test_each_planned_code_stays_on_the_step_that_can_answer_it() {
        compare(react("create_account", engine("name-taken")), out("stay", "name-taken", 0));
        compare(react("set_password", engine("password-rejected")),
            out("stay", "password-rejected", 0));
        compare(react("change_passphrase", engine("wrong-passphrase")),
            out("stay", "wrong-passphrase", 0));
        compare(react("change_passphrase", engine("no-keyslot")), out("stay", "no-keyslot", 0));
    }

    function test_a_planned_code_from_an_operation_that_cannot_say_it_gives_up() {
        for (const op of ["status", "catalog", "apply", "set_password", "finish"])
            compare(react(op, engine("name-taken")).split("|")[0], "console", "name-taken " + op);
        for (const op of ["status", "catalog", "apply", "create_account", "finish"])
            compare(react(op, engine("password-rejected")).split("|")[0], "console", "password-rejected " + op);
        for (const op of ["status", "apply", "create_account", "set_password", "finish"]) {
            compare(react(op, engine("wrong-passphrase")).split("|")[0], "console", "wrong-passphrase " + op);
            compare(react(op, engine("no-keyslot")).split("|")[0], "console", "no-keyslot " + op);
        }
    }

    function test_an_internal_error_from_the_passphrase_stays_so_the_same_call_can_finish_it() {
        compare(react("change_passphrase", engine("internal")), out("stay", "internal", 0));
        compare(react("change_passphrase", engine("internal"), 1), out("stay", "internal", 0));
        for (const op of ["status", "catalog", "apply", "create_account"])
            compare(react(op, engine("internal")), out("console", "internal", 0), op);
    }

    function test_the_engine_failing_or_not_understanding_gives_up_to_the_console() {
        for (const op of P.OPERATIONS) {
            if (op !== "finish" && op !== "set_password" && op !== "change_passphrase")
                compare(react(op, engine("internal")), out("console", "internal", 0), op);
            compare(react(op, engine("invalid-request")), out("console", "invalid-request", 0), op);
            if (op === "create_account" || op === "set_password" || op === "change_passphrase") continue;
            compare(react(op, client("invalid-reply")), out("console", "invalid-reply", 0), op);
            compare(react(op, client("timeout")), out("console", "timeout", 0), op);
        }
    }

    function test_an_unknown_code_reads_as_internal_and_gives_up() {
        compare(react("apply", { ok: false, error: "bogus" }), out("console", "internal", 0));
        compare(react("apply", { ok: false, error: 5 }), out("console", "internal", 0));
        compare(react("apply", { ok: false }), out("console", "internal", 0));
    }

    function test_something_that_is_not_a_result_gives_up() {
        for (const bad of [null, undefined, "ok", 5, [], {}, { ok: "true" }])
            compare(react("apply", bad), out("console", "invalid-reply", 0), JSON.stringify(bad));
    }

    function test_only_stay_and_console_name_a_string() {
        for (const result of [{ ok: true }, engine("already-configured"), engine("wrong-state"), engine("busy")])
            compare(S.afterReply("apply", result, 0).key, "", JSON.stringify(result));
    }

    function test_the_actions_are_the_seven_the_screen_knows() {
        compare(Object.keys(S.ACTIONS).sort(),
                ["advance", "console", "login", "recheck", "reload", "retry", "stay", "wait"]);
        for (const name of Object.keys(S.ACTIONS)) compare(S.ACTIONS[name], name);
    }

    // -- The string keys --

    function test_every_code_has_a_key() {
        const keys = S.errorKeys();
        compare(Object.keys(keys).sort(), P.ENGINE_ERRORS.concat(P.CLIENT_ERRORS).sort());
        for (const code of Object.keys(keys)) compare(keys[code], "shell.ui.greeter.wizard.error." + code, code);
        compare(Object.keys(keys).length, 12);
    }

    function test_a_code_nobody_knows_has_the_internal_key() {
        for (const code of ["bogus", "", undefined, null, 5, "__proto__"])
            compare(S.errorKey(code), "shell.ui.greeter.wizard.error.internal", String(code));
    }
}
