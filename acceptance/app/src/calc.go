// go1/0.3 module of the polyglot acceptance application.
//
// `GoChecksum` is exported because its capitalized name becomes a public
// utiny.abi.v1 export with the plain symbol name `GoChecksum`
// (SPEC-ABI-001 11.2). `mix` stays private on purpose: a lowercase top-level
// Go func must not reach the native link, and the acceptance harness asserts
// that a C caller declaring it fails to link.

package calc

// GoChecksum widens its input to the vm64 64-bit signed domain and mixes it.
func GoChecksum(v int) int {
	return v*2 + 1
}

// mix is private: it must never appear as an exported ABI symbol.
func mix(v int) int {
	return v + 7
}
