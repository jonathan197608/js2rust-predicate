//! 字面量数组的常量容器。
//!
//! 按规模分两档（`HASH_THRESHOLD`）：
//!
//! - **≤ 31 个元素**：编译期排序 + 二分查找。比较次数 log₂N ≈ 2–5 次，
//!   是内存连续、可内联的，优于任何哈希方案；
//! - **≥ 32 个元素**：哈希表。这里用自实现的 FxHash 作 hasher，不用标准库默认的
//!   SipHash——后者的固定开销（20–30 ns/次）在这个量级上比几次比较更贵。
//!
//! 元素类型决定比较方式：字符串按字节序、整数按 `i64`、非整数浮点按 `f64::total_cmp`。
//! 浮点数组不做哈希（`f64` 的位模式相等与数值相等不一致，且真实谓词里没有这种形态）。

use std::collections::HashSet;
use std::hash::{BuildHasherDefault, Hasher};

/// 超过这个规模改用哈希表。
pub(crate) const HASH_THRESHOLD: usize = 32;

const FNV_SEED: u64 = 0x51_7c_c1_b7_27_22_0a_95;

/// FxHash 风格 Hasher：一卷一乘，短字符串上比 SipHash 快一个量级。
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
        let mut chunks = bytes.chunks_exact(8);
        for chunk in &mut chunks {
            let mut buf = [0u8; 8];
            buf.copy_from_slice(chunk);
            self.add(u64::from_le_bytes(buf));
        }
        let rest = chunks.remainder();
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

/// 编译期建好的常量集合。
#[derive(Debug)]
pub(crate) enum ConstSet {
    /// 字符串，排序后二分
    StrSorted(Box<[Box<str>]>),
    /// 字符串，哈希
    StrHash(HashSet<Box<str>, FxBuild>),
    /// 整数，排序后二分
    IntSorted(Box<[i64]>),
    /// 整数，哈希
    IntHash(HashSet<i64, FxBuild>),
    /// 非整数浮点，排序后二分（不做哈希）
    NumSorted(Box<[f64]>),
}

/// 待查值。只有这三种能与常量集合里的元素相等。
#[derive(Clone, Copy, Debug)]
pub(crate) enum Probe<'a> {
    /// 字符串
    Str(&'a str),
    /// 数字
    Num(f64),
    /// 其余类型（对象、数组、布尔、null…）一律不命中
    Other,
}

impl ConstSet {
    /// 由字符串造集合，元素顺序无关。
    pub(crate) fn from_strs(mut items: Vec<Box<str>>) -> Self {
        items.sort_unstable();
        if items.len() >= HASH_THRESHOLD {
            ConstSet::StrHash(items.into_iter().collect())
        } else {
            ConstSet::StrSorted(items.into_boxed_slice())
        }
    }

    /// 由整数造集合。
    pub(crate) fn from_ints(mut items: Vec<i64>) -> Self {
        items.sort_unstable();
        if items.len() >= HASH_THRESHOLD {
            ConstSet::IntHash(items.into_iter().collect())
        } else {
            ConstSet::IntSorted(items.into_boxed_slice())
        }
    }

    /// 由非整数浮点造集合。
    pub(crate) fn from_nums(mut items: Vec<f64>) -> Self {
        items.sort_unstable_by(f64::total_cmp);
        ConstSet::NumSorted(items.into_boxed_slice())
    }

    /// 是否包含。语义等价于数组的 `.includes`：按严格相等（类型敏感）比较。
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

/// `f64` → `i64`，仅当它是该范围内的整数值。
///
/// 整数集合走 `i64` 比较而不是 `f64` 比较，避免大整数上 `f64` 精度丢失
/// （编号类字段经常是十位以上的数字，`f64` 存不下精确值）。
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
