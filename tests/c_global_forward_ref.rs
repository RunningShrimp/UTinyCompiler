//! r18 card 12: file-scope initializers may take the address of a global
//! whose definition appears later, including cyclic initializer references
//! (kernel console <-> uart_driver, init_signals <-> init_task).

mod common;

use common::lir_testkit::{TempProject, build_c11, vm_exit_and_stdout};

const SRC: &str = r#"
struct node { struct node *peer; int v; };
extern struct node n1;
extern struct node n2;
extern struct node n3;
struct node n1 = { &n2, 1 };
struct node n2 = { &n1, 2 };
struct node holder = { &n3, 3 };
struct node n3 = { &holder, 4 };
int main(void)
{
    if (n1.peer != &n2 || n1.v != 1) return 1;
    if (n2.peer != &n1 || n2.v != 2) return 2;
    if (holder.peer != &n3 || holder.v != 3) return 3;
    if (n3.peer != &holder || n3.v != 4) return 4;
    return 0;
}
"#;

#[test]
fn cyclic_and_forward_global_initializers_resolve() {
    let p = TempProject::new("global-forward");
    let outcome = build_c11(&p, SRC);
    let (exit, _) = vm_exit_and_stdout(&outcome);
    assert_eq!(exit, 0, "VM exit");
}
