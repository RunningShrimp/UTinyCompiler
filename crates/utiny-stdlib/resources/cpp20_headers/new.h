#pragma once
#include <stdexcept>

namespace std {
    class bad_alloc : public exception {
    public:
        bad_alloc() noexcept = default;
        const char* what() const noexcept override { return "std::bad_alloc"; }
    };
}
