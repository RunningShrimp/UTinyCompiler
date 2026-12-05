#pragma once
#include <climits>
#include <cfloat>
namespace std {
    template <typename T>
    struct numeric_limits {
        static constexpr T min() noexcept { return 0; }
        static constexpr T max() noexcept { return 0; }
        static constexpr T lowest() noexcept { return 0; }
    };
    template <>
    struct numeric_limits<int> {
        static constexpr int min() noexcept { return INT_MIN; }
        static constexpr int max() noexcept { return INT_MAX; }
        static constexpr int lowest() noexcept { return INT_MIN; }
    };
    template <>
    struct numeric_limits<long> {
        static constexpr long min() noexcept { return LONG_MIN; }
        static constexpr long max() noexcept { return LONG_MAX; }
        static constexpr long lowest() noexcept { return LONG_MIN; }
    };
    template <>
    struct numeric_limits<unsigned long> {
        static constexpr unsigned long min() noexcept { return 0UL; }
        static constexpr unsigned long max() noexcept { return ULONG_MAX; }
        static constexpr unsigned long lowest() noexcept { return 0UL; }
    };
    template <>
    struct numeric_limits<double> {
        static constexpr double min() noexcept { return DBL_MIN; }
        static constexpr double max() noexcept { return DBL_MAX; }
        static constexpr double lowest() noexcept { return -DBL_MAX; }
    };
}
