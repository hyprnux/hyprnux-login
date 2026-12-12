#!/usr/bin/env python3
"""greeter_files.py: comments go, strings stay whole, and a
Loader whose source is built at run time fails the list instead of leaving
a file out; the login's own files are told from the shell's, and a shell file the shell does not
guarantee (greeter-export.files) fails the list; every import of the installed tree resolves inside it
(it was test_packaged_imports.py's, in hyprnux-shell). Run by tests/run.sh."""
import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import greeter_files as g  # noqa: E402


class StripComments(unittest.TestCase):
    def test_a_slash_pair_in_a_string_is_not_a_comment(self):
        code = 'source: "file://" + root.path + "/x.qml" // a comment\n'
        self.assertEqual(g._strip_comments(code), 'source: "file://" + root.path + "/x.qml" \n')
        self.assertEqual(g._strip_comments("let u = 'http://a/b.svg'; // c"), "let u = 'http://a/b.svg'; ")
        self.assertEqual(g._strip_comments('let t = `a // b`;'), 'let t = `a // b`;')

    def test_comments_go_and_lines_stay(self):
        code = 'a /* one\ntwo */ b // three\nc "es\\"c // aped" d\n'
        out = g._strip_comments(code)
        self.assertEqual(out, 'a \n b \nc "es\\"c // aped" d\n')
        self.assertEqual(out.count("\n"), code.count("\n"), "line numbers kept")

    def test_a_quote_in_a_comment_opens_no_string(self):
        self.assertEqual(g._strip_comments("// it's\nx \"y.qml\"\n"), '\nx "y.qml"\n')


class LoaderSources(unittest.TestCase):
    def test_the_loader_s_own_source_only(self):
        code = 'Loader {\n    source: Qt.resolvedUrl("A.qml")\n    Image { source: root.icon }\n}\nImage { source: root.other }\n'
        self.assertEqual(g._loader_sources(code), [(2, 'Qt.resolvedUrl("A.qml")')])
        self.assertEqual(g._loader_sources('Loader { source: "B.qml" }'), [(1, '"B.qml"')])
        self.assertEqual(g._loader_sources("FontLoader {\n    source: root.font\n}\n"), [], "not a Loader")
        self.assertEqual(g._loader_sources("LazyLoader {\n    source: root.page\n}\n"), [(2, "root.page")], "the login screen's own loader")
        self.assertEqual(g._loader_sources('Loader {\n    sourceComponent: _c\n}\n'), [])

    def test_what_can_be_followed(self):
        for ok in ['Qt.resolvedUrl("A.qml")', 'cond ? "A.qml" : "B.qml"', '""', "''", '""; active: x', '"a.qml" }']:
            self.assertTrue(g._followable(g._expression(ok)), ok)
        for built in ["root.page", 'Qt.resolvedUrl(root.name + ".qml")', '"pages/" + id', "Qt.resolvedUrl(path)",
                      'cond ? "A.qml" : root.page', 'a ? "A.qml" : b ? "B.qml" : root.page']:
            self.assertFalse(g._followable(g._expression(built)), built)


class TheWizardFiles(unittest.TestCase):
    def test_the_wizards_files_are_reached_from_the_login_screen_itself(self):
        # No extra roots: greeter.qml imports GreeterRoot, which imports the context, which uses the wizard.
        listed = g.closure()
        for path in ("modules/greeter/GreeterWizard.qml", "modules/greeter/GreeterWizardBody.qml",
                     "modules/greeter/GreeterWizardList.qml", "modules/greeter/GreeterWizardPassphrase.qml",
                     "modules/greeter/wizard/WizardFlow.qml", "modules/greeter/wizard/WizardClient.qml",
                     "modules/greeter/wizard/WizardSteps.mjs", "modules/greeter/wizard/WizardProtocol.mjs",
                     "modules/greeter/wizard/WizardLists.mjs", "modules/greeter/wizard/WizardLayout.mjs",
                     "services/i18n/locale.mjs"):
            self.assertIn(path, listed)

    def test_the_closure_does_not_depend_on_a_hand_kept_list(self):
        self.assertFalse(hasattr(g, "EXTRA_ROOTS"))


