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


class ResumeAndControls(unittest.TestCase):
    @patch.object(desktop.subprocess, 'run')
    def test_passed_local_check_is_not_repeated(self, run):
        run.return_value.returncode = 0
        with tempfile.TemporaryDirectory() as temp:
            state = Path(temp)
            desktop.local_check(state, 'revision', 'test-native-profile.sh')
            desktop.local_check(state, 'revision', 'test-native-profile.sh')
            self.assertEqual(run.call_count, 1)
            with self.assertRaises(RuntimeError):
                desktop.local_check(state, 'other', 'test-native-profile.sh')

    @patch.object(desktop.subprocess, 'run')
    def test_failure_has_log_and_no_receipt(self, run):
        run.return_value.returncode = 1
        with tempfile.TemporaryDirectory() as temp:
            state = Path(temp)
            with self.assertRaisesRegex(RuntimeError, 'test-native-profile.sh.log'):
                desktop.local_check(state, 'revision', 'test-native-profile.sh')
            self.assertFalse((state / 'test-native-profile.sh.json').exists())
            self.assertTrue((state / 'test-native-profile.sh.log').exists())

    @patch.object(desktop, 'api')
    def test_ancestry(self, api):
        api.return_value = {'status': 'ahead'}
        desktop.contains(desktop.DESKTOP, 'head', 'base')
        api.return_value = {'status': 'diverged'}
        with self.assertRaises(RuntimeError):
            desktop.contains(desktop.DESKTOP, 'head', 'base')

    @patch.object(desktop, 'api')
    def test_strict_checks_required(self, api):
        api.return_value = {'required_status_checks': {'strict': True, 'contexts': list(desktop.CI)}}
        desktop.protected(desktop.DESKTOP)
        api.return_value['required_status_checks']['strict'] = False
        with self.assertRaises(RuntimeError):
            desktop.protected(desktop.DESKTOP)

    @patch.object(desktop, 'owner')
    @patch.object(desktop, 'signing_gate')
    @patch.object(desktop, 'ready', return_value='merged')
    @patch.object(desktop, 'verify_run')
    @patch.object(desktop, 'api')
    @patch('builtins.input', return_value='wrong')
    def test_approval_never_posts_without_confirmation(self, input_, api, verify, ready, gate, owner):
        api.return_value = [{'environment': {'name': 'production-signing', 'id': 9}, 'current_user_can_approve': True}]
        with tempfile.TemporaryDirectory() as temp:
            state = Path(temp)
            (state / 'windows').write_text('42')
            with self.assertRaisesRegex(RuntimeError, 'cancelled'):
                desktop.approve_signing(1, 'head', state)
        self.assertTrue(all(len(call.args) == 2 for call in api.call_args_list))

    @patch.object(desktop, 'cmd', return_value='not-owner')
    def test_owner_credentials(self, cmd):
        with self.assertRaises(RuntimeError):
            desktop.owner()


