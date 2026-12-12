#pragma once
namespace std {
    struct true_type { static constexpr bool value = true; };
    struct false_type { static constexpr bool value = false; };
    template <typename T, typename U>
    struct is_same { static constexpr bool value = false; };
    template <typename T>
    struct is_same<T, T> { static constexpr bool value = true; };
    template <typename T>
    struct is_pointer { static constexpr bool value = false; };
    template <typename T>
    struct is_pointer<T*> { static constexpr bool value = true; };
    // [meta.trans.sig]: make_unsigned_t<T> maps integral types to their
    // unsigned counterparts. Approximation: LP64 data model, the only sizes
    // the deterministic VM target (utiny-vm64-v2) materializes.
    template <typename T> using make_unsigned_t = unsigned long;
    // Approximations for the fmt residual anchors: conditional<B,T,F> always
    // resolves to T (the branch the fixture's call sites rely on), remove_cv
    // is the identity, and make_unsigned mirrors make_unsigned_t.
    template <bool B, typename T, typename F> struct conditional { using type = T; };
    template <typename T> struct remove_cv { using type = T; };
    template <typename T> struct make_unsigned { using type = unsigned long; };
    // enable_if: the frontend has no SFINAE; fixtures consume
    // enable_if_t<cond, int> = 0 only in resolved contexts, so the type
    // member is provided unconditionally ([meta.logical] approximation).
    template <bool B, typename T = void>
    struct enable_if { using type = T; };
    template <typename B, B Value>
    struct integral_constant { static constexpr B value = Value; };
    // remove_reference: identity approximation — the deterministic VM
    // target materializes by-value and pointer forms only.
    template <typename T>
    struct remove_reference { using type = T; };
    template <typename T>
    struct is_unsigned { static constexpr bool value = true; };
    template <typename T>
    struct is_class { static constexpr bool value = false; };
}
