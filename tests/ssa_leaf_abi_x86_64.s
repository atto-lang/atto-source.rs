.text
.globl atto_checked_call
.type atto_checked_call,@function
atto_checked_call:
    pushq %rbx
    pushq %rbp
    pushq %r12
    pushq %r13
    pushq %r14
    pushq %r15
    subq $24, %rsp
    movq %rsi, 0(%rsp)
    movq %rsp, %r15
    movq $0x13579bdf, %rbx
    movq $0x2468ace0, %rbp
    movq $0x11223344, %r12
    movq $0x55667788, %r13
    movq $0x12345678, %r14
    call *%rdi
    cmpq %rsp, %r15
    jne .Labi_fail
    cmpq $0x13579bdf, %rbx
    jne .Labi_fail
    cmpq $0x2468ace0, %rbp
    jne .Labi_fail
    cmpq $0x11223344, %r12
    jne .Labi_fail
    cmpq $0x55667788, %r13
    jne .Labi_fail
    cmpq $0x12345678, %r14
    jne .Labi_fail
    movq 0(%rsp), %rdi
    movq %rax, (%rdi)
    addq $24, %rsp
    popq %r15
    popq %r14
    popq %r13
    popq %r12
    popq %rbp
    popq %rbx
    movl $1, %eax
    ret
.Labi_fail:
    ud2
.size atto_checked_call, .-atto_checked_call
.section .note.GNU-stack,"",@progbits
