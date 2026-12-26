use utiny_base::source::digest_bytes;

// --- go_std_math_bits ---
const GO_STD_MATH_BITS: &str = r#"package bits

const UintSize = 64

func OnesCount64(x uint64) int {
    c := 0
    for x != 0 {
        x = x & (x - 1)
        c = c + 1
    }
    return c
}

func OnesCount32(x uint32) int { return OnesCount64(uint64(x)) }
func OnesCount16(x uint16) int { return OnesCount64(uint64(x)) }
func OnesCount8(x uint8) int   { return OnesCount64(uint64(x)) }
func OnesCount(x uint) int     { return OnesCount64(uint64(x)) }

func LeadingZeros64(x uint64) int {
    if x == 0 {
        return 64
    }
    n := 0
    for i := 63; i >= 0; i-- {
        if (x>>uint(i))&1 != 0 {
            return n
        }
        n = n + 1
    }
    return 64
}

func LeadingZeros32(x uint32) int { return LeadingZeros64(uint64(x)) - 32 }
func LeadingZeros16(x uint16) int { return LeadingZeros64(uint64(x)) - 48 }
func LeadingZeros8(x uint8) int   { return LeadingZeros64(uint64(x)) - 56 }
func LeadingZeros(x uint) int     { return LeadingZeros64(uint64(x)) }

func TrailingZeros64(x uint64) int {
    if x == 0 {
        return 64
    }
    n := 0
    for n < 64 && (x>>uint(n))&1 == 0 {
        n = n + 1
    }
    return n
}

func TrailingZeros32(x uint32) int {
    if x == 0 {
        return 32
    }
    return TrailingZeros64(uint64(x))
}

func TrailingZeros16(x uint16) int {
    if x == 0 {
        return 16
    }
    return TrailingZeros64(uint64(x))
}

func TrailingZeros8(x uint8) int {
    if x == 0 {
        return 8
    }
    return TrailingZeros64(uint64(x))
}

func TrailingZeros(x uint) int { return TrailingZeros64(uint64(x)) }

func Len64(x uint64) int { return 64 - LeadingZeros64(x) }
func Len32(x uint32) int { return 32 - LeadingZeros32(x) }
func Len16(x uint16) int { return 16 - LeadingZeros16(x) }
func Len8(x uint8) int   { return 8 - LeadingZeros8(x) }
func Len(x uint) int     { return Len64(uint64(x)) }

func RotateLeft64(x uint64, k int) uint64 {
    s := uint(k & 63)
    return (x << s) | (x >> (64 - s))
}

func RotateLeft32(x uint32, k int) uint32 {
    s := uint(k & 31)
    return (x << s) | (x >> (32 - s))
}

func RotateLeft16(x uint16, k int) uint16 {
    s := uint(k & 15)
    return (x << s) | (x >> (16 - s))
}

func RotateLeft8(x uint8, k int) uint8 {
    s := uint(k & 7)
    return (x << s) | (x >> (8 - s))
}

func RotateLeft(x uint, k int) uint { return uint(RotateLeft64(uint64(x), k)) }

func ReverseBytes16(x uint16) uint16 {
    return (x << 8) | (x >> 8)
}

func ReverseBytes32(x uint32) uint32 {
    return ((x & 0x000000ff) << 24) | ((x & 0x0000ff00) << 8) | ((x & 0x00ff0000) >> 8) | ((x & 0xff000000) >> 24)
}

func ReverseBytes64(x uint64) uint64 {
    lo := uint64(ReverseBytes32(uint32(x)))
    hi := uint64(ReverseBytes32(uint32(x >> 32)))
    return (lo << 32) | hi
}
"#;

const GO_STD_HASH: &str = r#"package hash

type Hash interface {
    Write(p []byte) (int, error)
    Sum(b []byte) []byte
    Reset()
    Size() int
    BlockSize() int
}

type Hash32 interface {
    Write(p []byte) (int, error)
    Sum(b []byte) []byte
    Reset()
    Size() int
    BlockSize() int
    Sum32() uint32
}

type Hash64 interface {
    Write(p []byte) (int, error)
    Sum(b []byte) []byte
    Reset()
    Size() int
    BlockSize() int
    Sum64() uint64
}
"#;

const GO_STD_ENCODING_BINARY: &str = r#"package binary

type ByteOrder interface {
    Uint16(b []byte) uint16
    Uint32(b []byte) uint32
    Uint64(b []byte) uint64
    PutUint16(b []byte, v uint16)
    PutUint32(b []byte, v uint32)
    PutUint64(b []byte, v uint64)
}

type littleEndian struct{}
type bigEndian struct{}

