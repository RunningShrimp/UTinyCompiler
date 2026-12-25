extern int ext_probe(int x);
int call_ext(int x) { return ext_probe(x) + 1; }
