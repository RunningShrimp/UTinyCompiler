use super::*;

/// Returns deterministic pure-Go virtual standard library source for a supported standard package.
pub fn virtual_go_stdlib_source(import_path: &str) -> Option<&'static str> {
    Some(match import_path {
        "errors" => GO_STD_ERRORS,
        "math" => GO_STD_MATH,
        "math/bits" => GO_STD_MATH_BITS,
        "strings" => GO_STD_STRINGS,
        "bytes" => GO_STD_BYTES,
        "strconv" => GO_STD_STRCONV,
        "sort" => GO_STD_SORT,
        "slices" => GO_STD_SLICES,
        "maps" => GO_STD_MAPS,
        "unicode/utf8" => GO_STD_UTF8,
        "fmt" => GO_STD_FMT,
        "cmp" => GO_STD_CMP,
        "iter" => GO_STD_ITER,
        "hash" => GO_STD_HASH,
        "encoding/binary" => GO_STD_ENCODING_BINARY,
        _ => return None,
    })
}

pub fn go1_stdlib_archive_digest() -> String {
    let mut all = Vec::new();
    for pkg in [
        "bytes",
        "cmp",
        "encoding/binary",
        "errors",
        "fmt",
        "hash",
        "iter",
        "maps",
        "math",
        "math/bits",
        "slices",
        "sort",
        "strconv",
        "strings",
        "unicode/utf8",
    ] {
        all.extend_from_slice(pkg.as_bytes());
        all.push(0);
        all.extend_from_slice(virtual_go_stdlib_source(pkg).unwrap().as_bytes());
    }
    digest_bytes(&all)
}

pub(super) const GO_STD_ERRORS: &str = r#"package errors

type errorString struct {
    s string
}

func (e errorString) Error() string {
    return e.s
}

func New(text string) error {
    return errorString{s: text}
}
"#;

pub(super) const GO_STD_CMP: &str = r#"package cmp

type Ordered interface {
    ~int | ~int8 | ~int16 | ~int32 | ~int64 |
        ~uint | ~uint8 | ~uint16 | ~uint32 | ~uint64 | ~uintptr |
        ~float32 | ~float64 |
        ~string
}

func Less[T Ordered](x, y T) bool {
    return x < y
}

func Compare[T Ordered](x, y T) int {
    if x < y {
        return -1
    }
    if x > y {
        return 1
    }
    return 0
}
"#;

pub(super) const GO_STD_MATH: &str = r#"package math

const MaxInt64 = 9223372036854775807
const MinInt64 = -9223372036854775808
const MaxInt32 = 2147483647
const MinInt32 = -2147483648
const MaxInt = 9223372036854775807
const MaxFloat64 = 1.7976931348623157e+308

func Abs(x float64) float64 { return __utiny_math_fabs(x) }
func Floor(x float64) float64 { return __utiny_math_floor(x) }
func Ceil(x float64) float64 { return __utiny_math_ceil(x) }
func Sqrt(x float64) float64 { return __utiny_math_sqrt(x) }
func Pow(x float64, y float64) float64 { return __utiny_math_pow(x, y) }
func Mod(x float64, y float64) float64 { return __utiny_math_mod(x, y) }
func Sin(x float64) float64 { return __utiny_math_sin(x) }
func Cos(x float64) float64 { return __utiny_math_cos(x) }
func NaN() float64 {
    z := 0.0
    return z / z
}
func IsNaN(x float64) bool { return x != x }
func Max(x float64, y float64) float64 {
    if x > y { return x }
    return y
}
func Min(x float64, y float64) float64 {
    if x < y { return x }
    return y
}
func Hypot(p float64, q float64) float64 {
    return Sqrt(p*p + q*q)
}
func Inf(sign int) float64 {
    z := 0.0
    if sign >= 0 {
        return 1.0 / z
    }
    return -1.0 / z
}
func Nextafter(x float64, y float64) float64 {
    if x == y { return x }
    if x == 0.0 {
        if y > 0.0 { return 5e-324 }
        return -5e-324
    }
    eps := Abs(x) * 2.220446049250313e-16
    if eps == 0.0 { eps = 5e-324 }
    if y > x { return x + eps }
    return x - eps
}
func Ldexp(frac float64, exp int) float64 {
    if frac == 0.0 || exp == 0 { return frac }
    if exp > 0 {
        for i := 0; i < exp; i++ {
            frac = frac * 2.0
        }
        return frac
    }
    for i := 0; i < -exp; i++ {
        frac = frac * 0.5
    }
    return frac
}
func Pow10(n int) float64 {
    if n == 0 { return 1.0 }
    neg := false
    if n < 0 {
        neg = true
        n = -n
    }
    res := 1.0
    base := 10.0
    for n > 0 {
        if (n & 1) != 0 {
            res = res * base
        }
        base = base * base
        n = n >> 1
    }
    if neg { return 1.0 / res }
    return res
}
func Log(x float64) float64 {
    if x <= 0.0 { return NaN() }
    if x == 1.0 { return 0.0 }
    k := 0.0
    for x >= 2.0 {
        x = x * 0.5
        k = k + 1.0
    }
    for x < 1.0 {
        x = x * 2.0
        k = k - 1.0
    }
    t := (x - 1.0) / (x + 1.0)
    t2 := t * t
    sum := 0.0
    term := t
    for n := 1.0; n <= 41.0; n = n + 2.0 {
        sum = sum + term / n
        term = term * t2
    }
    return 2.0*sum + k*0.6931471805599453
}
func Log2(x float64) float64 {
    return Log(x) / 0.6931471805599453
}
func Log10(x float64) float64 {
    return Log(x) / 2.302585092994046
}
func Exp(x float64) float64 {
    if x == 0.0 { return 1.0 }
    neg := false
    if x < 0.0 {
        neg = true
        x = -x
    }
    k := int(x / 0.6931471805599453)
    r := x - float64(k)*0.6931471805599453
    sum := 1.0
    term := 1.0
    for n := 1.0; n <= 25.0; n = n + 1.0 {
        term = term * r / n
        sum = sum + term
    }
    for i := 0; i < k; i++ {
        sum = sum * 2.0
    }
    if neg { return 1.0 / sum }
    return sum
}
func Exp2(x float64) float64 {
    return Exp(x * 0.6931471805599453)
}
"#;
