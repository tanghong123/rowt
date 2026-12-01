"""The front door (rowt #s121, #s125).

bin/rowt is the file every install puts on PATH. Since 3.12.0 it is nothing
but the door: it finds the rowt-rs of its own install and hands it the whole
invocation. The parity gates cannot see it, since they run rowt-rs directly,
so the door itself is tested here.

Each case runs a copy of bin/rowt in a tree of its own, beside a stand-in
rowt-rs that prints what it was handed, in an empty environment. The claims:

- whatever ROWT_IMPL says (bash included, which kept the shell until 3.12.0),
  and with ROWT_DELEGATED=1 (the marker rowt-rs once set when it handed a
  command back), rowt-rs answers;
- rowt-rs gets every argument as it was given, its exit status is the
  door's, and ROWT_IMPL reaches it untouched (rowt-rs says it is ignored);
- ROWT_SELF names the front door, through the link on PATH when there is one,
  so the LaunchAgent names a path that outlives an upgrade; a caller's own
  ROWT_SELF wins;
- every install layout is found, from the link on PATH as well;
- only a rowt-rs of this install will do: with none, the door says so and
  exits 1, and never takes a rowt-rust found on PATH, which from an unbuilt
  checkout is another version reading the same config.

Needs no build: python3 tests/test_front_door.py
"""

from __future__ import annotations  # `Path | None` on macOS's own python3 (3.9)

import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
# Prints its argument count, each argument between brackets, ROWT_SELF and
# ROWT_IMPL; exits with $STAND_IN_RC (0 by default).
STAND_IN = (
    "#!/bin/sh\n"
    'printf "RUST %s" "$#"; for a in "$@"; do printf " [%s]" "$a"; done\n'
    'printf "|%s|%s\\n" "${ROWT_SELF:-}" "${ROWT_IMPL-unset}"\n'
    'exit "${STAND_IN_RC:-0}"\n'
)


class FrontDoor(unittest.TestCase):
    def setUp(self) -> None:
        self.root = Path(tempfile.mkdtemp(prefix="rowt-front-door-")).resolve()
        self.tree = self.root / "tree"
        (self.tree / "bin").mkdir(parents=True)
        shutil.copy(ROOT / "bin/rowt", self.tree / "bin/rowt")
        self.path_dir = self.root / "path"
        self.path_dir.mkdir()
        (self.root / "home").mkdir()

    def tearDown(self) -> None:
        shutil.rmtree(self.root, ignore_errors=True)

    def stand_in(self, where: Path, text: str = STAND_IN) -> None:
        where.parent.mkdir(parents=True, exist_ok=True)
        where.write_text(text)
        where.chmod(0o755)

    def run_door(self, *args: str, door: Path | None = None, **env: str) -> subprocess.CompletedProcess:
        base = {
            "HOME": str(self.root / "home"),
            "XDG_CONFIG_HOME": str(self.root / "home"),
            "PATH": f"{self.path_dir}:/usr/bin:/bin:/usr/sbin:/sbin",
            "LC_ALL": "C",
            "ROWT_METRICS": "off",
        }
        return subprocess.run(
            [str(door or self.tree / "bin/rowt"), *args],
            env={**base, **env}, capture_output=True, text=True,
            stdin=subprocess.DEVNULL, timeout=60,
        )

    def answered(self, r: subprocess.CompletedProcess, why: str) -> str:
        self.assertEqual(r.returncode, 0, f"{why}: {r.stderr}")
        self.assertTrue(r.stdout.startswith("RUST "), f"{why}: rowt-rs should have answered, got {r.stdout!r}")
        return r.stdout.rstrip("\n")

    def test_rowt_rs_answers_whatever_rowt_impl_says(self) -> None:
        self.stand_in(self.tree / "bin/rowt-rs")
        for env in ({}, {"ROWT_IMPL": "bash"}, {"ROWT_IMPL": "rust"}, {"ROWT_IMPL": "yes"},
                    {"ROWT_IMPL": ""}, {"ROWT_DELEGATED": "1"},
                    {"ROWT_DELEGATED": "1", "ROWT_IMPL": "bash"}):
            with self.subTest(env=env):
                out = self.answered(self.run_door("version", **env), str(env))
                # ROWT_IMPL reaches rowt-rs as it was, or not at all.
                self.assertTrue(out.endswith("|" + env.get("ROWT_IMPL", "unset")), out)

    def test_arguments_and_exit_status_pass_through(self) -> None:
        self.stand_in(self.tree / "bin/rowt-rs")
        args = ["escape", "add", "a b.example", "", "--x=$HOME", "*", "-h"]
        out = self.answered(self.run_door(*args), "arguments")
        self.assertTrue(out.startswith("RUST 7 [escape] [add] [a b.example] [] [--x=$HOME] [*] [-h]|"), out)
        r = self.run_door("status", STAND_IN_RC="3")
        self.assertEqual(r.returncode, 3, r.stderr)
        self.assertEqual(r.stderr, "")

    def test_rowt_self_names_the_door(self) -> None:
        self.stand_in(self.tree / "bin/rowt-rs")
        # Run by its path with nothing named rowt on PATH: the file itself.
        out = self.answered(self.run_door("version"), "by path")
        self.assertIn(f"|{self.tree}/bin/rowt|", out)
        # Through a link on PATH, as brew installs it: the link, which an
        # upgrade keeps, and the door still finds the rowt-rs beside the file.
        link = self.path_dir / "rowt"
        link.symlink_to(self.tree / "bin/rowt")
        out = self.answered(self.run_door("version", door=link), "through the link")
        self.assertIn(f"|{link}|", out)
        # A caller's own ROWT_SELF wins.
        out = self.answered(self.run_door("version", ROWT_SELF="/x/rowt"), "a caller's ROWT_SELF")
        self.assertIn("|/x/rowt|", out)

    def test_every_install_layout_is_found(self) -> None:
        # brew's libexec/bin/rowt-rs, install.sh's $PREFIX/bin/rowt-rust, a
        # checkout's target/release and target/debug.
        for rel in ("bin/rowt-rs", "bin/rowt-rust", "target/release/rowt-rs", "target/debug/rowt-rs"):
            with self.subTest(layout=rel):
                p = self.tree / rel
                self.stand_in(p)
                self.answered(self.run_door("version"), rel)
                p.unlink()

    def test_no_rowt_rs_of_this_install_is_an_error(self) -> None:
        # Not even with one on PATH, nor when ROWT_IMPL=rust asks by name.
        self.stand_in(self.path_dir / "rowt-rust", '#!/bin/sh\necho "PATH RUST"\n')
        for env in ({}, {"ROWT_IMPL": "rust"}):
            with self.subTest(env=env):
                r = self.run_door("version", **env)
                self.assertEqual(r.returncode, 1)
                self.assertEqual(r.stdout, "")
                self.assertIn("error: no rowt-rs beside", r.stderr)
                self.assertIn("cargo build --release -p rowt-cli", r.stderr)


if __name__ == "__main__":
    unittest.main()
