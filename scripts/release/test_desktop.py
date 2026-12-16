"""Offline safety checks. No repository, credential or network access needed."""
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import desktop
import fixture


class Gates(unittest.TestCase):
    def setUp(self):
        self.repo = desktop.DESKTOP
        repo = {"full_name": f"{desktop.OWNER}/{self.repo.name}"}
        self.pr = {"head": {"repo": repo, "ref": "develop", "sha": "reviewed"},
                   "base": {"repo": repo, "ref": "master"}, "merged": True,
                   "merged_by": {"login": desktop.OWNER}, "merge_commit_sha": "merge"}

    def check(self):
        return desktop.check_pr(self.repo, self.pr, "reviewed")

    def test_owner_merge(self):
        self.assertEqual(self.check(), "merge")
        self.pr["merged_by"]["login"] = "another"
        with self.assertRaises(RuntimeError):
            self.check()

    def test_wait_only_for_open(self):
        self.pr.update(merged=False, state="open")
        self.assertIsNone(self.check())
        self.pr["state"] = "closed"
        with self.assertRaises(RuntimeError):
            self.check()

    def test_review_changes(self):
        for field, value in [("sha", "later"), ("repo", {"full_name": "fork/repo"}), ("ref", "other")]:
            with self.subTest(field=field), patch.dict(self.pr["head"], {field: value}):
                with self.assertRaises(RuntimeError):
                    self.check()

    @patch.object(desktop, "cmd", return_value="reviewed-tree")
    @patch.object(desktop, "api")
    def test_master_must_match(self, api, cmd):
        for sha in ["later", "merge"]:
            api.side_effect = [self.pr, {"object": {"sha": sha}}, {"tree": {"sha": "unreviewed"}}]
            with self.assertRaises(RuntimeError):
                desktop.ready(self.repo, 1, "reviewed", False)

    @patch.object(desktop, "api")
    def test_workflow_provenance(self, api):
        run = dict(head_sha="merge", head_branch="master", event="push", path=".github/workflows/ci.yml",
                   conclusion="success", status="completed", html_url="url")
        def verify():
            api.side_effect = [run, {"jobs": [dict(name="native", conclusion="success")]}]
            return desktop.verify_run(self.repo, "merge", "ci", 42, "push", {"native"})
        self.assertEqual(verify(), 42)
        for field, value in [("head_sha", "other"), ("head_branch", "develop"), ("event", "pull_request"),
                             ("path", "other"), ("conclusion", "failure")]:
            with patch.dict(run, {field: value}), self.assertRaises(RuntimeError):
                verify()

    def test_incomplete_jobs(self):
        for conclusion in ["skipped", "failure", None]:
            with self.assertRaises(RuntimeError):
                desktop.verify_job_set([dict(name="native", conclusion=conclusion)], {"native"})

    @patch.object(desktop, "public", return_value=b'{"version":"1.0.0"}')
    def test_changed_bridge(self, public):
        with self.assertRaises(RuntimeError):
            desktop.bridges()

    def test_replaced_artifacts(self):
        with tempfile.TemporaryDirectory() as d:
            directory = Path(d) / "desktop"
            directory.mkdir()
            package = directory / "candidate"
            package.write_bytes(b"built")
            desktop.bind_artifacts(Path(d), [directory])
            desktop.bind_artifacts(Path(d), [directory])
            package.write_bytes(b"rebuilt")
            with self.assertRaises(RuntimeError):
                desktop.bind_artifacts(Path(d), [directory])

    def test_candidate(self):
        with tempfile.TemporaryDirectory() as d:
            package = Path(d) / desktop.PACKAGES["deb"][0].format(desktop.VERSION)
            package.write_bytes(b"fixture")
            Path(str(package) + ".sha256").write_text(desktop.digest(package))
            sig = Path(str(package) + ".sig")
            sig.write_text(" ")
            with self.assertRaises(ValueError):
                desktop.candidate(Path(d), "deb")
            sig.write_text("fixture")
            _, platform, entry = desktop.candidate(Path(d), "deb")
            self.assertEqual(platform, "linux-x86_64-deb")
            self.assertEqual(entry["url"], desktop.ORIGIN + f"/linux-x64/{desktop.VERSION}/InvidDesktop-" +
                             desktop.digest(package) + "-amd64.deb")
            package.write_bytes(b"tamper")
            with self.assertRaises(ValueError):
                desktop.candidate(Path(d), "deb")

    def feed(self, digest=None, version=None):
        version = version or desktop.PREVIOUS
        return json.dumps({"version": version, "platforms": {
            platform: {"url": f"{desktop.ORIGIN}/linux-x64/{version}/InvidDesktop-"
                              f"{digest or desktop.PREVIOUS_DIGESTS[kind]}-{suffix}"}
            for kind, (_, platform, suffix, _) in desktop.PACKAGES.items() if kind != "windows"}}).encode()

    def test_previous_feed(self):
        with patch.object(desktop, "public", return_value=self.feed()):
            desktop.previous_feed("linux-x64")
        for wrong in (self.feed(digest="0" * 64), self.feed(version="1.1.1")):
            with patch.object(desktop, "public", return_value=wrong), self.assertRaises(RuntimeError):
                desktop.previous_feed("linux-x64")

    def test_stages_offer_their_own_package(self):
        with tempfile.TemporaryDirectory() as d:
            package = Path(d) / desktop.PACKAGES["deb"][0].format(desktop.VERSION)
            package.write_bytes(b"fixture")
            Path(str(package) + ".sha256").write_text(desktop.digest(package))
            Path(str(package) + ".sig").write_text("fixture")
            mark = d + "/first-"
            stage = fixture.Stage(Path(d), "deb", desktop.VERSION, mark)
            self.assertEqual(stage.answer(stage.feed)[1], mark + "checking")
            body, marker = stage.answer(stage.path)
            self.assertNotEqual(bytes(body), b"fixture")
            self.assertEqual(marker, mark + "corrupt")
            Path(mark + "retry").touch()
            body, marker = stage.answer(stage.path)
            self.assertEqual((bytes(body), marker), (b"fixture", mark + "valid"))
            Path(marker).touch()
            self.assertEqual(stage.answer(stage.feed)[1], mark + "restarted")
            self.assertIsNone(stage.answer("/other"))
