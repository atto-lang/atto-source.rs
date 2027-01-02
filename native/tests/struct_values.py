"""Run native struct objects against the shared virtual-construction-v1 fixtures."""
from pathlib import Path
import subprocess
import sys
import tempfile


def run(*cmd):
    return subprocess.run(cmd, text=True, capture_output=True, timeout=30)


def verify(compiler, root, source, expected, *flags):
    guest, obj = root / 'input.atto', root / 'out.o'
    guest.write_bytes(source)
    result = run(compiler, *flags, guest, obj)
    if isinstance(expected, str):
        if (result.returncode != 1 or result.stdout or obj.exists() or obj.is_symlink()
                or not result.stderr.startswith('oresc: ' + expected + ':')):
            raise ValueError((expected, result))
        return
    if result.returncode or not obj.is_file() or obj.is_symlink():
        raise ValueError(result)
    guest.unlink()
    # Recover the full signed result, including values outside the process exit range.
    host, renamed, binary = root / 'host.c', root / 'guest.o', root / 'guest'
    host.write_text('#include <stdio.h>\nextern long long atto_checked_main(void);\n'
                    'int main(void){printf("%lld\\n",atto_checked_main());return 0;}\n')
    run('objcopy', '--redefine-sym', 'main=atto_checked_main', obj, renamed).check_returncode()
    run('cc', '-no-pie', host, renamed, '-o', binary).check_returncode()
    result = run(binary)
    if result.returncode or result.stdout != f'{expected}\n':
        raise ValueError((expected, result))


def main(compiler, fixtures):
    sys.path.insert(0, str(Path(fixtures).resolve(strict=True)))
    from qualify_structs import cases
    entries = list(cases())
    if len(entries) != 128 or len({key for key, _, _ in entries}) != 128:
        raise ValueError('missing or repeated cases')
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        source = (b'define struct A { int n; } '
                  b'fnc main(): int { const A a = A::make{42}; return a.n - 5000000000; }')
        verify(compiler, root, source, -4999999958)
        with tempfile.TemporaryDirectory() as compat:
            verify(compiler, Path(compat), source, -4999999958, '--struct-values')
        with tempfile.TemporaryDirectory() as comments:
            verify(compiler, Path(comments), b'/* define struct Fake {} */\n' + source, -4999999958)
        ordinary = root / 'ordinary.atto'
        ordinary.write_text('// define struct Fake {} Fake::make{}\npub fnc main(): int {return 42;}')
        run(compiler, ordinary, root / 'ordinary.o').check_returncode()
        path, obj = root / 'input.atto', root / 'out.o'
        path.write_bytes(source)
        previous = obj.read_bytes()
        result = run(compiler, path, path)
        if result.returncode != 1 or path.read_bytes() != source:
            raise ValueError('source overwrite')
        path.write_bytes(source.replace(b'{42}', b'{}'))
        result = run(compiler, path, obj)
        if (result.returncode != 1 or not result.stderr.startswith('oresc: E_ARITY:')
                or obj.read_bytes() != previous):
            raise ValueError('stale artifact replaced or invalid shape accepted')
    good = denied = 0
    errors = []
    for key, source, expected in entries:
        with tempfile.TemporaryDirectory() as tmp:
            try:
                verify(compiler, Path(tmp), source, expected)
            except (ValueError, subprocess.CalledProcessError) as exc:
                errors.append((key, getattr(exc, 'stderr', None) or str(exc)))
                continue
            if isinstance(expected, str):
                denied += 1
            else:
                good += 1
    print('rs/native', good, 'executed guests,', denied, 'compile-time rejections')
    if errors:
        for key, error in errors[:20]:
            print(key, error[:480])
        raise SystemExit(f'{len(errors)} failed cases')


if __name__ == '__main__':
    main(*sys.argv[1:])
