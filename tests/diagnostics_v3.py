"""Run with the compiler executable, atto-index and the declared compiler SHA."""
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile

tool, index, revision = sys.argv[1:]
unit = 'src/main.atto'
warn = 'W_REDUNDANT_VAL_MUT'


def invoke(source, name=unit, sha=revision, version=3):
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / 'input.atto'
        path.write_bytes(source.encode())
        return subprocess.run([tool, f'--diagnostics-v{version}', path, name, sha],
                              capture_output=True)


def test():
    backend, compiler, target = 'wasm', 'atto-source.rs', 'wasm32-browser'
    canonical = 'E_RS_UNBOUND'
    reports = []

    def check(body, codes, prefix=''):
        source = prefix + 'fnc main() : int { ' + body + ' }'
        result = invoke(source)
        rejected = any(c.startswith('E_') for c in codes)
        assert result.returncode == int(rejected) and not result.stderr, result
        report = json.loads(result.stdout)
        expected = dict(unit=unit, compiler=compiler, compiler_version='0.2.0',
                        compiler_git_sha=revision, backend=backend, target=target,
                        source_sha256=hashlib.sha256(source.encode()).hexdigest())
        assert all(report[k] == v for k, v in expected.items())
        assert report['schema'] == 'atto-compiler-diagnostics-v3'
        assert report['outcome'] == ('rejected' if rejected else 'accepted')
        assert [d['code'] for d in report['diagnostics']] == codes, report
        reports.append(json.dumps(dict(report=report, source=source, expected=expected)))
        return report['diagnostics']

    check('return 1;', [])
    ds = check('val mut int x = 1;\nval mut int y = 2; return x+y;', [warn, warn])
    assert [d['position'] for d in ds] == [dict(line=1, col=24), dict(line=2, col=5)]
    check('val mut int x = 1; return missing;', [warn, 'E_UNBOUND'])
    check('val mut int x = 1; return x;', [warn], 'fnc mtd() : int { return 1; } ')
    check('rt fail;', ['E_REMOVED_RT_FAIL'])
    check('throw!x;', ['E_BANG_KEYWORD_WHITESPACE'])
    mismatch, = check('return true;', ['E_TYPE'])
    assert (mismatch['expected'], mismatch['actual']) == ('int', 'bool')
    for version in [1, 2]:
        old = invoke('fnc main() : int { val mut int x = 1; return x; }', version=version)
        assert old.returncode == 0 and b'redundant_mut' in old.stderr
        assert json.loads(old.stdout)['diagnostics'] == []
    many = ''.join(f'val mut int x{i} = 1;' for i in range(128))
    check(many + 'return 1;', [warn] * 128)
    overflow = 'fnc main() : int { ' + many + 'return missing; }'
    for source, name, sha in [('', unit, '0'*40), ('', '../x.atto', revision),
                              ('a'*65537, unit, revision), (overflow, unit, revision)]:
        result = invoke(source, name, sha)
        assert result.returncode == 2 and not result.stdout
    data = '\n'.join(reports)

    def cli(*args, payload=None):
        return json.loads(subprocess.check_output([index, 'diagnostics', *args],
                                                  text=True, input=payload))

    assert cli('audit', payload=data)['reports_checked'] == len(reports)
    with tempfile.TemporaryDirectory() as tmp:
        db = str(Path(tmp)/'events.sqlite')
        assert cli('import', db, payload=data)['reports_added'] == len(reports)
        history = cli('history', db, canonical, '--backend', backend)['history']
        assert len(history) == 1
        assert history[0]['inspection']['outcome'] == 'rejected'
        assert len(cli('history', db, warn)['history']) == 4
    print(target, 'passed', len(reports), 'reports and four invalid requests')


test()
