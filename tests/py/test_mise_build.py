# The mise tasks: the front door is a handful of them, and the build and development ones forward their arguments to
# the scripts unchanged.
from tests.py.support import ROOT
import json
import os
import re
import shutil
import subprocess
import tempfile
import tomllib
import unittest
from pathlib import Path

def tasks():
    with (ROOT / "mise.toml").open("rb") as f:
        return tomllib.load(f)["tasks"]

class MiseBuildTest(unittest.TestCase):

    def test_task_declaration(self):
        t = tasks()
        build = t["build"]
        self.assertEqual(build["shell"], "bash -c")
        self.assertEqual(build["run"], "python3 -I scripts/dev.py builder --")
        self.assertIn("longshot-builder", build["description"])
        self.assertIn("dev.py builder -- compile", t["build-dev"]["run"])
        self.assertIn("never measured", t["build-dev"]["description"])
        self.assertEqual(t["dev"]["run"], 'python3 -I scripts/dev.py "$@"')
        for name in ("build", "build-dev", "dev", "setup"):
            self.assertNotIn("build-deps", t[name].get("depends", []), name)   # (no Python packages for a build)
        self.assertNotIn("build-deps", t)
        self.assertEqual(t["setup"]["run"], "python3 -I scripts/setup.py")
        self.assertEqual(t["tools"]["run"], "python3 -I scripts/dev.py tools")   # (the PC's shared tools-store, linked)
        for check in ("cargo fmt --all --check",
                      "cargo clippy --workspace --exclude modtool --all-targets --locked -- -D warnings",
                      "cargo clippy -p modtool --all-targets --locked -- -D warnings",
                      "cargo nextest run --workspace --exclude modtool --locked", "cargo nextest run -p modtool --locked",
                      "cargo test --doc --workspace --exclude modtool --locked"):
            self.assertIn(check, t["rust"]["run"])
        self.assertIn("exit 0", t["test-deps"]["run"].split("fi", 1)[0])
        shown = sorted(n for n, task in t.items() if not task.get("hide"))
        self.assertEqual(shown, ["build", "build-dev", "ci", "dev", "lint", "rust", "setup", "test", "test-changed",
                                 "tools", "tracy-tools"],
                         "a new task is one more thing to learn: fold it into one of these, or hide a helper")

    def test_rust_is_pinned(self):
        with (ROOT / "mise.toml").open("rb") as f:
            rust = tomllib.load(f)["tools"]["rust"]
        lock = (ROOT / "tools.lock").read_text(encoding="utf-8")
        pinned = re.findall(r"^tool rust (\S+) (\S+) ", lock, re.M)
        self.assertEqual(set(pinned), {(rust["version"], "linux-x64"), (rust["version"], "windows-x64")})
        builder = (ROOT / "docs" / "dev" / "reference" / "builder.md").read_text(encoding="utf-8")
        self.assertIn("Rust %s, as `mise.toml` pins it (`tools.lock` pins the same" % rust["version"],
                      builder)
        self.assertIn("clippy", rust["components"])

    def test_windows_tooling(self):
        with (ROOT / "mise.toml").open("rb") as f:
            config = tomllib.load(f)
        self.assertEqual(config["tools"]["pypi:pre-commit"], "4.0.1")
        uv = tuple(map(int, config["tools"]["uv"].split(".")))
        self.assertGreaterEqual(uv, (0, 12, 10))
        lock = (ROOT / "mise.lock").read_text(encoding="utf-8")
        self.assertIn("[[tools.uv]]", lock)
        for platform in ("linux-arm64", "linux-x64", "macos-arm64", "windows-x64"):
            self.assertIn("[tools.uv.\"platforms.%s\"]" % platform, lock)
        self.assertNotIn("aqua:pre-commit/pre-commit", config["tools"])
        self.assertNotIn("aqua:pre-commit/pre-commit", (ROOT / "mise.lock").read_text(encoding="utf-8"))

    @unittest.skipUnless(shutil.which("mise") and shutil.which("bash") and shutil.which("python3"),
                         "the mise build task needs mise, bash and python3")
    def test_arguments_arrive_unchanged(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            (root / "scripts").mkdir()
            with (ROOT / "mise.toml").open("rb") as f:
                python = tomllib.load(f)["tools"]["python"]
            (root / "mise.toml").write_text(
                '[tools]\npython = %s\n[tasks.build]\ndescription = "argv recorder"\nshell = "bash -c"\nrun = %s\n'
                % (json.dumps(python), json.dumps(tasks()["build"]["run"])),
                encoding="utf-8")
            (root / "scripts" / "dev.py").write_text(
                "import json, sys\nassert sys.argv[1:3] == ['builder', '--'], sys.argv\nprint(json.dumps(sys.argv[3:]))\n",
                encoding="utf-8")
            args = ["build", "--game", "Game [v131072] with spaces.nup", "--out", "C:\\Fake Folder\\", "--language", "en-US"]
            for given, expected in ((args, args), (args + ["--work", "my work"], args + ["--work", "my work"])):
                with self.subTest(given=given):
                    done = subprocess.run(["mise", "run", "--yes", "build", *given], cwd=root, env=os.environ.copy(),
                                          text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=60)
                    output = done.stdout.strip().splitlines()
                    self.assertEqual(done.returncode, 0, done.stdout)
                    self.assertTrue(output, "mise produced no argv to check")
                    self.assertEqual(json.loads(output[-1]), expected)
