"""python -m unittest tools/check_test.py: what must hold about accepted weaknesses in libraries, and which checks run when."""
import datetime, importlib.util, unittest
from pathlib import Path

spec = importlib.util.spec_from_file_location("check", Path(__file__).with_name("check.py"))
check = importlib.util.module_from_spec(spec)
spec.loader.exec_module(check)

LAST = datetime.date(2027, 1, 10)
ONE = dict.fromkeys(("owner", "approved", "fixed_in", "problem", "constraints", "exposure", "reason", "remedy"), "x") | {
    "id": "A-1", "package": "bus", "version": "5.0.0", "review_by": LAST, "releases": ["v1.2.0"]}


def problems(exception=ONE, ignored=(("A-1", "2027-01-10"),), locked=("5.0.0",), today=LAST, tag=None):
    return check.exception_problems([exception] if exception else [], dict(ignored), {"bus": set(locked)}, today, tag)


class Exceptions(unittest.TestCase):
    def test_holds_to_the_end_of_its_last_day(self):
        self.assertEqual(problems(), [])
        self.assertIn("ended on 2027-01-10", problems(today=LAST + datetime.timedelta(1))[0])

    def test_covers_one_notice_and_one_version(self):
        self.assertIn("A-2 is in only one", problems(ignored=(("A-1", "2027-01-10"), ("A-2", "2027-01-10")))[0])
        self.assertIn("deny.toml says", problems(ignored=(("A-1", None),))[0])
        self.assertIn("A-1 is in only one", problems(exception=None)[0])
        self.assertIn("does not cover", problems(locked=("5.0.0", "4.0.0"))[0])
        self.assertIn("no such library", problems(locked=())[0])

    def test_covers_only_the_releases_it_names(self):
        self.assertEqual(problems(tag="v1.2.0"), [])
        self.assertIn("decide again", problems(tag="v1.2.1")[0])

    def test_says_everything(self):
        self.assertIn("does not say reason", problems(ONE | {"reason": ""})[0])

    def test_which_versions_fit(self):
        for new, old, fit in (("5.19.1", "5.19.0", True), ("6.9.0", "5.19.0", False), ("0.4.9", "0.4.2", True), ("0.5.0", "0.4.2", False), ("5.1.0", "5.19.0", False)):
            self.assertEqual(check.fits(new, old), fit, (new, old))


class Selection(unittest.TestCase):
    def test_what_ci_asks_of_pages_runs_before_every_push(self):
        quick = check.chosen({"extension"}, False)
        self.assertIn("extension-pages", quick)
        self.assertIn("extension-smoke", quick)
        self.assertNotIn("extension-pages", check.chosen({"docs"}, False))
        full = check.chosen({"extension"}, True)
        self.assertIn("extension-recorder", full)
        self.assertNotIn("extension-smoke", full)
