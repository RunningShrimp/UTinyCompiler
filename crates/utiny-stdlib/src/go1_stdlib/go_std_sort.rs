pub(super) const GO_STD_SORT: &str = r#"package sort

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

pub(super) const GO_STD_SLICES: &str = r#"package slices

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

pub(super) const GO_STD_MAPS: &str = r#"package maps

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
