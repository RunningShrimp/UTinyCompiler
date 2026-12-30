//! Contract tests for `utiny-frontend-kit` (`TEST-V2-KIT-02`, `04`, `05`).

use utiny_abi::TargetSpec;
use utiny_frontend_kit::{
    FieldSpec, RecoveryBudget, ScopeStack, TokenStream, align_up, compute_struct_layout,
    compute_union_layout, did_you_mean_message, edit_distance, ptr_layout, scalar_int_layout,
    suggest_identifier,
};

#[test]
fn test_v2_kit_02_token_stream_checkpoint_rewind_and_bounded_sync() {
    let toks = ["a", "+", "b", ";", "c", ";", "d"];
    let mut s = TokenStream::new(&toks);
    assert_eq!(s.len(), 7);
    assert!(!s.is_empty());
    assert_eq!(s.peek(), Some(&"a"));
    assert_eq!(s.peek_nth(2), Some(&"b"));
    let cp = s.checkpoint();
    assert_eq!(s.bump(), Some(&"a"));
    assert_eq!(s.bump_if(|t| *t == "-"), None);
    assert_eq!(s.bump_if(|t| *t == "+"), Some(&"+"));
    assert_eq!(s.remaining(), &["b", ";", "c", ";", "d"]);
    s.rewind(cp);
    assert_eq!(s.pos(), 0);
    let empty: [&str; 0] = [];
    assert!(TokenStream::new(&empty).is_empty());

    // Budget charges one step per skipped token ("a", "+", "b" = 3 steps) and matches ";".
    let mut budget = RecoveryBudget::new(3);
    assert!(s.sync_until(|t| *t == ";", &mut budget));
    assert_eq!(s.peek(), Some(&";"));
    assert_eq!(budget.steps(), 3);
    // Next non-matching token ("c") hits exhausted budget -> drains to EOF and returns false.
    assert!(s.bump().is_some());
    assert!(!s.sync_until(|t| *t == "d", &mut budget));
    assert!(s.is_eof(), "exhausted budget must drain stream to EOF");

    // Reaching EOF without matching returns false even with remaining budget.
    let mut s2 = TokenStream::new(&toks);
    let mut ample = RecoveryBudget::new(10);
    assert!(!s2.sync_until(|t| *t == "missing", &mut ample));
    assert!(s2.is_eof());
}

#[test]
fn test_v2_kit_04_layout_struct_union_packed_aligned_and_overflow() {
    assert_eq!(align_up(0, 8), Some(0));
    assert_eq!(align_up(5, 8), Some(8));
    assert_eq!(align_up(5, 3), None);
    assert_eq!(align_up(u64::MAX, 8), None);

    let fields = [
        FieldSpec { size: 1, align: 1 },
        FieldSpec { size: 4, align: 4 },
        FieldSpec { size: 1, align: 1 },
    ];
    let normal = compute_struct_layout(&fields, false, 0).expect("normal");
    assert_eq!(normal.offsets, vec![0, 4, 8]);
    assert_eq!((normal.size, normal.align), (12, 4));

    let packed = compute_struct_layout(&fields, true, 0).expect("packed");
    assert_eq!(packed.offsets, vec![0, 1, 5]);
    assert_eq!((packed.size, packed.align), (6, 1));

    let over_aligned = compute_struct_layout(&fields, false, 16).expect("aligned");
    assert_eq!((over_aligned.size, over_aligned.align), (16, 16));

    let u = compute_union_layout(&fields, false, 8).expect("union");
    assert_eq!((u.size, u.align), (8, 8));

    let x86 = TargetSpec::from_triple("x86_64-unknown-linux-gnu").expect("x86");
    let wasm = TargetSpec::from_triple("wasm32-unknown-unknown").expect("wasm");
    assert_eq!(ptr_layout(&x86), FieldSpec { size: 8, align: 8 });
    assert_eq!(ptr_layout(&wasm), FieldSpec { size: 4, align: 4 });
    assert_eq!(
        scalar_int_layout(&x86, 128),
        Some(FieldSpec {
            size: 16,
            align: 16
        })
    );
    assert_eq!(
        scalar_int_layout(&wasm, 128),
        Some(FieldSpec {
            size: 16,
            align: 16
        })
    );
    assert_eq!(scalar_int_layout(&x86, 0), None);
    assert_eq!(scalar_int_layout(&x86, 256), None);
}

#[test]
fn test_v2_kit_05_diag_suggest_identifier_and_scope_suggestions() {
    assert_eq!(edit_distance("kitten", "sitting"), 3);
    assert_eq!(
        suggest_identifier("prnt", ["print", "format", "value"]),
        Some("print")
    );
    assert_eq!(did_you_mean_message(Some("count")), "did you mean `count`?");
    assert_eq!(did_you_mean_message(None), "");

    let mut scope = ScopeStack::new();
    scope.push();
    scope.define("total_sum", 1);
    scope.push();
    scope.define("item", 2);
    assert_eq!(scope.find_similar_name("itme"), Some("item"));
    assert_eq!(scope.find_similar_name("total_sm"), Some("total_sum"));
}
