struct Pair { int a; int b; };
struct Big { int v[8]; };
int copy_pair(struct Pair *d, struct Pair *s) { *d = *s; return d->a + d->b; }
int copy_big(struct Big *d, struct Big *s) { *d = *s; return d->v[0] + d->v[7]; }
