//! r18 card 10: an aggregate-typed expression initializer must not be brace-elided
//! as a scalar initializer for the aggregate's first member (kernel sema_init).

mod common;

use common::lir_testkit::{TempProject, build_c11, vm_exit_and_stdout};

const SRC: &str = r#"
struct lock_class_key { int dummy; };
struct raw { int val; };
struct waiter;
struct sem {
    struct raw lock;
    unsigned int count;
    struct waiter *first;
};
static inline void sema_init(struct sem *sem, int val)
{
    static struct lock_class_key key;
    *sem = (struct sem) {
        .lock = ((struct raw){ .val = val }),
        .count = (unsigned int)val,
        .first = 0
    };
    (void)key;
}
int main(void)
{
    struct sem s;
    sema_init(&s, 7);
    return (s.lock.val == 7 && s.count == 7 && s.first == 0) ? 0 : 1;
}
"#;

#[test]
fn aggregate_expression_initializer_is_not_brace_elided() {
    let p = TempProject::new("brace-elision");
    let outcome = build_c11(&p, SRC);
    let (exit, _) = vm_exit_and_stdout(&outcome);
    assert_eq!(exit, 0, "VM exit");
}
