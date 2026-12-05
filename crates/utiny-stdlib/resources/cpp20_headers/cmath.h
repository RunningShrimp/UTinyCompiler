#pragma once
#ifndef INFINITY
#define INFINITY (1.0 / 0.0)
#endif
#ifndef NAN
#define NAN (0.0 / 0.0)
#endif
extern "C" {
    double __utiny_cpp_sqrt(double x);
    double __utiny_cpp_floor(double x);
    double __utiny_cpp_ceil(double x);
    double __utiny_cpp_fabs(double x);
    double __utiny_cpp_pow(double x, double y);
    double __utiny_cpp_fmod(double x, double y);
    double __utiny_cpp_sin(double x);
    double __utiny_cpp_cos(double x);
    double __utiny_cpp_tan(double x);
    double __utiny_cpp_atan2(double y, double x);
    double __utiny_cpp_log(double x);
    double __utiny_cpp_exp(double x);
    double __utiny_cpp_round(double x);
    double __utiny_cpp_trunc(double x);
    int __utiny_cpp_isnan(double x);
    int __utiny_cpp_isinf(double x);
}
inline double sqrt(double x) { return __utiny_cpp_sqrt(x); }
inline double floor(double x) { return __utiny_cpp_floor(x); }
inline double ceil(double x) { return __utiny_cpp_ceil(x); }
inline double fabs(double x) { return __utiny_cpp_fabs(x); }
inline double pow(double x, double y) { return __utiny_cpp_pow(x, y); }
inline double fmod(double x, double y) { return __utiny_cpp_fmod(x, y); }
inline double sin(double x) { return __utiny_cpp_sin(x); }
inline double cos(double x) { return __utiny_cpp_cos(x); }
inline double tan(double x) { return __utiny_cpp_tan(x); }
inline double atan2(double y, double x) { return __utiny_cpp_atan2(y, x); }
inline double log(double x) { return __utiny_cpp_log(x); }
inline double exp(double x) { return __utiny_cpp_exp(x); }
inline double round(double x) { return __utiny_cpp_round(x); }
inline double trunc(double x) { return __utiny_cpp_trunc(x); }
namespace std {
    inline double sqrt(double x) { return ::__utiny_cpp_sqrt(x); }
    inline double floor(double x) { return ::__utiny_cpp_floor(x); }
    inline double ceil(double x) { return ::__utiny_cpp_ceil(x); }
    inline double fabs(double x) { return ::__utiny_cpp_fabs(x); }
    inline double abs(double x) { return ::__utiny_cpp_fabs(x); }
    inline int abs(int x) { return x < 0 ? -x : x; }
    inline long abs(long x) { return x < 0 ? -x : x; }
    inline double pow(double x, double y) { return ::__utiny_cpp_pow(x, y); }
    inline double fmod(double x, double y) { return ::__utiny_cpp_fmod(x, y); }
    inline double sin(double x) { return ::__utiny_cpp_sin(x); }
    inline double cos(double x) { return ::__utiny_cpp_cos(x); }
    inline double tan(double x) { return ::__utiny_cpp_tan(x); }
    inline double atan2(double y, double x) { return ::__utiny_cpp_atan2(y, x); }
    inline double log(double x) { return ::__utiny_cpp_log(x); }
    inline double exp(double x) { return ::__utiny_cpp_exp(x); }
    inline double round(double x) { return ::__utiny_cpp_round(x); }
    inline double trunc(double x) { return ::__utiny_cpp_trunc(x); }
    inline bool isnan(double x) { return ::__utiny_cpp_isnan(x) != 0; }
    inline bool isinf(double x) { return ::__utiny_cpp_isinf(x) != 0; }
}
