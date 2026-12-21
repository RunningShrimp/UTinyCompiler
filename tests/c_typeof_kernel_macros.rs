//! r18-c18: `__typeof__(expr)` synthesis in `c11-native/0.5` kernel macros.
//!
//! Two kernel walls:
//! - Member chains that pass through a `C11Type::Aligned` wrapper
//!   (`drivers/virtio/virtio_ring.c:281/287/294/300`:
//!   `READ_ONCE(vq->split.vring.used->idx)` where `vring_used_t` is an
//!   `__aligned` typedef; `kernel/time/clocksource.c:369`:
//!   `READ_ONCE(wd->csd.node.u_flags)` where `call_single_data_t` is an
//!   `__aligned` typedef with an anonymous union member). Before the fix
//!   `typeof_helpers::member_field_type` matched only bare `Struct`/`Union`
//!   and rejected the aligned member with
//!   `E-C11-SYNTAX unknown member in typeof(...) expression`.
//! - `kernel/events/core.c:10551` `round_down()` / `__round_mask()`:
//!   `#define __round_mask(x, y) ((__typeof__(x))((y)-1))` with
//!   `U16_MAX = ((u16)~0U)`. The cast parser only recognized expression
//!   operands starting with `(`, literals/identifiers or `sizeof`, so the
//!   unary `~` stayed unconsumed and the outer `typeof` reported
//!   `E-C11-SYNTAX expected symbol )`. Mixed `UShort - ULong` arithmetic
//!   also fell back to `int` instead of the usual arithmetic conversion
//!   (`unsigned long`), which would narrow `__round_mask`'s cast.
//!
//! Negative guards pin the existing diagnostics: a truly absent member and
//! an undeclared identifier must still fail, and typeof must not silently
//! synthesize `int`.

mod common;

use utiny_compiler::{ProjectInput, Session};

use common::lir_testkit::TempProject;

const NATIVE: &str = "c11-native/0.5";

/// Kernel shapes from `virtio_ring.c` and `clocksource.c`: aligned struct
/// typedefs (`vring_used_t`, `call_single_data_t`), a pointer field whose
/// target is the aligned typedef, and an anonymous union member chain.
const ALIGNED_MEMBER_CHAINS: &str = r#"#define __aligned(x) __attribute__((__aligned__(x)))
typedef unsigned int u32;
typedef unsigned short u16;
typedef unsigned long long u64;

struct vring_used_elem {
	u32 id;
	u32 len;
};
typedef struct vring_used_elem __aligned(4) vring_used_elem_t;
struct vring_used {
	u16 flags;
	u16 idx;
	vring_used_elem_t ring[];
};
typedef struct vring_used __aligned(4) vring_used_t;
typedef struct vring_desc {
	u64 addr;
	u32 len;
	u16 flags;
	u16 next;
} vring_desc_t __aligned(16);
struct vring {
	unsigned int num;
	vring_desc_t *desc;
	vring_used_t *used;
};
struct vring_virtqueue_split {
	struct vring vring;
};
struct vring_virtqueue {
	union {
		struct vring_virtqueue_split split;
	};
};

struct watchdog_node {
	union {
		unsigned int u_flags;
	};
};
typedef struct {
	struct watchdog_node node;
} call_single_data_t __aligned(16);
struct watchdog_cpu_data {
	call_single_data_t csd;
};

typedef struct {
	unsigned short idx;
} inner_t __aligned(8);
struct outer {
	inner_t in;
};

#define READ_ONCE(x) (*(const volatile __typeof__(x) *)&(x))

static u16 probe_vring(const struct vring_virtqueue *vq, int idx)
{
	__typeof__(vq->split.vring.used->idx) a = vq->split.vring.used->idx;
	__typeof__(vq->split.vring.used->ring[idx].len) b =
		vq->split.vring.used->ring[idx].len;
	_Static_assert(sizeof(__typeof__(vq->split.vring.used->idx)) == 2,
		       "used idx is u16");
	_Static_assert(sizeof(__typeof__(vq->split.vring.used->ring[0].len)) == 4,
		       "ring len is u32");
	return (u16)(READ_ONCE(vq->split.vring.used->idx) + a + b);
}

static unsigned int probe_csd(struct watchdog_cpu_data *wd)
{
	__typeof__(wd->csd.node.u_flags) f = wd->csd.node.u_flags;
	_Static_assert(sizeof(__typeof__(wd->csd.node.u_flags)) == 4,
		       "u_flags is unsigned int");
	return READ_ONCE(wd->csd.node.u_flags) + f;
}

static int probe_outer(struct outer *o)
{
	__typeof__(o->in.idx) i = o->in.idx;
	_Static_assert(sizeof(__typeof__(o->in.idx)) == 2, "inner idx is u16");
	return i;
}

int use(struct vring_virtqueue *vq, struct watchdog_cpu_data *wd, struct outer *o)
{
	return (int)(probe_vring(vq, 0) + probe_csd(wd) + probe_outer(o));
}
"#;

