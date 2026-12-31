"""Bumps operate on disposable repositories; feed data is always mocked."""
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import bump
from fixture import PACKAGES, ORIGIN


class Bump(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        for name in ('package.json', 'package-lock.json', 'native/shell/Cargo.toml',
                     'native/setup/Cargo.toml', 'native/bot/Cargo.toml', 'native/Cargo.lock', 'scripts/release/fixture.py'):
            target = self.root / name
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(bump.ROOT / name, target)
        self.current = json.loads((self.root / 'package.json').read_text())['version']
        notes = self.root / f'docs/native/{self.current}-notes.md'
        notes.parent.mkdir(parents=True)
        notes.write_text('Existing notes\n')
        for args in [('init', '-q'), ('config', 'user.name', 'Test'),
                     ('config', 'user.email', 'test@example.invalid'), ('add', '.'),
                     ('commit', '-qm', 'Initial'), ('tag', 'v1.0.0')]:
            subprocess.run(['git', *args], cwd=self.root, check=True)

    def feed(self, url):
        windows = '/windows-x64/' in url
        return {'version': self.current, 'platforms': {
            platform: {'url': f'{ORIGIN}/{"windows-x64" if windows else "linux-x64"}/{self.current}/InvidDesktop-'
                              + 'a' * 64 + '-' + suffix}
            for kind, (_, platform, suffix, _) in PACKAGES.items() if (kind == 'windows') == windows}}

    def snapshot(self):
        return {p.relative_to(self.root): p.read_bytes() for p in self.root.rglob('*')
                if p.is_file() and '.git' not in p.parts}

    def test_bump_and_only_named_lock_entries(self):
        old_lock = (self.root / 'native/Cargo.lock').read_text()
        bump.bump(self.root, '2.0.0', self.feed)
        bump.check(self.root, '2.0.0')
        new_lock = (self.root / 'native/Cargo.lock').read_text()
        self.assertEqual(bump.lock_versions(new_lock, self.current), old_lock)
        fixture = bump.fixture_values((self.root / 'scripts/release/fixture.py').read_text())
        self.assertEqual(fixture['PREVIOUS'], self.current)
        self.assertEqual(set(fixture['PREVIOUS_DIGESTS'].values()), {'a' * 64})
        self.assertTrue((self.root / 'docs/native/2.0.0-notes.md').exists())

    def test_check_never_writes(self):
        before = self.snapshot()
        bump.check(self.root)
        with self.assertRaises(ValueError):
            bump.check(self.root, '2.0.0')
        self.assertEqual(before, self.snapshot())

    def test_dirty_and_nonincreasing_refused(self):
        for value in (self.current, '0.0.1', '01.2.3', '2.0.0-rc1'):
            with self.assertRaises(ValueError):
                bump.bump(self.root, value, self.feed)
        (self.root / 'dirty').write_text('untracked')
        with self.assertRaisesRegex(ValueError, 'dirty'):
            bump.bump(self.root, '2.0.0', self.feed)

    def test_feed_disagreement_and_bad_urls_do_not_write(self):
        for fault in ('version', 'url'):
            def bad(url):
                feed = self.feed(url)
                if fault == 'version' and '/linux-x64/' in url:
                    feed['version'] = '0.9.0'
                elif fault == 'url':
                    next(iter(feed['platforms'].values()))['url'] = 'https://evil.invalid/package'
                return feed
            before = self.snapshot()
            with self.assertRaises(ValueError):
                bump.bump(self.root, '2.0.0', bad)
            self.assertEqual(before, self.snapshot())

    def test_existing_notes_preserved(self):
        notes = self.root / 'docs/native/2.0.0-notes.md'
        notes.write_text('Reviewed notes\n')
        subprocess.run(['git', 'add', '.'], cwd=self.root, check=True)
        subprocess.run(['git', 'commit', '-qm', 'Notes'], cwd=self.root, check=True)
        bump.bump(self.root, '2.0.0', self.feed)
        self.assertEqual(notes.read_text(), 'Reviewed notes\n')

    def test_each_version_mismatch(self):
        for name in ('package.json', 'native/shell/Cargo.toml', 'native/setup/Cargo.toml', 'native/bot/Cargo.toml'):
            path = self.root / name
            original = path.read_text()
            path.write_text(original.replace(self.current, '0.0.1', 1))
            with self.assertRaises(ValueError):
                bump.check(self.root, self.current)
            path.write_text(original)

    def test_each_lock_entry_must_match(self):
        path = self.root / 'native/Cargo.lock'
        original = path.read_text()
        for crate in ('invid-shell', 'invid-setup', 'invid-bot'):
            entry = f'name = "{crate}"\nversion = "{self.current}"'
            self.assertIn(entry, original)
            for wrong in (entry.replace(self.current, '0.0.1'), entry.replace(crate, 'other')):
                path.write_text(original.replace(entry, wrong))
                with self.assertRaises(ValueError):
                    bump.check(self.root, self.current)

    @patch.object(bump.subprocess, 'check_output')
    def test_default_feed_fetch_uses_release_http_client(self, command):
        urls = [f'{ORIGIN}/{platform}-x64/stable-v1.json' for platform in ('windows', 'linux')]
        command.side_effect = [json.dumps(self.feed(url)).encode() for url in urls]
        previous, digests = bump.live_previous()
        self.assertEqual(previous, self.current)
        self.assertEqual(set(digests.values()), {'a' * 64})
        self.assertEqual([c.args[0][-1] for c in command.call_args_list], urls)
        for call in command.call_args_list:
            self.assertEqual(call.args[0][0], 'curl')
            self.assertIn('--fail', call.args[0])
            self.assertIn('--max-time', call.args[0])
