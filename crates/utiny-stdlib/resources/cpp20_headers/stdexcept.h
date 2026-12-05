#pragma once
#include <string>
namespace std {
    class exception {
    public:
        exception() noexcept = default;
        virtual ~exception() = default;
        virtual const char* what() const noexcept { return "std::exception"; }
    };

    class logic_error : public exception {
        std::string msg;
    public:
        explicit logic_error(const std::string& s) : msg(s) {}
        explicit logic_error(const char* s) : msg(s) {}
        const char* what() const noexcept override { return msg.c_str(); }
    };

    class invalid_argument : public logic_error {
    public:
        explicit invalid_argument(const std::string& s) : logic_error(s) {}
        explicit invalid_argument(const char* s) : logic_error(s) {}
    };

    class out_of_range : public logic_error {
    public:
        explicit out_of_range(const std::string& s) : logic_error(s) {}
        explicit out_of_range(const char* s) : logic_error(s) {}
    };

    class length_error : public logic_error {
    public:
        explicit length_error(const std::string& s) : logic_error(s) {}
        explicit length_error(const char* s) : logic_error(s) {}
    };

    class domain_error : public logic_error {
    public:
        explicit domain_error(const std::string& s) : logic_error(s) {}
        explicit domain_error(const char* s) : logic_error(s) {}
    };

    class runtime_error : public exception {
        std::string msg;
    public:
        explicit runtime_error(const std::string& s) : msg(s) {}
        explicit runtime_error(const char* s) : msg(s) {}
        const char* what() const noexcept override { return msg.c_str(); }
    };

    class overflow_error : public runtime_error {
    public:
        explicit overflow_error(const std::string& s) : runtime_error(s) {}
        explicit overflow_error(const char* s) : runtime_error(s) {}
    };

    class underflow_error : public runtime_error {
    public:
        explicit underflow_error(const std::string& s) : runtime_error(s) {}
        explicit underflow_error(const char* s) : runtime_error(s) {}
    };

    class range_error : public runtime_error {
    public:
        explicit range_error(const std::string& s) : runtime_error(s) {}
        explicit range_error(const char* s) : runtime_error(s) {}
    };
}