class TheShellsGreeter(unittest.TestCase):
    def test_no_loader_of_the_login_screen_is_built_at_run_time(self):
        dynamic = []
        g.closure(dynamic=dynamic)
        self.assertEqual(dynamic, [])

    def test_no_glass_table_is_in_the_list(self):
        # The login card's glass ships in hyprnux-glass, not with the login screen's files.
        self.assertFalse([p for p in g.closure() if p.endswith(".lua")])


class TheTwoSides(unittest.TestCase):
    def test_the_login_screens_own_files_are_told_from_the_shells(self):
        for own in ("greeter.qml", "modules/greeter", "modules/greeter/GreeterRoot.qml", "modules/greeter/wizard/WizardFlow.qml"):
            self.assertTrue(g.owned(own), own)
        for borrowed in ("components/auth/AuthField.qml", "services/Config.qml", "modules/greeterx/A.qml", "modules/lockscreen/Lockscreen.qml",
                         "greeter.qml.bak", "locales/en.json"):
            self.assertFalse(g.owned(borrowed), borrowed)

    def test_every_shell_file_of_the_list_is_one_the_shell_guarantees(self):
        self.assertIsNotNone(g.guaranteed(), f"{g.SHELL} has no {g.EXPORT}")
        self.assertEqual(g.unguaranteed(g.closure()), [])

    def test_a_shell_file_that_is_not_guaranteed_is_reported(self):
        self.assertEqual(g.unguaranteed(["greeter.qml", "modules/greeter/GreeterRoot.qml", "services/NotGuaranteed.qml"]),
                         ["services/NotGuaranteed.qml"])

    def test_the_list_holds_the_login_screens_files_and_the_shells(self):
        listed = g.closure()
        self.assertIn("greeter.qml", listed)
        self.assertTrue([p for p in listed if g.owned(p)] and [p for p in listed if not g.owned(p)])


class TheInstalledTree(unittest.TestCase):
    """Every relative import of what the package installs (greeter.files) resolves inside it."""

    @staticmethod
    def unresolved(shipped):
        folders = {os.path.dirname(p) for p in shipped}
        folders |= {f for d in list(folders) for f in [d[:i] for i, c in enumerate(d) if c == "/"]}
        out = []
        for rel in sorted(shipped):
            if not rel.endswith((".qml", ".js", ".mjs")):
                continue
            with open(g.where(rel), encoding="utf-8") as f:
                code = g._strip_comments(f.read())
            here = os.path.dirname(rel)
            found = [(m, m.group(1), True) for m in g.IMPORT.finditer(code)]
            found += [(m, m.group(1) or m.group(2), False) for m in g.ES_IMPORT.finditer(code)]
            found += [(m, m.group(1), True) for m in g.RESOLVED.finditer(code)]
            for m, spec, folder_ok in found:
                if not spec or spec.startswith("/") or ":" in spec:
                    continue
                target = os.path.normpath(os.path.join(here, spec))
                if target in shipped or (folder_ok and target in folders):
                    continue
                line = code.count("\n", 0, m.start(1) if m.group(1) else m.start(2)) + 1
                out.append(f"{rel}:{line}: {spec} -> {target}")
        return sorted(set(out))

    def test_the_list_is_a_plain_sorted_list(self):
        with open(g.LIST, encoding="utf-8") as f:
            lines = f.read().split("\n")
        self.assertEqual(lines[-1], "", "ends with a newline")
        lines = lines[:-1]
        self.assertEqual(lines, sorted(lines))
        for p in lines:
            self.assertTrue(p and not p.startswith(("/", "#")) and ".." not in p and not any(c in p for c in "*?["), repr(p))

    def test_every_import_resolves_inside_the_list(self):
        with open(g.LIST, encoding="utf-8") as f:
            shipped = {p for p in f.read().split("\n") if p}
        bad = self.unresolved(shipped)
        if bad:
            self.fail("hyprnux-login (greeter.files): imports of files it does not install:\n  " + "\n  ".join(bad))


if __name__ == "__main__":
    unittest.main()
