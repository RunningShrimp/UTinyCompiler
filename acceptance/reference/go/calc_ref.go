// Reference-toolchain build of the Go module (go1.27.3 + cgo).
//
// The utiny app's src/calc.go targets the go1/0.3 frontend, whose exported
// symbol is derived from the capitalized function name (SPEC-ABI-001 11.2).
// The reference build has to reach the same plain C symbol through cgo, so the
// semantics are mirrored here rather than the source reused verbatim.

package main

/*
#include <stdint.h>
*/
import "C"

//export GoChecksum
func GoChecksum(v C.longlong) C.longlong {
	return v*2 + 1
}

// mix stays private here exactly as in the utiny app: it must never become a
// linkable C symbol.
func mix(v int) int {
	return v + 7
}

func main() {}
