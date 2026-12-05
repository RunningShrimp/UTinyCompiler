pub(super) const GO_STD_STRINGS: &str = r#"package strings

func HasPrefix(s string, prefix string) bool {
    return len(s) >= len(prefix) && s[:len(prefix)] == prefix
}

func HasSuffix(s string, suffix string) bool {
    return len(s) >= len(suffix) && s[len(s)-len(suffix):] == suffix
}

func Index(s string, substr string) int {
    n := len(substr)
    if n == 0 { return 0 }
    if n > len(s) { return -1 }
    for i := 0; i <= len(s)-n; i++ {
        if s[i:i+n] == substr {
            return i
        }
    }
    return -1
}

func Contains(s string, substr string) bool {
    return Index(s, substr) >= 0
}

func Split(s string, sep string) []string {
    out := make([]string, 0)
    if len(sep) == 0 {
        for i := 0; i < len(s); i++ {
            out = append(out, s[i:i+1])
        }
        return out
    }
    start := 0
    for start <= len(s) {
        idx := Index(s[start:], sep)
        if idx < 0 {
            out = append(out, s[start:])
            break
        }
        out = append(out, s[start:start+idx])
        start = start + idx + len(sep)
    }
    return out
}

func Join(elems []string, sep string) string {
    if len(elems) == 0 { return "" }
    out := elems[0]
    for i := 1; i < len(elems); i++ {
        out = out + sep + elems[i]
    }
    return out
}

func Repeat(s string, count int) string {
    out := ""
    for i := 0; i < count; i++ {
        out = out + s
    }
    return out
}

func IndexRune(s string, r rune) int {
    return Index(s, string(r))
}

func ToLower(s string) string {
    b := []byte(s)
    for i := 0; i < len(b); i++ {
        if b[i] >= 65 && b[i] <= 90 {
            b[i] = b[i] + 32
        }
    }
    return string(b)
}

func ToUpper(s string) string {
    b := []byte(s)
    for i := 0; i < len(b); i++ {
        if b[i] >= 97 && b[i] <= 122 {
            b[i] = b[i] - 32
        }
    }
    return string(b)
}

func TrimSpace(s string) string {
    lo := 0
    hi := len(s)
    for lo < hi && (s[lo] == 32 || s[lo] == 9 || s[lo] == 10 || s[lo] == 13) {
        lo++
    }
    for hi > lo && (s[hi-1] == 32 || s[hi-1] == 9 || s[hi-1] == 10 || s[hi-1] == 13) {
        hi--
    }
    return s[lo:hi]
}

func Compare(a string, b string) int {
    if a < b { return -1 }
    if a > b { return 1 }
    return 0
}

type Builder struct {
    buf []byte
}

func (b *Builder) WriteByte(c byte) error {
    b.buf = append(b.buf, c)
    return nil
}

func (b *Builder) Write(p []byte) (int, error) {
    for i := 0; i < len(p); i++ {
        b.buf = append(b.buf, p[i])
    }
    return len(p), nil
}

func (b *Builder) WriteString(s string) (int, error) {
    for i := 0; i < len(s); i++ {
        b.buf = append(b.buf, s[i])
    }
    return len(s), nil
}

func (b *Builder) WriteRune(r rune) (int, error) {
    s := string(r)
    return b.WriteString(s)
}

func (b *Builder) String() string {
    return string(b.buf)
}

func (b *Builder) Len() int {
    return len(b.buf)
}

func (b *Builder) Grow(n int) {
    _ = n
}

func (b *Builder) Reset() {
    b.buf = nil
}
"#;

pub(super) const GO_STD_BYTES: &str = r#"package bytes

func Equal(a []byte, b []byte) bool {
    if len(a) != len(b) { return false }
    for i := 0; i < len(a); i++ {
        if a[i] != b[i] { return false }
    }
    return true
}

func Compare(a []byte, b []byte) int {
    n := len(a)
    if len(b) < n { n = len(b) }
    for i := 0; i < n; i++ {
        if a[i] < b[i] { return -1 }
        if a[i] > b[i] { return 1 }
    }
    if len(a) < len(b) { return -1 }
    if len(a) > len(b) { return 1 }
    return 0
}

func TrimSpace(s []byte) []byte {
    lo := 0
    hi := len(s)
    for lo < hi && (s[lo] == 32 || s[lo] == 9 || s[lo] == 10 || s[lo] == 13) {
        lo++
    }
    for hi > lo && (s[hi-1] == 32 || s[hi-1] == 9 || s[hi-1] == 10 || s[hi-1] == 13) {
        hi--
    }
    return s[lo:hi]
}

func Contains(b []byte, sub []byte) bool {
    return Index(b, sub) >= 0
}

func Index(b []byte, sub []byte) int {
    n := len(sub)
    if n == 0 { return 0 }
    if n > len(b) { return -1 }
    for i := 0; i <= len(b)-n; i++ {
        if Equal(b[i:i+n], sub) { return i }
    }
    return -1
}

type Buffer struct {
    buf []byte
}

func (b *Buffer) WriteByte(c byte) error {
    b.buf = append(b.buf, c)
    return nil
}

func (b *Buffer) Write(p []byte) (int, error) {
    for i := 0; i < len(p); i++ {
        b.buf = append(b.buf, p[i])
    }
    return len(p), nil
}

func (b *Buffer) WriteString(s string) (int, error) {
    for i := 0; i < len(s); i++ {
        b.buf = append(b.buf, s[i])
    }
    return len(s), nil
}

func (b *Buffer) WriteRune(r rune) (int, error) {
    return b.WriteString(string(r))
}

func (b *Buffer) Bytes() []byte {
    return b.buf
}

func (b *Buffer) String() string {
    return string(b.buf)
}

func (b *Buffer) Len() int {
    return len(b.buf)
}

func (b *Buffer) Grow(n int) {
    _ = n
}

func (b *Buffer) Reset() {
    b.buf = nil
}
"#;

pub(super) const GO_STD_STRCONV: &str = r#"package strconv

func Itoa(i int) string {
    return __utiny_fmt_i64(i)
}

func Atoi(s string) (int, bool) {
    return __utiny_parse_i64(s)
}

func FormatInt(i int64, base int) string {
    if base == 10 {
        return __utiny_fmt_i64(int(i))
    }
    return __utiny_fmt_i64(int(i))
}

func AppendInt(dst []byte, i int64, base int) []byte {
    s := FormatInt(i, base)
    for k := 0; k < len(s); k++ {
        dst = append(dst, s[k])
    }
    return dst
}

func FormatFloat(f float64) string {
    return __utiny_fmt_f64(f)
}

func ParseFloat(s string, bitSize int) (float64, bool) {
    _ = bitSize
    return __utiny_parse_f64(s)
}

func FormatBool(b bool) string {
    if b { return "true" }
    return "false"
}
"#;
