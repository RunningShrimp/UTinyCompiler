#pragma once
#include <stdexcept>

namespace std {
    class error_category {
    public:
        virtual ~error_category() = default;
        virtual const char* name() const noexcept { return "generic"; }
    };

    inline error_category generic_category() noexcept {
        return error_category();
    }

    class error_code {
    public:
        error_code() noexcept = default;
        error_code(int val, const error_category&) noexcept : val_(val) {}
        int value() const noexcept { return val_; }
    private:
        int val_ = 0;
    };

    class system_error : public runtime_error {
    public:
        system_error(int val, const std::string& what_arg)
            : runtime_error(what_arg), code_(val) {}
        system_error(const error_code& ec, const std::string& what_arg)
            : runtime_error(what_arg), code_(ec.value()) {}
        const error_code& code() const noexcept { return code_; }
    private:
        error_code code_;
    };
}