var LittleEndian littleEndian
var BigEndian bigEndian

func (littleEndian) Uint16(b []byte) uint16 {
    return uint16(b[0]) | (uint16(b[1]) << 8)
}

func (littleEndian) PutUint16(b []byte, v uint16) {
    b[0] = byte(v)
    b[1] = byte(v >> 8)
}

func (littleEndian) Uint32(b []byte) uint32 {
    return uint32(b[0]) | (uint32(b[1]) << 8) | (uint32(b[2]) << 16) | (uint32(b[3]) << 24)
}

func (littleEndian) PutUint32(b []byte, v uint32) {
    b[0] = byte(v)
    b[1] = byte(v >> 8)
    b[2] = byte(v >> 16)
    b[3] = byte(v >> 24)
}

func (littleEndian) Uint64(b []byte) uint64 {
    lo := uint64(b[0]) | (uint64(b[1]) << 8) | (uint64(b[2]) << 16) | (uint64(b[3]) << 24)
    hi := uint64(b[4]) | (uint64(b[5]) << 8) | (uint64(b[6]) << 16) | (uint64(b[7]) << 24)
    return lo | (hi << 32)
}

func (littleEndian) PutUint64(b []byte, v uint64) {
    b[0] = byte(v)
    b[1] = byte(v >> 8)
    b[2] = byte(v >> 16)
    b[3] = byte(v >> 24)
    b[4] = byte(v >> 32)
    b[5] = byte(v >> 40)
    b[6] = byte(v >> 48)
    b[7] = byte(v >> 56)
}

func (bigEndian) Uint16(b []byte) uint16 {
    return uint16(b[1]) | (uint16(b[0]) << 8)
}

func (bigEndian) PutUint16(b []byte, v uint16) {
    b[0] = byte(v >> 8)
    b[1] = byte(v)
}

func (bigEndian) Uint32(b []byte) uint32 {
    return uint32(b[3]) | (uint32(b[2]) << 8) | (uint32(b[1]) << 16) | (uint32(b[0]) << 24)
}

func (bigEndian) PutUint32(b []byte, v uint32) {
    b[0] = byte(v >> 24)
    b[1] = byte(v >> 16)
    b[2] = byte(v >> 8)
    b[3] = byte(v)
}

func (bigEndian) Uint64(b []byte) uint64 {
    hi := uint64(b[3]) | (uint64(b[2]) << 8) | (uint64(b[1]) << 16) | (uint64(b[0]) << 24)
    lo := uint64(b[7]) | (uint64(b[6]) << 8) | (uint64(b[5]) << 16) | (uint64(b[4]) << 24)
    return (hi << 32) | lo
}

func (bigEndian) PutUint64(b []byte, v uint64) {
    b[0] = byte(v >> 56)
    b[1] = byte(v >> 48)
    b[2] = byte(v >> 40)
    b[3] = byte(v >> 32)
    b[4] = byte(v >> 24)
    b[5] = byte(v >> 16)
    b[6] = byte(v >> 8)
    b[7] = byte(v)
}
"#;

// --- go_std_sort ---
const GO_STD_SORT: &str = r#"package sort

type Interface interface {
    Len() int
    Less(i int, j int) bool
    Swap(i int, j int)
}

func Sort(data Interface) {
    n := data.Len()
    for i := 1; i < n; i++ {
        for j := i; j > 0 && data.Less(j, j-1); j-- {
            data.Swap(j, j-1)
        }
    }
}

func Stable(data Interface) {
    Sort(data)
}

func Ints(x []int) {
    for i := 1; i < len(x); i++ {
        key := x[i]
        j := i - 1
        for j >= 0 && x[j] > key {
            x[j+1] = x[j]
            j--
        }
        x[j+1] = key
    }
}

func Strings(x []string) {
    for i := 1; i < len(x); i++ {
        key := x[i]
        j := i - 1
        for j >= 0 && x[j] > key {
            x[j+1] = x[j]
            j--
        }
        x[j+1] = key
    }
}

func IntsAreSorted(x []int) bool {
    for i := 1; i < len(x); i++ {
        if x[i] < x[i-1] { return false }
    }
    return true
}

type reverseSorter struct {
    Interface
}

func (r reverseSorter) Len() int {
    return r.Interface.Len()
}

func (r reverseSorter) Less(i, j int) bool {
    return r.Interface.Less(j, i)
}

func (r reverseSorter) Swap(i, j int) {
    r.Interface.Swap(i, j)
}

func Reverse(data Interface) Interface {
    return reverseSorter{data}
}

