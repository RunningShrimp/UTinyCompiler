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
}
