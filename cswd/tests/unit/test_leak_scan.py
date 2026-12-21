# SPDX-License-Identifier: LGPL-3.0-or-later
import os
import subprocess
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
REPO_ROOT = os.path.abspath(os.path.join(HERE, "..", "..", ".."))
WRAPPERS = [
    os.path.join(REPO_ROOT, "cswd", "tools", "leak-scan.sh"),
    os.path.join(REPO_ROOT, "crfs", "tools", "leak-scan.sh"),
]
PACKAGES = ["cswd", "crfs"]

STUB_BODY = """#!/bin/sh
printf '%s\\n' "$PWD" > "$STUB_CWD_FILE"
printf '%s\\n' "$@" > "$STUB_ARGV_FILE"
exit "${STUB_EXIT:-0}"
"""


def make_stub(directory, name="stub-leak-scan"):
    path = os.path.join(directory, name)
    with open(path, "w") as f:
        f.write(STUB_BODY)
    os.chmod(path, 0o755)
    return path


def run_wrapper(wrapper, args, cwd, env):
    return subprocess.run(
        ["/bin/sh", wrapper] + args,
        cwd=cwd,
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        timeout=30,
    )


class LeakScanWrapperTest(unittest.TestCase):
    def base_env(self):
        env = dict(os.environ)
        env.pop("LEAK_SCAN_BIN", None)
        return env

    def test_no_arguments_exits_2_with_usage(self):
        for wrapper in WRAPPERS:
            with self.subTest(wrapper=wrapper):
                result = run_wrapper(wrapper, [], REPO_ROOT, self.base_env())
                self.assertEqual(result.returncode, 2)
                self.assertIn("usage: tools/leak-scan.sh PATTERNS_FILE", result.stderr)

    def test_missing_binary_exits_2(self):
        with tempfile.TemporaryDirectory() as tmp:
            patterns = os.path.join(tmp, "patterns.txt")
            with open(patterns, "w") as f:
                f.write("testkind example-regex\n")
            empty_bin = os.path.join(tmp, "empty-bin")
            os.makedirs(empty_bin)
            env = self.base_env()
            env["PATH"] = empty_bin
            for wrapper in WRAPPERS:
                with self.subTest(wrapper=wrapper):
                    result = run_wrapper(wrapper, [patterns], REPO_ROOT, env)
                    self.assertEqual(result.returncode, 2)
                    self.assertIn("leak-scan binary not found", result.stderr)

    def test_stub_via_leak_scan_bin(self):
        for wrapper, package in zip(WRAPPERS, PACKAGES):
            with self.subTest(wrapper=wrapper):
                with tempfile.TemporaryDirectory() as tmp:
                    stub = make_stub(tmp)
                    patterns = os.path.join(tmp, "patterns.txt")
                    with open(patterns, "w") as f:
                        f.write("testkind example-regex\n")
                    cwd_file = os.path.join(tmp, "cwd.txt")
                    argv_file = os.path.join(tmp, "argv.txt")
                    package_dir = os.path.join(REPO_ROOT, package)

                    for cwd, pat_arg, expected_pat, stub_exit in [
                        (package_dir, patterns, patterns, "0"),
                        (package_dir, patterns, patterns, "1"),
                        (REPO_ROOT, os.path.relpath(patterns, REPO_ROOT), patterns, "0"),
                        (REPO_ROOT, os.path.relpath(patterns, REPO_ROOT), patterns, "1"),
                    ]:
                        env = self.base_env()
                        env["LEAK_SCAN_BIN"] = stub
                        env["STUB_CWD_FILE"] = cwd_file
                        env["STUB_ARGV_FILE"] = argv_file
                        env["STUB_EXIT"] = stub_exit
                        result = run_wrapper(wrapper, [pat_arg], cwd, env)
                        self.assertEqual(result.returncode, int(stub_exit))
                        with open(cwd_file) as f:
                            recorded_cwd = f.read().strip()
                        self.assertEqual(os.path.realpath(recorded_cwd), os.path.realpath(package_dir))
                        with open(argv_file) as f:
                            argv = f.read().splitlines()
                        self.assertEqual(len(argv), 3)
                        self.assertEqual(argv[0], "--patterns")
                        self.assertEqual(os.path.realpath(argv[1]), os.path.realpath(expected_pat))
                        self.assertEqual(argv[2], ".")

    def test_stub_via_path(self):
        for wrapper, package in zip(WRAPPERS, PACKAGES):
            with self.subTest(wrapper=wrapper):
                with tempfile.TemporaryDirectory() as tmp:
                    stub_dir = os.path.join(tmp, "bin")
                    os.makedirs(stub_dir)
                    make_stub(stub_dir, name="leak-scan")
                    patterns = os.path.join(tmp, "patterns.txt")
                    with open(patterns, "w") as f:
                        f.write("testkind example-regex\n")
                    cwd_file = os.path.join(tmp, "cwd.txt")
                    argv_file = os.path.join(tmp, "argv.txt")
                    env = self.base_env()
                    env["PATH"] = stub_dir + os.pathsep + env.get("PATH", "")
                    env["STUB_CWD_FILE"] = cwd_file
                    env["STUB_ARGV_FILE"] = argv_file
                    env["STUB_EXIT"] = "0"
                    result = run_wrapper(wrapper, [patterns], REPO_ROOT, env)
                    self.assertEqual(result.returncode, 0)
                    with open(cwd_file) as f:
                        recorded_cwd = f.read().strip()
                    self.assertEqual(os.path.realpath(recorded_cwd), os.path.realpath(os.path.join(REPO_ROOT, package)))
                    with open(argv_file) as f:
                        argv = f.read().splitlines()
                    self.assertEqual(argv, ["--patterns", patterns, "."])


if __name__ == "__main__":
    unittest.main()
