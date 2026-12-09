/* Single-process, non-reentrant qualification wrapper, not production ABI. */
.text
.globl atto_checked_call_v2
.type atto_checked_call_v2,@function
atto_checked_call_v2:
    movl $1, %eax
    xchgl %eax, .Lbusy(%rip)
    testl %eax, %eax
    jne .Lfail
    pushq %rbx
    pushq %rbp
    pushq %r12
    pushq %r13
    pushq %r14
    pushq %r15
    subq $24, %rsp
    movq %rsp, .Lexpected_sp(%rip)
    movq %rsi, .Lout(%rip)
    movq $0x17283940, 0(%rsp)
    movq $0x31415926, 8(%rsp)
    movq $0x27182818, 16(%rsp)
    movq $0x13579bdf, %rbx
    movq $0x2468ace0, %rbp
    movq $0x11223344, %r12
    movq $0x55667788, %r13
    movq $0x12345678, %r14
    movq $0x76543210, %r15
    call *%rdi
    cmpq .Lexpected_sp(%rip), %rsp
    jne .Lfail
    cmpq $0x13579bdf, %rbx
    jne .Lfail
    cmpq $0x2468ace0, %rbp
    jne .Lfail
    cmpq $0x11223344, %r12
    jne .Lfail
    cmpq $0x55667788, %r13
    jne .Lfail
    cmpq $0x12345678, %r14
    jne .Lfail
    cmpq $0x76543210, %r15
    jne .Lfail
    cmpq $0x17283940, 0(%rsp)
    jne .Lfail
    cmpq $0x31415926, 8(%rsp)
    jne .Lfail
    cmpq $0x27182818, 16(%rsp)
    jne .Lfail
    movq .Lout(%rip), %rdi
    movq %rax, (%rdi)
    addq $24, %rsp
    popq %r15
    popq %r14
    popq %r13
    popq %r12
    popq %rbp
    popq %rbx
    movl $0, .Lbusy(%rip)
    movl $1, %eax
    ret
.Lfail:
    ud2
.size atto_checked_call_v2, .-atto_checked_call_v2
.bss
.balign 8
.Lexpected_sp: .zero 8
.Lout: .zero 8
.Lbusy: .zero 4
.section .note.GNU-stack,"",@progbits
