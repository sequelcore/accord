# Windows x86-64 passes argc (including the program name) in ecx.
.text
.globl main
main:
    movl $2, %eax
    cmpl $256, %ecx
    ja .Ldone
    xorl %eax, %eax
    cmpl $11, %ecx
    setb %al
.Ldone:
    retq
