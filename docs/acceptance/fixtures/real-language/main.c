int sum_to(int limit) {
    int sum = 0;
    int i = 0;
    while (i < limit) {
        sum = sum + i;
        i = i + 1;
    }
    return sum;
}

int main(void) {
    return sum_to(6);
}