func Slice[E any](x []E, less func(i, j int) bool) {
    n := len(x)
    for i := 1; i < n; i++ {
        for j := i; j > 0 && less(j, j-1); j-- {
            tmp := x[j]
            x[j] = x[j-1]
            x[j-1] = tmp
        }
    }
}

func Search(n int, f func(int) bool) int {
    i := 0
    j := n
    for i < j {
        h := i + (j-i)/2
        if !f(h) {
            i = h + 1
        } else {
            j = h
        }
    }
    return i
}

func SearchInts(a []int, x int) int {
    return Search(len(a), func(i int) bool { return a[i] >= x })
}
"#;

const GO_STD_SLICES: &str = r#"package slices

import "cmp"

func Index[T comparable](s []T, v T) int {
    for i := 0; i < len(s); i++ {
        if s[i] == v { return i }
    }
    return -1
}

func Contains[T comparable](s []T, v T) bool {
    return Index(s, v) >= 0
}

func Equal[T comparable](a []T, b []T) bool {
    if len(a) != len(b) { return false }
    for i := 0; i < len(a); i++ {
        if a[i] != b[i] { return false }
    }
    return true
}

func Clone[T any](s []T) []T {
    if s == nil { return nil }
    out := make([]T, len(s))
    _ = copy(out, s)
    return out
}

func Collect[T any](s []T) []T {
    return s
}

func Reverse[T any](s []T) {
    for i := 0; i < len(s)/2; i++ {
        j := len(s) - 1 - i
        tmp := s[i]
        s[i] = s[j]
        s[j] = tmp
    }
}

func Sort[T cmp.Ordered](x []T) {
    for i := 1; i < len(x); i++ {
        key := x[i]
        j := i - 1
        for j >= 0 && x[j] > key {
            x[j+1] = x[j]
            j--
        }
        x[j+1] = key
    }
}

func SortFunc[T any](x []T, cmpFn func(a, b T) int) {
    for i := 1; i < len(x); i++ {
        key := x[i]
        j := i - 1
        for j >= 0 && cmpFn(x[j], key) > 0 {
            x[j+1] = x[j]
            j--
        }
        x[j+1] = key
    }
}

func Delete[T any](s []T, i int, j int) []T {
    out := make([]T, 0, len(s)-(j-i))
    for k := 0; k < i; k++ {
        out = append(out, s[k])
    }
    for k := j; k < len(s); k++ {
        out = append(out, s[k])
    }
    return out
}

func Insert[T any](s []T, i int, v ...T) []T {
    out := make([]T, 0, len(s)+len(v))
    for k := 0; k < i; k++ {
        out = append(out, s[k])
    }
    for k := 0; k < len(v); k++ {
        out = append(out, v[k])
    }
    for k := i; k < len(s); k++ {
        out = append(out, s[k])
    }
    return out
}

func SortFunc[T any](x []T, cmp func(T, T) int) {
    for i := 1; i < len(x); i++ {
        key := x[i]
        j := i - 1
        for j >= 0 && cmp(x[j], key) > 0 {
            x[j+1] = x[j]
            j--
        }
        x[j+1] = key
    }
}
"#;

const GO_STD_MAPS: &str = r#"package maps

func Keys[K comparable, V any](m map[K]V) []K {
    out := make([]K, 0, len(m))
    for k := range m {
        out = append(out, k)
    }
    return out
}

func Copy[K comparable, V any](dst map[K]V, src map[K]V) {
    for k, v := range src {
        dst[k] = v
    }
}

func Clone[K comparable, V any](m map[K]V) map[K]V {
    if m == nil { return nil }
    out := make(map[K]V)
    for k, v := range m {
        out[k] = v
    }
    return out
}

func Equal[K comparable, V comparable](a map[K]V, b map[K]V) bool {
    if len(a) != len(b) { return false }
    for k, va := range a {
        vb, ok := b[k]
        if !ok || va != vb { return false }
    }
    return true
}
"#;

// --- go_std_strings ---
const GO_STD_STRINGS: &str = r#"package strings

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

const GO_STD_BYTES: &str = r#"package bytes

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

const GO_STD_STRCONV: &str = r#"package strconv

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

// --- go_std_utf8 ---
const GO_STD_UTF8: &str = r#"package utf8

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

const GO_STD_FMT: &str = r#"package fmt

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

const GO_STD_ITER: &str = r#"package iter

type Seq[V any] func(yield func(V) bool)
type Seq2[K, V any] func(yield func(K, V) bool)
"#;

// --- virtual_go_stdlib_source_fn ---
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

const GO_STD_ERRORS: &str = r#"package errors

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

const GO_STD_CMP: &str = r#"package cmp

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

const GO_STD_MATH: &str = r#"package math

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
