"""Hermetic host tests; no Atto compiler or guest execution."""
import contextlib
import importlib.util
import io
import itertools
import json
from pathlib import Path
import subprocess
import tempfile
import unittest

TOOL = Path(__file__).with_name('shared-stdlib.py')
if not TOOL.exists():
    TOOL = Path(__file__).resolve().parents[1] / 'tools/shared-stdlib.py'
spec = importlib.util.spec_from_file_location('stdlib_sync', TOOL)
m = importlib.util.module_from_spec(spec)
spec.loader.exec_module(m)
SOURCE = 'stdlib/core/cmp.atto'
BODY = b'define module cmp as\nend\n'

class Hardening(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.upstream = self.root / 'upstream'
        self.compiler = self.root / 'compiler'
        self.upstream.mkdir()
        self.compiler.mkdir()
        self.git('init', '-q')
        self.write(self.upstream / SOURCE, BODY)
        self.commit()
        self.unit = {'source': SOURCE, 'output': SOURCE}
        self.lock = self.compiler / m.LOCK
        self.config = {'version': 1, 'upstream': None, 'units': [self.unit]}
        self.save()

    def git(self, *args):
        return subprocess.check_output(['git','-C',str(self.upstream),*args])

    def commit(self):
        self.git('add', '.')
        self.git('-c','user.name=Test','-c','user.email=test@example.invalid','commit','-qm','fixture')

    def write(self, path, data):
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)

    def save(self):
        self.write(self.lock, json.dumps(self.config).encode())

    def sync(self):
        with contextlib.redirect_stdout(io.StringIO()):
            m.process(self.compiler,self.upstream,'HEAD')

    def check(self, upstream=None):
        with contextlib.redirect_stdout(io.StringIO()):
            m.process(self.compiler,upstream)

    def test_normal_sync_check_and_idempotence(self):
        self.sync()
        before=self.lock.read_bytes()
        self.sync()
        self.assertEqual(before,self.lock.read_bytes())
        self.check()
        self.check(self.upstream)

    def test_duplicate_json_fields_rejected(self):
        self.write(self.lock,b'{"version":2,"version":1,"upstream":null,"units":[{"source":"stdlib/core/cmp.atto","output":"stdlib/core/cmp.atto"}]}')
        with self.assertRaises(ValueError): self.sync()

    def test_boolean_version_rejected(self):
        self.config['version']=True
        self.save()
        with self.assertRaises(ValueError): self.sync()

    def test_same_module_alias_cannot_be_selected_twice(self):
        self.config['units'].append({'source':SOURCE,'output':'library/core/cmp.atto'})
        self.save()
        with self.assertRaises(ValueError): self.sync()
        self.assertFalse((self.compiler/SOURCE).exists())

    def test_unknown_field_rejected_before_writing(self):
        self.unit['unexpected']=True
        self.save()
        with self.assertRaises(ValueError): self.sync()
        self.assertFalse((self.compiler/SOURCE).exists())

    def test_upstream_symlink_rejected(self):
        p=self.upstream/SOURCE
        p.unlink()
        p.symlink_to('relative-target\n')
        self.commit()
        with self.assertRaises(ValueError): self.sync()

    def test_upstream_executable_rejected(self):
        (self.upstream/SOURCE).chmod(0o755)
        self.commit()
        with self.assertRaises(ValueError): self.sync()

    def test_bounded_selection_invariant(self):
        # Each of three modules: absent, stdlib, library, both. A duplicate
        # canonical source must fail before any source outputs are written.
        names=['cmp','fmt','convert']
        for name in names[1:]: self.write(self.upstream/f'stdlib/core/{name}.atto',BODY)
        self.commit()
        accepted=rejected=0
        for i,choices in enumerate(itertools.product(range(4),repeat=3)):
            root=self.root/f'case-{i}'
            root.mkdir()
            units=[]
            for name,choice in zip(names,choices):
                source=f'stdlib/core/{name}.atto'
                for bit,prefix in [(1,'stdlib'),(2,'library')]:
                    if choice&bit: units.append({'source':source,'output':f'{prefix}/core/{name}.atto'})
            self.write(root/m.LOCK,json.dumps({'version':1,'upstream':None,'units':units}).encode())
            valid=bool(units) and 3 not in choices
            with contextlib.redirect_stdout(io.StringIO()):
                if valid:
                    m.process(root,self.upstream,'HEAD');m.process(root,self.upstream)
                    accepted+=1
                else:
                    with self.assertRaises(ValueError): m.process(root,self.upstream,'HEAD')
                    self.assertFalse((root/'stdlib').exists());self.assertFalse((root/'library').exists())
                    rejected+=1
        self.assertEqual((accepted,rejected),(26,38))

if __name__=='__main__': unittest.main(verbosity=2)
