//! A constant container for literal arrays.
//!
//! It has two tiers by size (`HASH_THRESHOLD`):
//!
//! - **up to 31 elements**: sort at compile time and binary-search. That costs log₂N ≈ 2–5
//!   comparisons, is contiguous in memory and inlineable, and beats any hashing scheme;
//! - **32 elements or more**: a hash table. The hasher is a local FxHash instead of the
//!   default SipHash, whose fixed overhead (20–30 ns per call) is more expensive at this
//!   size than a few comparisons.
//!
//! The element type picks the comparison: strings by byte order, integers as `i64`,
//! non-integral floats by `f64::total_cmp`. Float arrays are never hashed (bitwise equality
//! of `f64` disagrees with numeric equality, and real predicates never take this shape).

use std::collections::HashSet;
use std::hash::{BuildHasherDefault, Hasher};

/// Beyond this size a hash table is used instead.
pub(crate) const HASH_THRESHOLD: usize = 32;

const FNV_SEED: u64 = 0x51_7c_c1_b7_27_22_0a_95;

/// An FxHash-style hasher: one rotate and one multiply, an order of magnitude faster than
/// SipHash on short strings.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct FxHasher {
    hash: u64,
}

impl FxHasher {
    #[inline]
    fn add(&mut self, word: u64) {
        self.hash = (self.hash.rotate_left(5) ^ word).wrapping_mul(FNV_SEED);
    }
}

impl Hasher for FxHasher {
    #[inline]
    fn finish(&self) -> u64 {
        self.hash
    }

    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        let (chunks, rest) = bytes.as_chunks::<8>();
        for chunk in chunks {
            self.add(u64::from_le_bytes(*chunk));
        }
        if !rest.is_empty() {
            let mut buf = [0u8; 8];
            buf[..rest.len()].copy_from_slice(rest);
            self.add(u64::from_le_bytes(buf));
        }
    }

    #[inline]
    fn write_u32(&mut self, n: u32) {
        self.add(u64::from(n));
    }

    #[inline]
    fn write_u64(&mut self, n: u64) {
        self.add(n);
    }

    #[inline]
    fn write_usize(&mut self, n: usize) {
        self.add(n as u64);
    }
}

type FxBuild = BuildHasherDefault<FxHasher>;

/// A constant set built at compile time.
#[derive(Debug)]
pub(crate) enum ConstSet {
    /// Strings, sorted for binary search
    StrSorted(Box<[Box<str>]>),
    /// Strings, hashed
    StrHash(HashSet<Box<str>, FxBuild>),
    /// Integers, sorted for binary search
    IntSorted(Box<[i64]>),
    /// Integers, hashed
    IntHash(HashSet<i64, FxBuild>),
    /// Non-integral floats, sorted for binary search (never hashed)
    NumSorted(Box<[f64]>),
}

/// The probed value. Only these three shapes can equal an element of the constant set.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Probe<'a> {
    /// A string
    Str(&'a str),
    /// A number
    Num(f64),
    /// Anything else (objects, arrays, booleans, null, …) never matches
    Other,
}

impl ConstSet {
    /// Builds a set from strings; element order does not matter.
    pub(crate) fn from_strs(mut items: Vec<Box<str>>) -> Self {
        items.sort_unstable();
        if items.len() >= HASH_THRESHOLD {
            ConstSet::StrHash(items.into_iter().collect())
        } else {
            ConstSet::StrSorted(items.into_boxed_slice())
        }
    }

    /// Builds a set from integers.
    pub(crate) fn from_ints(mut items: Vec<i64>) -> Self {
        items.sort_unstable();
        if items.len() >= HASH_THRESHOLD {
            ConstSet::IntHash(items.into_iter().collect())
        } else {
            ConstSet::IntSorted(items.into_boxed_slice())
        }
    }

    /// Builds a set from non-integral floats.
    pub(crate) fn from_nums(mut items: Vec<f64>) -> Self {
        items.sort_unstable_by(f64::total_cmp);
        ConstSet::NumSorted(items.into_boxed_slice())
    }

