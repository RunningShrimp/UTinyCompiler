// cpp20/0.1 module of the polyglot acceptance application.
//
// The namespaced helper stays internal; only the `extern "C"` wrapper reaches
// the utiny.abi.v1 export surface, because SPEC-ABI-001 exports plain C names
// only. A mangled C++ symbol in the export table would fail the ABI gate.

namespace {

int scale_by_three(int value) { return value * 3; }

}  // namespace

extern "C" int cpp_scale(int value) { return scale_by_three(value); }
