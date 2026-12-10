"""Explicit local variants retain provenance, not semantic certification."""
import contextlib
import importlib.util
import io
import json
from pathlib import Path
import subprocess
import tempfile
import unittest

spec = importlib.util.spec_from_file_location(
    'stdlib_sync', Path(__file__).resolve().parents[1] / 'tools/shared-stdlib.py')
m = importlib.util.module_from_spec(spec)
spec.loader.exec_module(m)
SOURCE = 'stdlib/core/cmp.atto'
OUTPUT = 'library/core/cmp.atto'
CANONICAL = b'define module cmp as\nend\n'
VARIANT = b'define module cmp as\n  // target adapter\nend\n'


class Variants(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        self.upstream = root / 'upstream'
        self.compiler = root / 'compiler'
        self.upstream.mkdir()
        self.compiler.mkdir()
        self.git('init', '-q')
        self.write(self.upstream / SOURCE, CANONICAL)
        self.commit()
        self.unit = {'source': SOURCE, 'output': OUTPUT, 'variant_reason': 'target adapter'}
        self.lock = self.compiler / m.LOCK
        self.config = {'version': 1, 'upstream': None, 'units': [self.unit]}
        self.write(self.compiler / OUTPUT, VARIANT)
        self.save()

    def git(self, *args):
        return subprocess.check_output(['git', '-C', str(self.upstream), *args])

    def commit(self):
        self.git('add', '.')
        self.git('-c', 'user.name=Test', '-c', 'user.email=test@example.invalid',
                 'commit', '-qm', 'fixture')

    def write(self, path, data):
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)

    def save(self):
        self.write(self.lock, json.dumps(self.config).encode())

    def sync(self):
        with contextlib.redirect_stdout(io.StringIO()):
            m.process(self.compiler, self.upstream, 'HEAD')

    def check(self, upstream=None):
        with contextlib.redirect_stdout(io.StringIO()):
            m.process(self.compiler, upstream)

    def test_variant_pins_both_sources_and_detects_drift(self):
        self.sync()
        unit = json.loads(self.lock.read_bytes())['units'][0]
        self.assertEqual(unit['source_sha256'], m.sha256(CANONICAL))
        self.assertEqual(unit['output_sha256'], m.sha256(VARIANT))
        self.assertEqual(unit['variant_reason'], 'target adapter')
        self.check()
        self.check(self.upstream)
        self.write(self.compiler / OUTPUT, VARIANT + b'// drift\n')
        with self.assertRaises(ValueError): self.check()

    def test_upstream_update_preserves_local_variant(self):
        self.sync()
        updated = CANONICAL + b'// upstream revision\n'
        self.write(self.upstream / SOURCE, updated)
        self.commit()
        self.sync()
        self.assertEqual((self.compiler / OUTPUT).read_bytes(), VARIANT)
        self.assertEqual(json.loads(self.lock.read_bytes())['units'][0]['source_sha256'], m.sha256(updated))
        self.check(self.upstream)

    def test_invalid_reasons_rejected(self):
        for reason in (None, False, 3, '', ' \t\n'):
            with self.subTest(reason=reason):
                self.unit['variant_reason'] = reason
                self.save()
                before = self.lock.read_bytes()
                with self.assertRaises(ValueError): self.sync()
                self.assertEqual(self.lock.read_bytes(), before)
                self.assertEqual((self.compiler / OUTPUT).read_bytes(), VARIANT)

    def test_extension_and_variant_mutually_exclusive(self):
        for ext in (None, 'vendor/atto-stdlib/extensions/core/cmp.atto.inc'):
            with self.subTest(extension=ext):
                self.unit['extension'] = ext
                self.save()
                with self.assertRaises(ValueError): self.sync()
                self.assertEqual((self.compiler / OUTPUT).read_bytes(), VARIANT)

    def test_missing_variant_not_replaced(self):
        (self.compiler / OUTPUT).unlink()
        with self.assertRaises(FileNotFoundError): self.sync()
        self.assertFalse((self.compiler / OUTPUT).exists())

    def test_null_extension_rejected(self):
        self.unit.pop('variant_reason')
        self.unit['extension'] = None
        self.save()
        with self.assertRaises(ValueError): self.sync()

    def test_unit_name_length_matches_spec(self):
        self.assertIsNotNone(m.SOURCE_PATH.fullmatch('stdlib/core/' + 'a' * 64 + '.atto'))
        self.assertIsNone(m.SOURCE_PATH.fullmatch('stdlib/core/' + 'a' * 65 + '.atto'))


if __name__ == '__main__':
    unittest.main(verbosity=2)
