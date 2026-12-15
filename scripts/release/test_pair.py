"""Offline safety checks. No repository, credential or network access needed."""
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import pair


class Gates(unittest.TestCase):
    def setUp(self):
        self.repo = pair.DESKTOP
        repo = {"full_name": f"{pair.OWNER}/{self.repo.name}"}
        self.pr = {"head": {"repo": repo, "ref": "develop", "sha": "reviewed"},
                   "base": {"repo": repo, "ref": "master"}, "merged": True,
                   "merged_by": {"login": pair.OWNER}, "merge_commit_sha": "merge"}

    def check(self):
        return pair.check_pr(self.repo, self.pr, "reviewed")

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

    @patch.object(pair, "cmd", return_value="reviewed-tree")
    @patch.object(pair, "api")
    def test_master_must_match(self, api, cmd):
        for sha in ["later", "merge"]:
            api.side_effect = [self.pr, {"object": {"sha": sha}}, {"tree": {"sha": "unreviewed"}}]
            with self.assertRaises(RuntimeError):
                pair.ready(self.repo, 1, "reviewed", False)

    @patch.object(pair, "api")
    def test_workflow_provenance(self, api):
        run = dict(head_sha="merge", head_branch="master", event="push", path=".github/workflows/ci.yml",
                   conclusion="success", status="completed", html_url="url")
        def verify():
            api.side_effect = [run, {"jobs": [dict(name="native", conclusion="success")]}]
            return pair.verify_run(self.repo, "merge", "ci", 42, "push", {"native"})
        self.assertEqual(verify(), 42)
        for field, value in [("head_sha", "other"), ("head_branch", "develop"), ("event", "pull_request"),
                             ("path", "other"), ("conclusion", "failure")]:
            with patch.dict(run, {field: value}), self.assertRaises(RuntimeError):
                verify()

    def test_incomplete_jobs(self):
        for conclusion in ["skipped", "failure", None]:
            with self.assertRaises(RuntimeError):
                pair.verify_job_set([dict(name="native", conclusion=conclusion)], {"native"})

    @patch.object(pair, "public", return_value=b'{"version":"1.0.0"}')
    def test_changed_bridge(self, public):
        with self.assertRaises(RuntimeError):
            pair.bridges()

    def test_replaced_artifacts(self):
        with tempfile.TemporaryDirectory() as d:
            directory = Path(d) / "desktop"
            directory.mkdir()
            package = directory / "candidate"
            package.write_bytes(b"built")
            pair.bind_artifacts(Path(d), [directory])
            pair.bind_artifacts(Path(d), [directory])
            package.write_bytes(b"rebuilt")
            with self.assertRaises(RuntimeError):
                pair.bind_artifacts(Path(d), [directory])

    def test_candidate(self):
        with tempfile.TemporaryDirectory() as d:
            package = Path(d) / pair.PACKAGES["deb"][0].format(pair.VERSION)
            package.write_bytes(b"fixture")
            Path(str(package) + ".sha256").write_text(pair.digest(package))
            sig = Path(str(package) + ".sig")
            sig.write_text(" ")
            with self.assertRaises(ValueError):
                pair.candidate(Path(d), "deb")
            sig.write_text("fixture")
            _, platform, entry = pair.candidate(Path(d), "deb")
            self.assertEqual(platform, "linux-x86_64-deb")
            self.assertEqual(entry["url"], pair.ORIGIN + "/linux-x64/1.1.0/InvidDesktop-" +
                             pair.digest(package) + "-amd64.deb")
            package.write_bytes(b"tamper")
            with self.assertRaises(ValueError):
                pair.candidate(Path(d), "deb")