/// `include/linux/math.h` `round_down` / `__round_mask` and
/// `include/linux/limits.h` `U16_MAX`, plus the mixed-width static asserts
/// that pin usual arithmetic conversions.
const ROUND_DOWN_MACROS: &str = r#"typedef unsigned short u16;
typedef unsigned long u64;
#define U16_MAX ((u16)~0U)
#define __round_mask(x, y) ((__typeof__(x))((y)-1))
#define round_down(x, y) ((x) & ~__round_mask(x, y))

struct perf_callchain_deferred_event {
	struct {
		u64 cookie;
	} event;
};

static int check_types(u16 a, u64 b)
{
	_Static_assert(sizeof(__typeof__((u16)~0U)) == sizeof(u16),
		       "cast unary ~ is UShort");
	_Static_assert(sizeof(__typeof__(a - b)) == sizeof(u64),
		       "UShort - ULong follows usual arithmetic conversions");
	_Static_assert(sizeof(__typeof__(U16_MAX - sizeof(u64))) == sizeof(u64),
		       "U16_MAX - sizeof is ULong");
	_Static_assert(sizeof(__typeof__(round_down(U16_MAX - sizeof(u64) - 1,
						     sizeof(u64)))) == sizeof(u64),
		       "round_down result stays as wide as x");
	return 0;
}

static u16 probe(struct perf_callchain_deferred_event *deferred_event,
		 unsigned int id_size, u64 nr)
{
	u16 size, max_payload;
	id_size = id_size ? 2 : 0;
	max_payload = round_down(U16_MAX - sizeof(deferred_event->event) -
				 sizeof(u64) - id_size, sizeof(u64));
	nr = nr < max_payload / sizeof(u64) ? nr : max_payload / sizeof(u64);
	size = sizeof(deferred_event->event) + sizeof(u64) + nr * sizeof(u64);
	return size;
}

int use(struct perf_callchain_deferred_event *e, unsigned int id, u64 nr,
	u16 a, u64 b)
{
	return (int)(probe(e, id, nr) + check_types(a, b));
}
"#;

fn manifest_in(p: &TempProject, src: &str) -> ProjectInput {
    p.write("main.c", src);
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"{NATIVE}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":false}}"
        ),
    );
    ProjectInput::from_manifest_file(p.path().join("project.json")).expect("load manifest")
}

fn check_tu(tag: &str, src: &str) -> (bool, String) {
    let p = TempProject::new(tag);
    let res = Session::new().check(&manifest_in(&p, src));
    let diags = res
        .diagnostics
        .iter()
        .map(|d| format!("[{}] {}: {}", d.code, d.stage, d.message))
        .collect::<Vec<_>>()
        .join("\n");
    (res.ok, diags)
}

fn check_clean(tag: &str, src: &str) {
    let (ok, diags) = check_tu(tag, src);
    assert!(ok, "{tag} must pass check:\n{diags}");
}

/// TEST-C-TYPEOF-KERNEL-MACROS-01: aligned typedef members (`used->idx`,
/// `csd.node.u_flags`, `o->in.idx`) and nested member chains resolve inside
/// `typeof(...)`.
#[test]
fn aligned_member_chains_check_clean() {
    check_clean("typeof-kernel-aligned-chains", ALIGNED_MEMBER_CHAINS);
}

/// TEST-C-TYPEOF-KERNEL-MACROS-02: `round_down` / `__round_mask` expands to
/// a `typeof` cast over `U16_MAX - sizeof(...) - id_size`, and mixed-width
/// arithmetic keeps the wider C type.
#[test]
fn round_down_macro_check_clean() {
    check_clean("typeof-kernel-round-down", ROUND_DOWN_MACROS);
}

/// Guard: a truly absent member on a plain (non-aligned) struct keeps the
/// exact W5-C diagnostic instead of being folded away.
#[test]
fn unknown_member_still_reported() {
    let (ok, diags) = check_tu(
        "typeof-kernel-neg-member",
        "struct plain { int x; };\n\
         int f(struct plain *p) { __typeof__(p->missing) v = 0; return v; }\n",
    );
    assert!(!ok, "unknown member must fail check");
    assert!(
        diags.contains("unknown member in typeof(...) expression"),
        "expected the unknown-member diagnostic, got:\n{diags}"
    );
}

/// Guard: an undeclared identifier in `typeof(...)` keeps
/// E-C11-DECLARATION and does not fall back to `int`.
#[test]
fn unknown_identifier_still_reported() {
    let (ok, diags) = check_tu(
        "typeof-kernel-neg-ident",
        "int f(void) { __typeof__(undeclared_name) v = 0; return v; }\n",
    );
    assert!(!ok, "undeclared identifier must fail check");
    assert!(
        diags.contains("E-C11-DECLARATION") && diags.contains("unknown identifier undeclared_name"),
        "expected the undeclared-identifier diagnostic, got:\n{diags}"
    );
}
