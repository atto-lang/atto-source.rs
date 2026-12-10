import ctypes, pathlib, subprocess, sys, tempfile, itertools, resource
resource.setrlimit(resource.RLIMIT_CORE,(0,0))
p=pathlib.Path(__file__).resolve().parent
if len(sys.argv)>1:
    lib=ctypes.CDLL(sys.argv[1]); call=lib.atto_checked_call; call.argtypes=[ctypes.c_void_p,ctypes.POINTER(ctypes.c_uint64)]; call.restype=ctypes.c_int
    out=ctypes.c_uint64(); call(ctypes.cast(getattr(lib,sys.argv[2]),ctypes.c_void_p),ctypes.byref(out));sys.exit(0)
with tempfile.TemporaryDirectory() as t:
    t=pathlib.Path(t); lines=['.text']; expected=[]
    vals=[0,1,-1,17,-19,-(1<<63),(1<<63)-1,0x123456789abcdef]
    for i,(c,a,b) in enumerate(itertools.product((0,1),vals,vals)):
        expected.append(a if c else b); lines += [f'.globl leaf_{i}',f'leaf_{i}:','subq $32, %rsp',f'movb ${c}, 0(%rsp)','cmpb $0, 0(%rsp)',f'jne .Ly{i}',f'movabsq ${b}, %r11',f'jmp .Lj{i}',f'.Ly{i}:',f'movabsq ${a}, %r11',f'.Lj{i}:','movq %r11, 8(%rsp)','movq 8(%rsp), %rax','addq $32, %rsp','ret']
    for reg in ['rbx','rbp','r12','r13','r14','r15']:
        lines += [f'.globl bad_{reg}',f'bad_{reg}:',f'xorq %{reg}, %{reg}','ret']
    lines += ['.globl bad_rsp','bad_rsp:','popq %r11','subq $8, %rsp','pushq %r11','ret','.section .note.GNU-stack,"",@progbits']
    asm=t/'leaf.s';asm.write_text('\n'.join(lines)+'\n');so=t/'leaf.so'
    subprocess.run(['clang','-shared','-fPIC',str(asm),str(p/'ssa_leaf_abi_x86_64.s'),'-o',str(so)],check=True)
    lib=ctypes.CDLL(str(so));call=lib.atto_checked_call;call.argtypes=[ctypes.c_void_p,ctypes.POINTER(ctypes.c_uint64)];call.restype=ctypes.c_int
    count=0
    for i,v in enumerate(expected):
        f=ctypes.cast(getattr(lib,f'leaf_{i}'),ctypes.c_void_p)
        for _ in range(16):
            out=ctypes.c_uint64();assert call(f,ctypes.byref(out))==1 and out.value==v%(1<<64);count+=1
    detected=[]
    for reg in ['rbx','rbp','r12','r13','r14','r15','rsp']:
        r=subprocess.run([sys.executable,__file__,str(so),'bad_'+reg],capture_output=True,timeout=3)
        assert r.returncode<0,(reg,r.returncode);detected.append((reg,r.returncode))
    print('native_calls',count,'register_or_stack_mutants',detected)
