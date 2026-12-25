int pass(int x) {
    int y;
    __asm__ __volatile__("movl %1, %0" : "=r"(y) : "r"(x));
    return y;
}
