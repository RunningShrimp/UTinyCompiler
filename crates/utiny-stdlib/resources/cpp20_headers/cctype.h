#pragma once
extern "C" {
    int isdigit(int c);
    int isalpha(int c);
    int isalnum(int c);
    int isspace(int c);
    int isxdigit(int c);
    int tolower(int c);
    int toupper(int c);
}
namespace std {
    inline int isdigit(int c) { return ::isdigit(c); }
    inline int isalpha(int c) { return ::isalpha(c); }
    inline int isalnum(int c) { return ::isalnum(c); }
    inline int isspace(int c) { return ::isspace(c); }
    inline int isxdigit(int c) { return ::isxdigit(c); }
    inline int tolower(int c) { return ::tolower(c); }
    inline int toupper(int c) { return ::toupper(c); }
}
