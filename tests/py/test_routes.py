# Routes (assets/routes/, scripts/devtools/routes.py): a route holds no guest words, menu addresses, text or saves of
# one's own, and every committed route passes.
import json
import unittest

from tests.py.support import ROOT
from devtools import routes

SAVES = str(ROOT / "assets" / "saves")


def line(**kw):
    return json.dumps(kw)


HEAD = dict(format="ls-input-recording/2", fps=60, start=120, source="longshot", **{"from": "play"}, build="v1.2 (source 1a2b3c4d)",
            fixed_time="1767225600", step="per frame", camera_before=3, link_before=1, clock=2183.0,
            map="KokiriForest_Child", age="child", profile="route", save="kokiri-start")
GOOD = [line(**HEAD),
        line(f=0, cmd="option", id=33, v=-1),
        line(f=0, cmd="pad", frames=9, bits="0x0", buttons="", lx=0, ly=0, rx=0, ry=0),
        line(f=9, cmd="pad", frames=10, bits="0x101", buttons="A+L", lx=0, ly=32767, rx=0, ry=0, fl="0x10002", fc="0x0", fh=1),
        line(f=0, cmd="cam", n=0, i=0, native=1, free=1, held=0, last=1, dyaw=0.5, dpitch=-0.25),
        line(f=0, cmd="view", n=0, i=0, yaw=5.25, pitch=0),
        line(f=0, cmd="mark", n=0, i=0, pos=[0, 2, -3], face=-1.5, vel=[0.5, -9.75, 4.25]),
        line(f=5, cmd="motion", n=103, dt=5000000, v=[0.5] * 18),
        line(f=5, cmd="gyro", c=29, i=0, live=3, top=103, upto=3),
        line(f=12, cmd="action", a=1005),
        line(f=40, cmd="anchor", n=0, gap=21),
        line(f=0, cmd="frames", count=19, reads=2, read=0)]
BAD = {
    "a view's guest words": GOOD[:5] + [line(f=0, cmd="view", n=0, i=0, yaw=5.25, pitch=0, w="c2aa0000" * 14)],
    "the camera's inputs": GOOD[:5] + [line(f=0, cmd="view", n=0, i=0, yaw=5.25, pitch=0, **{"in": "0" * 104})],
    "a menu mouse's address": GOOD + [line(f=59, cmd="focus", screen="0xabc", button="0xdef")],
    "an item key": GOOD + [line(f=60, cmd="itemkey", screen="0xabc", key="Item_Bow")],
    "a note's text": GOOD + [line(f=1, cmd="note", text="anything")],
    "a stray field": GOOD + [line(f=1, cmd="mark", n=1, i=0, pos=[0, 0, 0], extra=1)],
    "a text where a number goes": GOOD + [line(f=1, cmd="action", a="1005")],
    "a word in buttons": GOOD + [line(f=20, cmd="pad", frames=1, bits="0x0", buttons="a secret", lx=0, ly=0, rx=0, ry=0)],
    "a full recording's header": [line(**dict(HEAD, profile="full"))] + GOOD[1:],
    "a save not in the repository": [line(**dict(HEAD, save="my-own-adventure"))] + GOOD[1:],
    "a header field more": [line(**dict(HEAD, player="someone"))] + GOOD[1:],
    "from the boot": [line(**dict(HEAD, **{"from": "boot"}))] + GOOD[1:],
    "a text in the header's map": [line(**dict(HEAD, map="my notes, here"))] + GOOD[1:],
    "a key twice": GOOD + ['{"f":1,"cmd":"view","n":1,"i":0,"yaw":"c2aa0000c2aa0000","yaw":1,"pitch":0}'],
    "a NaN": GOOD + ['{"f":1,"cmd":"view","n":1,"i":0,"yaw":NaN,"pitch":0}'],
    "an infinity": GOOD + ['{"f":1,"cmd":"mark","n":1,"i":0,"pos":[Infinity,0,0]}'],
    "a velocity not a list": GOOD + [line(f=1, cmd="mark", n=1, i=0, pos=[0, 0, 0], vel=4.5)],
    "a version 1 header": [line(**dict(HEAD, format="ls-input-recording/1"))] + GOOD[1:],
}


class Routes(unittest.TestCase):
    def test_the_checker(self):
        self.assertEqual(routes.check_lines(GOOD, SAVES), [])
        for what, lines in BAD.items():
            self.assertTrue(routes.check_lines(lines, SAVES), what)

    def test_committed_routes(self):
        folder = ROOT / "assets" / "routes"
        for path in sorted(folder.glob("*.jsonl")):
            self.assertFalse(routes.check_lines(path.read_text(encoding="utf-8").splitlines(), SAVES), path.name)
        self.assertTrue((folder / "README.md").is_file())

    def test_pause_flags_match_the_playback_parser(self):
        for field in ("cancel", "reorder", "rolls"):
            for value in (0, 1, -1, 2, 1.0, 1.5, True, False, "1", None):
                with self.subTest(field=field, value=value):
                    pad = dict(json.loads(GOOD[2]), **{field: value})
                    valid = not routes.check_lines([GOOD[0], line(**pad)], SAVES)
                    self.assertEqual(valid, type(value) is int and value in (0, 1))

    def test_the_cameras_rule_matches_the_playback_parser(self):
        cam = json.loads(GOOD[4])
        del cam["last"]
        self.assertFalse(routes.check_lines([GOOD[0], line(**cam)], SAVES), "a route from before it")
        for value in (0, 1, -1, 2, 1.0, 1.5, True, False, "1", None):
            with self.subTest(value=value):
                valid = not routes.check_lines([GOOD[0], line(**dict(cam, last=value))], SAVES)
                self.assertEqual(valid, type(value) is int and value in (0, 1))

    def test_only_stock_tab_destinations_are_portable(self):
        for page in ("collection", "equipment", "items", "system"):
            self.assertFalse(routes.check_lines(GOOD + [line(f=41, cmd="tab", page=page)], SAVES))
        for fields in ({}, {"page": "tab:items"}, {"page": "mod:123:456"}, {"page": "items", "screen": "0xabc"}):
            self.assertTrue(routes.check_lines(GOOD + [line(f=41, cmd="tab", **fields)], SAVES))
        for fields in ({}, {"f": -1}, {"f": 1.5}, {"f": True}, {"f": 0x80000000}):
            self.assertTrue(routes.check_lines(GOOD + [line(cmd="tab", page="items", **fields)], SAVES))

    def test_tab_frames_must_be_nondecreasing(self):
        first = line(f=42, cmd="tab", page="items")
        # Other commands have their own frame order and do not reset the last tab.
        for between in ([], [line(f=20, cmd="action", a=1005)]):
            for frame in (41, 42, 43):
                with self.subTest(between=between, frame=frame):
                    second = line(f=frame, cmd="tab", page="system")
                    problems = routes.check_lines(GOOD + [first] + between + [second], SAVES)
                    self.assertEqual(not problems, frame >= 42, problems)

    def test_the_game_writes_no_guest_words_into_a_route(self):
        movie = (ROOT / "host" / "input_movie.c").read_text(encoding="utf-8")
        self.assertIn("if (S.route) v.has_w = 0, v.has_in = 0;", movie)
        self.assertIn("if (movie_on() && (!S.route || stock)) {", movie)
