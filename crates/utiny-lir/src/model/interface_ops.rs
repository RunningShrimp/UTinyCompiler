use super::*;

/// A method visible through an interface handle: the signature a call site
/// names plus the program function index that implements it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LirIfaceMethod {
    pub name: String,
    pub params: Vec<LirType>,
    pub results: Vec<LirType>,
    pub function: usize,
}

/// The signature part of a method, without its implementation: a call site
/// names the method to dispatch, and an interface-to-interface type assertion
/// states the methods the target interface requires.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LirIfaceMethodSig {
    pub name: String,
    pub params: Vec<LirType>,
    pub results: Vec<LirType>,
}

/// What a type assertion tests a handle against.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum LirIfaceTarget {
    /// The handle's concrete IR type must equal this type id.
    Concrete(u32),
    /// The handle's concrete type must implement every listed method; an
    /// empty list accepts any non-nil concrete value (`any`).
    Interface(Vec<LirIfaceMethodSig>),
}

/// One operation over an opaque interface handle (IR v2 `MakeInterface` /
/// `WidenInterface` / `CallInterfaceAt` / `TypeAssertAt` / `InterfaceTypeId`).
///
/// A handle is a `Ptr`: the LIR keeps the interface runtime opaque, and the
/// handle carries its concrete type id plus every method that concrete type
/// implements. Widening is therefore a pass-through of the same handle, and a
/// call site names the method by signature rather than by an itable index, so
/// the same handle keeps working after any number of widenings. Handle 0 is
/// the nil interface.
///
/// Like `MapGetAt`, `TypeAssertAt` pushes a value and then an `ok` bool while
/// LIR has one definition per instruction, so lowering emits `Assert` followed
/// by `Has` (two assertions over the same unchanged handle).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum LirInterfaceOp {
    /// Wrap the payload in a fresh handle carrying the concrete type id and
    /// every method that type implements.
    Make {
        concrete_ty: u32,
        methods: Vec<LirIfaceMethod>,
    },
    /// Re-type a handle to a broader interface; no data moves.
    Widen,
    /// Call a method through the handle; the first operand is the handle,
    /// then the method parameters in push order. The implementation receives
    /// the payload as its first parameter.
    Call {
        method: LirIfaceMethodSig,
        result: Option<LirType>,
    },
    /// Assert the handle's concrete type. On a mismatch a checked assertion
    /// defines a zero value and an unchecked one traps.
    Assert {
        target: LirIfaceTarget,
        checked: bool,
        value: LirType,
    },
    /// Whether the same assertion would succeed; no payload is produced.
    Has { target: LirIfaceTarget },
    /// The concrete type id of the handle, 0 for nil (`InterfaceTypeId`).
    TypeId,
}

impl LirInterfaceOp {
    /// Number of operands the instruction reads, in push order.
    pub fn arity(&self) -> usize {
        match self {
            LirInterfaceOp::Make { .. }
            | LirInterfaceOp::Widen
            | LirInterfaceOp::Assert { .. }
            | LirInterfaceOp::Has { .. }
            | LirInterfaceOp::TypeId => 1,
            LirInterfaceOp::Call { method, .. } => 1 + method.params.len(),
        }
    }

    /// The SSA result type of a value-producing op.
    pub fn result_ty(&self) -> Option<LirType> {
        match self {
            LirInterfaceOp::Make { .. } | LirInterfaceOp::Widen => Some(LirType::Ptr),
            LirInterfaceOp::Call { result, .. } => *result,
            LirInterfaceOp::Assert { value, .. } => Some(*value),
            LirInterfaceOp::Has { .. } => Some(LirType::Bool),
            LirInterfaceOp::TypeId => Some(LirType::I64),
        }
    }
}
