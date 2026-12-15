"""Compile actual emitter mutants and execute their WASM against an independent i64 oracle."""
from pathlib import Path
import tarfile
import subprocess
import sys
import tempfile

root = Path(sys.argv[1]).resolve()
source = (root / 'src/sqlite_mutation_guest_v1.rs').read_text()
fixture = (root / 'tests/fixtures/sqlite-mutation-guest-v1.atto').read_text()
fixture = fixture.replace('main()', 'main(int revision)').replace('0, "hello"', 'revision, "hello"')
assert 'main(int revision)' in fixture and 'revision, "hello"' in fixture
observer = """import {readFileSync} from 'node:fs';
const bytes=readFileSync(process.argv[2]),memory=new WebAssembly.Memory({initial:1,maximum:2});
let calls=0,seen;
const {main}=new WebAssembly.Instance(new WebAssembly.Module(bytes),{host:{memory,put:(...a)=>{calls++;seen=a[5];return 77;}}}).exports;
const max=(1n<<63n)-1n,min=-(1n<<63n);
let cases=[min,min+1n,-2n,-1n,0n,1n,63n,64n,127n,128n,max-1n,max];
let state=0x37f12ab4d893e01n;
for(let i=0;i<8192;i++){
 state=BigInt.asUintN(64,state*6364136223846793005n+1442695040888963407n);
 cases.push(BigInt.asIntN(64,state));
}
let failures=0;
for(const n of cases){
 calls=0;seen=undefined;
 const valid=n>=0n&&n<max;
 const status=main(n);
 if(status!==(valid?77:7)||calls!==(valid?1:0)||(valid&&seen!==n)){
  if(failures++===0)console.log('GUARD_MISMATCH',n.toString(),status,calls,String(seen));
 }
}
console.log('GUARD_CASES',cases.length,'failures',failures);
if(failures)process.exitCode=9;
"""
mutants = [
 ('unsigned-negative-test','0x42,0,0x53,0x20','0x42,0,0x54,0x20'),
 ('and-instead-of-or','0x51,0x72,0x04','0x51,0x71,0x04'),
 ('max-not-equal','0x51,0x72,0x04','0x52,0x72,0x04'),
 ('wrong-invalid-status','i32c(&mut body,7);body.extend([0x0f','i32c(&mut body,4);body.extend([0x0f'),
]
with tempfile.TemporaryDirectory(prefix='atto-sqlite-emitter-') as tmp:
    d=Path(tmp)
    archive = d / 'source.tar'
    checkout = d / 'checkout'
    checkout.mkdir()
    subprocess.run(['git', '-C', str(root), 'archive', '--format=tar',
                    '-o', str(archive), 'HEAD'], check=True, timeout=60)
    with tarfile.open(archive) as tar:
        tar.extractall(checkout, filter='data')
    module = checkout / 'src/sqlite_mutation_guest_v1.rs'
    assert module.read_text() == source, 'working source differs from archived HEAD'
    (d/'fixture.atto').write_text(fixture)
    (d/'observe.mjs').write_text(observer)
    def run(code):
        module.write_text(code)
        # Build and execute the real CLI; compilation failure is not a kill.
        subprocess.run(['cargo','build','--bin','attoc'], cwd=checkout,
                       check=True, timeout=180)
        output = d / 'guest.wasm'
        output.unlink(missing_ok=True)
        subprocess.run([str(checkout/'target/debug/attoc'),
                        '--sqlite-mutation-guest-v1','--grant=SQLITE_DISK',
                        '--grant=FILESYSTEM_WRITE',str(d/'fixture.atto'),
                        '-o',str(output)],check=True,timeout=10)
        return subprocess.run(['node',str(d/'observe.mjs'),str(d/'guest.wasm')],capture_output=True,text=True,timeout=20)
    control=run(source)
    assert control.returncode==0 and 'GUARD_CASES 8204 failures 0' in control.stdout,(control.stdout,control.stderr)
    print('PASS actual emitted WASM guard: 8204 signed i64 cases')
    for name,before,after in mutants:
        assert source.count(before)==1,(name,source.count(before))
        result=run(source.replace(before,after,1))
        assert result.returncode==9 and 'GUARD_MISMATCH' in result.stdout,(name,result.returncode,result.stdout,result.stderr)
        print('REJECT',name,result.stdout.splitlines()[0])
print('PASS actual compiled emitter mutants: 4/4 rejected')
