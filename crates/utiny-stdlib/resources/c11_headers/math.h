#pragma once
double fabs(double x);
double floor(double x);
double ceil(double x);
double sqrt(double x);
double pow(double x, double y);
double fmod(double x, double y);
double sin(double x);
double cos(double x);
int utiny_isnan(double x);
int utiny_isinf(double x);
#ifndef isnan
#define isnan(x) utiny_isnan((double)(x))
#endif
#ifndef isinf
#define isinf(x) utiny_isinf((double)(x))
#endif
#ifndef INFINITY
#define INFINITY (1.0 / 0.0)
#endif
#ifndef NAN
#define NAN (0.0 / 0.0)
#endif
