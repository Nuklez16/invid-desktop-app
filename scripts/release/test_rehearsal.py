"""Exercise platform input resolution after a future version bump, without installs."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import rehearsal


class Rehearsal(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        source = Path(__file__).parent
        for name in ('rehearsal.py', 'fixture.py', 'linux.sh', 'windows.ps1'):
            shutil.copyfile(source / name, self.root / name)
        fixture = self.root / 'fixture.py'
        fixture.write_text(fixture.read_text().replace(
            f"VERSION = '{rehearsal.VERSION}'", "VERSION = '9.1.0'").replace(
            f"PREVIOUS = '{rehearsal.PREVIOUS}'", "PREVIOUS = '9.0.0'"))

    def run_script(self, command):
        # No hosted-runner context: planning must be read-only and real installs
        # must still fail their disposable-guest guard.
        environment = {key: value for key, value in os.environ.items()
                       if not key.startswith(('GITHUB_', 'RUNNER_'))}
        environment['PYTHONDONTWRITEBYTECODE'] = '1'
        return subprocess.run(command, cwd=self.root, env=environment,
                              capture_output=True, text=True)

    def check_plan(self, command, expected_name):
        before = {path.name: path.read_bytes() for path in self.root.iterdir()}
        result = self.run_script(command)
        self.assertEqual(result.returncode, 0, result.stderr)
        plan = json.loads(result.stdout)
        self.assertEqual(plan['version'], '9.1.0')
        self.assertEqual(plan['previous'], '9.0.0')
        self.assertEqual(plan['previous_name'], expected_name)
        self.assertEqual(plan['previous_url'],
                         'https://github.com/Nuklez16/invid-desktop-app/releases/download/'
                         f'v9.0.0/{expected_name}')
        self.assertEqual(before, {path.name: path.read_bytes() for path in self.root.iterdir()})

    def test_source_allowlist_follows_previous(self):
        with patch.object(rehearsal, 'PREVIOUS', '9.0.0'):
            for kind in rehearsal.PACKAGES:
                for source in ('1.0.0', '9.0.0'):
                    rehearsal.plan(kind, source)
                for source in ('1.2.2', rehearsal.PREVIOUS + '-rc1', '', '../9.0.0'):
                    with self.assertRaises(ValueError):
                        rehearsal.plan(kind, source)
            with self.assertRaises(ValueError):
                rehearsal.plan('unknown', '9.0.0')

    @unittest.skipUnless(shutil.which('bash'), 'bash unavailable')
    def test_linux_future_previous_and_bridge(self):
        for kind, name in (('deb', 'Invid.Desktop_9.0.0_amd64.deb'),
                           ('rpm', 'Invid.Desktop-9.0.0-1.x86_64.rpm'),
                           ('appimage', 'Invid.Desktop_9.0.0_amd64.AppImage')):
            for source in ('9.0.0', '1.0.0'):
                with self.subTest(kind=kind, source=source):
                    self.check_plan(['bash', 'linux.sh', '--plan', kind, source], name)

    @unittest.skipUnless(shutil.which('bash'), 'bash unavailable')
    def test_linux_refuses_stale_source_and_nonlinux_package(self):
        for kind, source in (('deb', '1.2.2'), ('deb', rehearsal.PREVIOUS), ('windows', '9.0.0')):
            result = self.run_script(['bash', 'linux.sh', '--plan', kind, source])
            self.assertNotEqual(result.returncode, 0)
        result = self.run_script(['bash', 'linux.sh', 'deb', '9.0.0'])
        self.assertNotEqual(result.returncode, 0)

    @unittest.skipUnless(shutil.which('pwsh'), 'PowerShell unavailable')
    def test_windows_future_previous_and_bridge(self):
        for source in ('9.0.0', '1.0.0'):
            self.check_plan(['pwsh', '-NoProfile', '-File', './windows.ps1',
                             '-From', source, '-PlanOnly'],
                            'Invid.Desktop_9.0.0_x64-setup.exe')

    @unittest.skipUnless(shutil.which('pwsh'), 'PowerShell unavailable')
    def test_windows_refuses_stale_source_and_unhosted_install(self):
        for source in ('1.2.2', rehearsal.PREVIOUS):
            result = self.run_script(['pwsh', '-NoProfile', '-File', './windows.ps1',
                                      '-From', source, '-PlanOnly'])
            self.assertNotEqual(result.returncode, 0)
            self.assertIn('Unknown upgrade source', result.stderr)
        result = self.run_script(['pwsh', '-NoProfile', '-File', './windows.ps1', '-From', '9.0.0'])
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('Expected a hosted signed upgrade rehearsal', result.stderr)