class ReleaseFlow(unittest.TestCase):
    @patch.object(desktop, 'cmd', return_value='tree')
    @patch.object(desktop, 'api')
    @patch.object(desktop, 'pr_ci', return_value=42)
    def test_ready_uses_pr_ci_and_merge_parent(self, ci, api, cmd):
        repo = {'full_name': desktop.OWNER + '/' + desktop.DESKTOP.name}
        pr = {'head': {'repo': repo, 'ref': 'develop', 'sha': 'head'},
              'base': {'repo': repo, 'ref': 'master'}, 'merged': True,
              'merged_by': {'login': desktop.OWNER}, 'merge_commit_sha': 'merged'}
        api.side_effect = [pr, {'object': {'sha': 'merged'}},
                           {'tree': {'sha': 'tree'}, 'parents': [{'sha': 'old-master'}, {'sha': 'head'}]},
                           {'status': 'ahead'},
                           {'required_status_checks': {'strict': True, 'contexts': list(desktop.CI)}}]
        self.assertEqual(desktop.ready(desktop.DESKTOP, 8, 'head', False), 'merged')
        self.assertTrue(any(c.args[1] == 'compare/old-master...head' for c in api.call_args_list))
        self.assertFalse(any('event=push' in c.args[1] for c in api.call_args_list))
        ci.assert_called_once_with(desktop.DESKTOP, 8, 'head')

    @patch.object(desktop, 'verify_run', return_value=42)
    @patch.object(desktop, 'api')
    def test_candidate_receipt_does_not_dispatch_again(self, api, verify):
        with tempfile.TemporaryDirectory() as temp:
            state = Path(temp)
            (state / 'windows-candidate').write_text('42')
            self.assertEqual(desktop.dispatch(desktop.DESKTOP, 'head', 'windows-release',
                             {'signed_candidate': False}, {'windows-x64'}, state,
                             'windows-candidate', 'develop'), 42)
            api.assert_not_called()
            self.assertEqual(verify.call_args.args[-1], 'develop')

    @patch.object(desktop, 'verify_run', return_value=43)
    @patch.object(desktop, 'api')
    def test_candidate_dispatch_uses_develop_and_receipt(self, api, verify):
        api.side_effect = [{'object': {'sha': 'head'}}, {'workflow_runs': []}, None,
                           {'workflow_runs': [{'id': 43, 'actor': {'login': desktop.OWNER}}]}]
        with tempfile.TemporaryDirectory() as temp:
            state = Path(temp)
            desktop.dispatch(desktop.DESKTOP, 'head', 'linux-release', {'signed_candidate': False},
                             {'linux-x64'}, state, 'linux-candidate', 'develop')
            self.assertEqual((state / 'linux-candidate').read_text(), '43')
        self.assertEqual(api.call_args_list[2].args[2], {'ref': 'develop', 'inputs': {'signed_candidate': False}})

    @patch.object(desktop, 'owner')
    @patch.object(desktop, 'protected')
    @patch.object(desktop, 'contains')
    @patch.object(desktop, 'pr_ci', return_value=42)
    @patch.object(desktop, 'cmd')
    @patch.object(desktop, 'api')
    @patch('builtins.input', return_value='wrong')
    def test_merge_never_puts_without_confirmation(self, input_, api, cmd, ci, contains, protected, owner):
        repo = {'full_name': desktop.OWNER + '/' + desktop.DESKTOP.name}
        pr = {'head': {'repo': repo, 'ref': 'develop', 'sha': 'head'},
              'base': {'repo': repo, 'ref': 'master'}, 'merged': False, 'state': 'open', 'html_url': 'url'}
        api.side_effect = [pr, {'object': {'sha': 'master'}}]
        with self.assertRaisesRegex(RuntimeError, 'cancelled'):
            desktop.merge_pr(8, 'head')
        self.assertTrue(all(len(c.args) == 2 for c in api.call_args_list))

    @patch.object(desktop, 'cmd', return_value='tree')
    @patch.object(desktop, 'ci_tree_matches', return_value=False)
    @patch.object(desktop, 'verify_run', return_value=42)
    @patch.object(desktop, 'api')
    def test_pr_ci_requires_the_actual_tested_tree(self, api, verify, tree, cmd):
        api.return_value = {'workflow_runs': [{'id': 42, 'head_branch': 'develop', 'conclusion': 'success'}]}
        self.assertIsNone(desktop.pr_ci(desktop.DESKTOP, 8, 'head'))
        tree.return_value = True
        self.assertEqual(desktop.pr_ci(desktop.DESKTOP, 8, 'head'), 42)

    @patch.object(desktop, 'owner')
    @patch.object(desktop, 'signing_gate')
    @patch.object(desktop, 'ready', return_value='merged')
    @patch.object(desktop, 'verify_run')
    @patch.object(desktop, 'api')
    @patch('builtins.input', return_value='42')
    def test_confirmed_approval_rechecks_and_posts_exact_environment(self, input_, api, verify, ready, gate, owner):
        deployment = [{'environment': {'name': 'production-signing', 'id': 9}, 'current_user_can_approve': True}]
        api.side_effect = [deployment, deployment, None]
        with tempfile.TemporaryDirectory() as temp:
            state = Path(temp)
            (state / 'windows').write_text('42')
            desktop.approve_signing(8, 'head', state)
        self.assertEqual(ready.call_count, 2)
        self.assertEqual(verify.call_count, 2)
        self.assertEqual(api.call_args.args[2]['environment_ids'], [9])
        self.assertEqual(api.call_args.args[2]['state'], 'approved')

    @patch.object(desktop, 'api')
    def test_additional_reviewer_cannot_replace_owner_approval(self, api):
        api.return_value = {'can_admins_bypass': False, 'protection_rules': [{
            'type': 'required_reviewers', 'reviewers': [
                {'type': 'User', 'reviewer': {'login': desktop.OWNER}},
                {'type': 'User', 'reviewer': {'login': 'someone-else'}}]}]}
        with self.assertRaises(RuntimeError):
            desktop.signing_gate(desktop.DESKTOP)