    /// Whether the probe is contained. Semantically the array `.includes`: comparison is
    /// strict equality, hence type-sensitive.
    pub(crate) fn contains(&self, probe: Probe<'_>) -> bool {
        match (self, probe) {
            (ConstSet::StrSorted(set), Probe::Str(s)) => {
                set.binary_search_by(|item| (**item).cmp(s)).is_ok()
            }
            (ConstSet::StrHash(set), Probe::Str(s)) => set.contains(s),
            (ConstSet::IntSorted(set), Probe::Num(n)) => {
                int_of(n).is_some_and(|i| set.binary_search(&i).is_ok())
            }
            (ConstSet::IntHash(set), Probe::Num(n)) => int_of(n).is_some_and(|i| set.contains(&i)),
            (ConstSet::NumSorted(set), Probe::Num(n)) => {
                // 集合按 `total_cmp` 排序，而 `includes` 用的是 SameValueZero：
                // `±0` 必须互通，`NaN` 命中自身（`total_cmp` 已保证后者）
                let hit = |k: f64| set.binary_search_by(|item| item.total_cmp(&k)).is_ok();
                // `total_cmp` 把 -0 排在 +0 前，因此探针为 -0、集合含 +0 时
                // `hit(-0)`  miss；两个符号都要试（SameValueZero 要求 ±0 互通）。
                hit(n) || (n == 0.0 && (hit(0.0) || hit(-0.0)))
            }
            _ => false,
        }
    }
}

/// `f64` to `i64`, only when the value is an integer within that range.
///
/// Integer sets compare as `i64` rather than `f64` to avoid precision loss on large integers
/// (identifier-like fields are often ten or more digits, which `f64` cannot hold exactly).
fn int_of(n: f64) -> Option<i64> {
    if n.is_finite() && n.fract() == 0.0 && n >= -2f64.powi(63) && n < 2f64.powi(63) {
        Some(n as i64)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn str_sorted_hits_misses() {
        let set = ConstSet::from_strs(vec!["b".into(), "a".into(), "c".into()]);
        assert!(set.contains(Probe::Str("a")));
        assert!(set.contains(Probe::Str("c")));
        assert!(!set.contains(Probe::Str("d")));
        assert!(!set.contains(Probe::Num(1.0)));
        assert!(!set.contains(Probe::Other));
    }

    #[test]
    fn int_sorted_hits_misses() {
        let set = ConstSet::from_ints(vec![30, 22, 26, 28]);
        assert!(set.contains(Probe::Num(22.0)));
        assert!(set.contains(Probe::Num(30.0)));
        assert!(!set.contains(Probe::Num(23.0)));
        assert!(!set.contains(Probe::Num(22.5)));
        assert!(!set.contains(Probe::Str("22")));
    }

    #[test]
    fn large_sets_switch_to_hash() {
        let strs: Vec<Box<str>> = (0..40).map(|i| format!("k{i}").into()).collect();
        let set = ConstSet::from_strs(strs);
        assert!(matches!(set, ConstSet::StrHash(_)));
        assert!(set.contains(Probe::Str("k39")));
        assert!(!set.contains(Probe::Str("k40")));

        let ints: Vec<i64> = (0..64).collect();
        let set = ConstSet::from_ints(ints);
        assert!(matches!(set, ConstSet::IntHash(_)));
        assert!(set.contains(Probe::Num(63.0)));
        assert!(!set.contains(Probe::Num(64.0)));
    }

    #[test]
    fn float_set_compares_by_total_order() {
        let set = ConstSet::from_nums(vec![1.5, -0.25]);
        assert!(set.contains(Probe::Num(1.5)));
        assert!(set.contains(Probe::Num(-0.25)));
        assert!(!set.contains(Probe::Num(0.25)));
    }

    #[test]
    fn large_int_beyond_f64_precision() {
        let set = ConstSet::from_ints(vec![9_007_199_254_740_993]);
        // 2^53 + 1 在 f64 上会被舍入成 2^53，整数比较不会误判
        assert!(!set.contains(Probe::Num(9_007_199_254_740_993.0)));
    }

    #[test]
    fn signed_zero_is_same_value() {
        // SameValueZero：`±0` 必须互通。total_cmp 把 -0 排在 +0 前，
        // 只试探针符号的写法会让集合含 +0、探针 -0 时漏报。
        let pos = ConstSet::from_nums(vec![1.5, 0.0]);
        assert!(pos.contains(Probe::Num(-0.0)));
        assert!(pos.contains(Probe::Num(0.0)));
        let neg = ConstSet::from_nums(vec![1.5, -0.0]);
        assert!(neg.contains(Probe::Num(0.0)));
        assert!(neg.contains(Probe::Num(-0.0)));
    }
}
