import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import provenance as p
from matrix import combinations


class Provenance(unittest.TestCase):
    def test_manifest_tampering_and_file_set(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            for name in p.expected_files('linux', '2.0.0'):
                file = root / name
                file.parent.mkdir(exist_ok=True)
                file.write_bytes(b'package')
            manifest = {'version': '2.0.0', 'head_sha': 'head', 'tree_sha': 'tree', 'sha256': p.inventory(root)}
            (root / 'candidate.json').write_text(json.dumps(manifest))
            p.validate(root, 'linux', '2.0.0', 'head', 'tree')
            for field in ('head', 'tree'):
                with self.assertRaises(RuntimeError):
                    p.validate(root, 'linux', '2.0.0', 'bad' if field == 'head' else 'head',
                               'bad' if field == 'tree' else 'tree')
            file = root / 'fixture/seed_profile'
            file.write_bytes(b'tampered')
            with self.assertRaises(RuntimeError):
                p.validate(root, 'linux', '2.0.0', 'head', 'tree')
            file.write_bytes(b'package')
            (root / 'extra').write_text('unexpected')
            with self.assertRaises(RuntimeError):
                p.validate(root, 'linux', '2.0.0', 'head', 'tree')

    def test_each_platform_needs_exactly_its_bot_helper(self):
        for platform, name in (('linux', 'packages/invid-bot_2.0.0_linux-x64'),
                               ('windows', 'packages/invid-bot_2.0.0_windows-x64.exe')):
            expected = p.expected_files(platform, '2.0.0')
            self.assertEqual({f for f in expected if 'bot' in f}, {name, name + '.sha256'})
            for fault in ('present', 'missing', 'changed', 'extra', 'signed'):
                with self.subTest(platform=platform, fault=fault), tempfile.TemporaryDirectory() as temp:
                    root = Path(temp)
                    for file in expected:
                        (root / file).parent.mkdir(exist_ok=True)
                        (root / file).write_bytes(b'package')
                    if fault == 'missing':
                        (root / name).unlink()
                    elif fault == 'extra':
                        (root / 'packages/invid-bot_1.0.0_linux-x64').write_bytes(b'package')
                    manifest = {'version': '2.0.0', 'head_sha': 'head', 'tree_sha': 'tree',
                                'sha256': p.inventory(root)}
                    (root / 'candidate.json').write_text(json.dumps(manifest))
                    if fault == 'changed':
                        (root / name).write_bytes(b'changed')
                    elif fault == 'signed':
                        (root / (name + '.sig')).write_bytes(b'signature')
                    if fault == 'present':
                        p.validate(root, platform, '2.0.0', 'head', 'tree')
                    else:
                        with self.assertRaises(RuntimeError):
                            p.validate(root, platform, '2.0.0', 'head', 'tree')

    @patch.object(p, 'api', return_value={'jobs': [{'name': n, 'conclusion': 'success'}
                                                 for n in ('linux-x64', 'provenance', 'ubuntu', 'fedora')]})
    def test_run_rejections(self, api):
        run = dict(repository={'full_name': p.REPO}, path='.github/workflows/linux-release.yml',
                   event='workflow_dispatch', actor={'login': p.OWNER}, triggering_actor={'login': p.OWNER},
                   head_branch='develop', status='completed', conclusion='success', id=1)
        p.check_run(run, 'linux')
        for field, value in [('path', '.github/workflows/windows-release.yml'), ('event', 'pull_request'),
                             ('actor', {'login': 'other'}), ('triggering_actor', {'login': 'other'}),
                             ('head_branch', 'master'), ('conclusion', 'failure'), ('status', 'in_progress')]:
            with patch.dict(run, {field: value}), self.assertRaises(RuntimeError):
                p.check_run(run, 'linux')
        api.return_value = {'jobs': []}
        with self.assertRaises(RuntimeError):
            p.check_run(run, 'linux')

    def test_nine_rehearsals(self):
        cells = combinations()
        self.assertEqual(len(cells), 9)
        self.assertEqual(sum(c['from'] == '1.0.0' for c in cells), 4)
        self.assertNotIn({'from': '1.0.0', 'target': {'os': 'windows-2025', 'kind': 'windows'}}, cells)

    @patch.object(p, 'api', return_value={'workflow_runs': []})
    def test_no_ci_evidence_requires_tests(self, api):
        self.assertIsNone(p.matching_ci('head', 'tree'))

    def test_signatures_and_symlinks_rejected(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            signature = root / 'package.sig'
            signature.write_text('signed')
            with self.assertRaises(RuntimeError):
                p.inventory(root)
            signature.unlink()
            (root / 'link').symlink_to('/etc/hosts')
            with self.assertRaises(RuntimeError):
                p.inventory(root)

    @patch.dict(p.os.environ, {'GITHUB_RUN_ID': '2'})
    @patch.object(p, 'git', return_value='master-tree')
    @patch.object(p, 'api')
    @patch.object(p, 'check_run')
    @patch.object(p, 'download')
    def test_different_tree_never_downloads(self, download, check, api, git):
        api.side_effect = [{'head_sha': 'candidate'}, {'tree': {'sha': 'other-tree'}}]
        with self.assertRaisesRegex(RuntimeError, 'trees differ'):
            p.promote('linux', '1')
        download.assert_not_called()

    @patch.object(p, 'download')
    def test_missing_or_wrong_ci_tree_cannot_skip_tests(self, download):
        self.assertFalse(p.ci_tree_matches(1, 'tree'))
        def write(number, name, target):
            (Path(target) / 'tree.json').write_text(json.dumps({'tree_sha': 'other'}))
        download.side_effect = write
        self.assertFalse(p.ci_tree_matches(1, 'tree'))
