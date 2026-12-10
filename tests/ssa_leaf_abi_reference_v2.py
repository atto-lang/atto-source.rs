"""Native reference for the ABI checker; not actual Rust emitter output."""
import ctypes, itertools, pathlib, resource, signal, subprocess, sys, tempfile
resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
ROOT = pathlib.Path(__file__).resolve().parent

def checked(lib, name):
    call = lib.atto_checked_call_v2
    call.argtypes = [ctypes.c_void_p, ctypes.POINTER(ctypes.c_uint64)]
    call.restype = ctypes.c_int
    out = ctypes.c_uint64()
    assert call(ctypes.cast(getattr(lib, name), ctypes.c_void_p), ctypes.byref(out)) == 1
    return out.value

def main():
    if len(sys.argv) == 3:
        checked(ctypes.CDLL(sys.argv[1]), sys.argv[2])
        return
    vals = [0, 1, -1, 17, -19, -(1<<63), (1<<63)-1, 0x123456789abcdef]
    lines, expected = ['.text'], []
    for i, (c,a,b) in enumerate(itertools.product((0,1), vals, vals)):
        expected.append(a if c else b)
        lines += [f'.globl leaf_{i}', f'leaf_{i}:', 'subq $32, %rsp', f'movb ${c}, 0(%rsp)', 'cmpb $0, 0(%rsp)', f'jne .Ly{i}', f'movabsq ${b}, %r11', f'jmp .Lj{i}', f'.Ly{i}:', f'movabsq ${a}, %r11', f'.Lj{i}:', 'movq %r11, 8(%rsp)', 'movq 8(%rsp), %rax', 'addq $32, %rsp', 'ret']
    faults = {r: [f'xorq %{r}, %{r}', 'ret'] for r in ['rbx','rbp','r12','r13','r14','r15']}
    faults['rsp'] = ['popq %r11','subq $8, %rsp','pushq %r11','ret']
    # R15 and RSP would compare equal in the former wrapper.
    faults['correlated'] = ['popq %r11','subq $8, %rsp','movq %rsp, %r15','pushq %r11','ret']
    for i, off in enumerate([8,16,24]):
        faults[f'canary{i}'] = [f'movq $0, {off}(%rsp)','ret']
    # Nested wrapper call fails the busy guard before changing saved state.
    faults['nested'] = ['subq $8, %rsp','call atto_checked_call_v2','addq $8, %rsp','ret']
    for name, body in faults.items():
        lines += [f'.globl bad_{name}',f'bad_{name}:'] + body
    lines += ['.section .note.GNU-stack,"",@progbits']
    with tempfile.TemporaryDirectory() as t:
        t = pathlib.Path(t); asm=t/'leaf.s'; so=t/'leaf.so'
        asm.write_text('\n'.join(lines)+'\n')
        subprocess.run(['clang','-shared','-fPIC',str(asm),str(ROOT/'ssa_leaf_abi_x86_64_v2.s'),'-o',str(so)],check=True)
        lib=ctypes.CDLL(str(so)); calls=0
        for i, v in enumerate(expected):
            for _ in range(16):
                assert checked(lib,f'leaf_{i}') == v % (1<<64); calls+=1
        for name in faults:
            result=subprocess.run([sys.executable,__file__,str(so),'bad_'+name],capture_output=True,timeout=3)
            assert result.returncode == -signal.SIGILL,(name,result.returncode,result.stderr)
        assert calls==2048 and len(faults)==12
        print(f'ABI_V2_PASS calls={calls} mutants={len(faults)}')
if __name__=='__main__': main()
