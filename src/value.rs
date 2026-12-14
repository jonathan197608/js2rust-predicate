//! The value model: the external data cursor ([`Data`]) and the internal value used
//! during evaluation (`Val`).

/// The kind of a value.
///
/// Real data never contains `Undefined`: a missing key is expressed by [`Data::get`]
/// returning `None`, which the evaluator maps to `Val::Undefined` internally.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// JSON `null`.
    Null,
    /// Boolean.
    Bool,
    /// Number. Integers and floats are both handled as `f64` (JS semantics).
    Number,
    /// String.
    String,
    /// Array.
    Array,
    /// Object.
    Object,
}

/// A read-only data cursor.
///
/// The cursor must be `Copy` (usually it only wraps a reference). The evaluator copies it
/// repeatedly while evaluating an expression, never takes ownership and never allocates.
///
/// The lifetime `'a` describes the underlying data and lets [`Data::as_str`] borrow the
/// original string instead of copying it, which is the precondition for allocation-free
/// evaluation.
///
/// Implementations must keep [`Data::kind`] consistent with the matching `as_*` methods; on
/// a mismatch the evaluator silently uses a fallback value (`false` / `NaN` / `""`) instead
/// of correcting the adapter.
///
/// # Example
///
/// ```ignore
/// #[derive(Clone, Copy)]
/// pub struct Json<'a>(&'a serde_json::Value);
///
/// impl<'a> js2rust_predicate::Data<'a> for Json<'a> {
///     fn kind(&self) -> Kind { /* ... */ }
///     fn get(&self, key: &str) -> Option<Self> {
///         self.0.as_object()?.get(key).map(Json)
///     }
///     fn as_str(&self) -> Option<&'a str> { self.0.as_str() }
///     // ...
/// }
/// ```
// `len` 只用于 `.length`，这里没有"空"的单一语义，不提供 is_empty
#[allow(clippy::len_without_is_empty)]
pub trait Data<'a>: Copy {
    /// The kind of the current node.
    fn kind(&self) -> Kind;

    /// Looks up an object key. Returns `None` when the key is absent, which corresponds to
    /// JS `undefined`.
    fn get(&self, key: &str) -> Option<Self>;

    /// Looks up an array index. Returns `None` when out of bounds.
    fn at(&self, index: usize) -> Option<Self>;

    /// Number of array elements; the UTF-16 code-unit length for a string; `0` otherwise.
    fn len(&self) -> usize;

    /// The string value.
    fn as_str(&self) -> Option<&'a str>;

    /// The numeric value. Implementations must cover both integers and floats.
    fn as_f64(&self) -> Option<f64>;

    /// The boolean value.
    fn as_bool(&self) -> Option<bool>;
}

/// A value during evaluation: a data borrow, a literal, or an intermediate result.
#[derive(Clone, Copy)]
pub(crate) enum Val<'a, D: Data<'a>> {
    /// `undefined` (missing key)
    Undefined,
    /// `null`
    Null,
    /// Boolean
    Bool(bool),
    /// Number
    Num(f64),
    /// A borrowed string
    Str(&'a str),
    /// An array cursor
    Arr(D),
    /// An object cursor
    Obj(D),
    /// A Date object: keeps epoch milliseconds (as an integer) but retains "reference type"
    /// semantics.
    ///
    /// It cannot simply decay to `Num`: in JS a Date is an object, always truthy, `===`
    /// compares references and `==`/stringification go through the Date `ToPrimitive`;
    /// decaying to a number would silently rewrite those contexts.
    Date(f64),
    /// An empty object (the placeholder for absent `params`, where production would use
    /// `JSON.parse("{}")`).
    ///
    /// It has no backing data cursor: every property read yields `undefined`, exactly like an
    /// empty object.
    EmptyObj,
    /// Optional chaining short-circuited at some segment: semantically `undefined`, but later
    /// chain nodes must pass it through untouched instead of reporting "dereference of an
    /// empty base" (`item?.a.length` is entirely undefined when `item` is null).
    ///
    /// It only flows between chain nodes; `eval::norm` normalizes it to `Undefined` before
    /// any comparison or truthiness test.
    ShortCircuit,
}

impl<'a, D: Data<'a>> std::fmt::Debug for Val<'a, D> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Val::Undefined => f.write_str("undefined"),
            Val::Null => f.write_str("null"),
            Val::Bool(b) => write!(f, "{b}"),
            Val::Num(n) => write!(f, "{n}"),
            Val::Str(s) => write!(f, "{s:?}"),
            Val::Arr(_) => f.write_str("[array]"),
            Val::Obj(_) => f.write_str("{object}"),
            Val::Date(n) => write!(f, "Date({n})"),
            Val::EmptyObj => f.write_str("{}"),
            Val::ShortCircuit => f.write_str("undefined"),
        }
    }
}
