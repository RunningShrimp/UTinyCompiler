pub(super) const GO_STD_UTF8: &str = r#"package utf8

const RuneError = 65533
const MaxRune = 1114111

func DecodeRuneInString(s string) (rune, int) {
    n := len(s)
    if n == 0 {
        return RuneError, 0
    }
    b0 := s[0]
    if b0 < 128 {
        return rune(b0), 1
    }
    if b0 >= 194 && b0 <= 223 && n >= 2 {
        b1 := s[1]
        if (b1 & 192) == 128 {
            r := (rune(b0 & 31) << 6) | rune(b1 & 63)
            return r, 2
        }
    }
    if b0 >= 224 && b0 <= 239 && n >= 3 {
        b1 := s[1]
        b2 := s[2]
        if (b1 & 192) == 128 && (b2 & 192) == 128 {
            r := (rune(b0 & 15) << 12) | (rune(b1 & 63) << 6) | rune(b2 & 63)
            return r, 3
        }
    }
    if b0 >= 240 && b0 <= 244 && n >= 4 {
        b1 := s[1]
        b2 := s[2]
        b3 := s[3]
        if (b1 & 192) == 128 && (b2 & 192) == 128 && (b3 & 192) == 128 {
            r := (rune(b0 & 7) << 18) | (rune(b1 & 63) << 12) | (rune(b2 & 63) << 6) | rune(b3 & 63)
            return r, 4
        }
    }
    return RuneError, 1
}

func DecodeLastRuneInString(s string) (rune, int) {
    end := len(s)
    if end == 0 {
        return RuneError, 0
    }
    if s[end-1] < 128 {
        return rune(s[end-1]), 1
    }
    start := end - 1
    for start > 0 && (end-start) < 4 && (s[start] & 192) == 128 {
        start--
    }
    r, sz := DecodeRuneInString(s[start:end])
    if start+sz != end {
        return RuneError, 1
    }
    return r, sz
}

func DecodeRune(p []byte) (rune, int) {
    return DecodeRuneInString(string(p))
}

func DecodeLastRune(p []byte) (rune, int) {
    return DecodeLastRuneInString(string(p))
}

func EncodeRune(p []byte, r rune) int {
    if r < 128 {
        p[0] = byte(r)
        return 1
    }
    if r < 2048 {
        p[0] = byte(192 | (r >> 6))
        p[1] = byte(128 | (r & 63))
        return 2
    }
    if r < 65536 {
        p[0] = byte(224 | (r >> 12))
        p[1] = byte(128 | ((r >> 6) & 63))
        p[2] = byte(128 | (r & 63))
        return 3
    }
    p[0] = byte(240 | (r >> 18))
    p[1] = byte(128 | ((r >> 12) & 63))
    p[2] = byte(128 | ((r >> 6) & 63))
    p[3] = byte(128 | (r & 63))
    return 4
}

func RuneCountInString(s string) int {
    cnt := 0
    for i := 0; i < len(s); {
        _, sz := DecodeRuneInString(s[i:])
        if sz == 0 { break }
        i = i + sz
        cnt++
    }
    return cnt
}
"#;

pub(super) const GO_STD_FMT: &str = r#"package fmt

func __utiny_fmt_u64(v uint64) string {
    if v == 0 {
        return "0"
    }
    digits := "0123456789"
    out := ""
    for v > 0 {
        d := int(v % 10)
        out = digits[d:d+1] + out
        v = v / 10
    }
    return out
}

func __utiny_fmt_one(a any) string {
    switch v := a.(type) {
    case string:
        return v
    case int:
        return __utiny_fmt_i64(v)
    case int64:
        return __utiny_fmt_i64(int(v))
    case int32:
        return __utiny_fmt_i64(int(v))
    case int8:
        return __utiny_fmt_i64(int(v))
    case int16:
        return __utiny_fmt_i64(int(v))
    case uint:
        return __utiny_fmt_u64(uint64(v))
    case uint64:
        return __utiny_fmt_u64(v)
    case uint32:
        return __utiny_fmt_u64(uint64(v))
    case uint16:
        return __utiny_fmt_u64(uint64(v))
    case uint8:
        return __utiny_fmt_u64(uint64(v))
    case float64:
        return __utiny_fmt_f64(v)
    case float32:
        return __utiny_fmt_f64(float64(v))
    case bool:
        if v { return "true" }
        return "false"
    default:
        return "<value>"
    }
}

func Sprint(args ...any) string {
    out := ""
    for i := 0; i < len(args); i++ {
        if i > 0 {
            out = out + " "
        }
        out = out + __utiny_fmt_one(args[i])
    }
    return out
}

func Print(args ...any) int {
    return __utiny_write_stdout(Sprint(args...))
}

func Println(args ...any) int {
    return __utiny_write_stdout(Sprint(args...) + "\n")
}

func Sprintf(format string, args ...any) string {
    out := ""
    argIdx := 0
    i := 0
    for i < len(format) {
        if format[i] == '%' && i+1 < len(format) {
            next := format[i+1]
            if next == '%' {
                out = out + "%"
                i = i + 2
                continue
            }
            if argIdx < len(args) {
                val := __utiny_fmt_one(args[argIdx])
                if next == 'q' {
                    out = out + "\"" + val + "\""
                } else {
                    out = out + val
                }
                argIdx = argIdx + 1
                i = i + 2
                continue
            }
        }
        out = out + format[i:i+1]
        i = i + 1
    }
    return out
}

func Eprint(args ...any) int {
    return __utiny_write_stderr(Sprint(args...))
}

func Eprintln(args ...any) int {
    return __utiny_write_stderr(Sprint(args...) + "\n")
}

type fmtError struct {
    msg string
}

func (e fmtError) Error() string {
    return e.msg
}

func Errorf(format string, args ...any) error {
    return fmtError{msg: Sprintf(format, args...)}
}

type byteWriter interface {
    Write(p []byte) (int, error)
}

func Fprint(w byteWriter, args ...any) (int, error) {
    return w.Write([]byte(Sprint(args...)))
}

func Fprintln(w byteWriter, args ...any) (int, error) {
    return w.Write([]byte(Sprint(args...) + "\n"))
}

func Fprintf(w byteWriter, format string, args ...any) (int, error) {
    return w.Write([]byte(Sprintf(format, args...)))
}
"#;

pub(super) const GO_STD_ITER: &str = r#"package iter

type Seq[V any] func(yield func(V) bool)
type Seq2[K, V any] func(yield func(K, V) bool)
"#;
