#pragma once

namespace std {
    struct lconv {
        char* decimal_point;
    };
}

std::lconv* localeconv() noexcept;
