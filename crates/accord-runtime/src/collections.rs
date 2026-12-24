//! Runtime primitives for native collection transformations (`for`, `sort`,
//! and `group`): growable scratch builders, stable sorting backed by Rust's
//! `slice::sort` (driftsort), and O(m) midpoint tree construction for `group`.
//!
//! Every value Accord compiles is immutable, cycle-free and bitwise
//! relocatable, so builders and sorting move elements with `copy_nonoverlapping`
//! and invoke `retain` / `release` through a 4-word [`TypeDesc`] only when
//! gathering into final lists or dropping duplicate/temporary keys.

use std::ffi::c_void;
use std::ptr;
use std::sync::atomic::Ordering;

use crate::{ALIVE, Header, accord_alloc, free, halt, malloc};

unsafe extern "C" {
    fn realloc(pointer: *mut c_void, size: usize) -> *mut c_void;
}

/// Type-erased layout and reference-count hooks for one compiled Accord type.
/// `retain` and `release` are null for uncounted scalar types.
#[repr(C)]
pub struct TypeDesc {
    pub size: usize,
    pub align: usize,
    pub retain: Option<unsafe extern "C" fn(*const u8)>,
    pub release: Option<unsafe extern "C" fn(*mut u8)>,
}

/// Built-in order comparator on two keys in memory: negative if `a < b`, 0 if
/// equal, positive if `a > b`.
pub type CmpFn = unsafe extern "C" fn(*const u8, *const u8) -> i32;

/// Constructs one map node from a key pointer (moved), an owned group list,
/// and two owned child subtrees. Keeps node layout encapsulated in `maps.rs`.
pub type MakeNodeFn =
    unsafe extern "C" fn(*const u8, *mut Header, *mut Header, *mut Header) -> *mut Header;

/// Scratch growable buffer used by filtered `for` before freezing into an
/// exact-size `{ rc=1, len, [len x T] }` list.
#[repr(C)]
pub struct VecBuilder {
    data: *mut u8,
    len: usize,
    cap: usize,
    stride: usize,
}

/// Allocates a new empty [`VecBuilder`] for elements of `stride` bytes.
#[unsafe(no_mangle)]
pub extern "C" fn accord_vec_new(stride: usize) -> *mut VecBuilder {
    // SAFETY: `malloc` allocates an aligned `VecBuilder`.
    let builder = unsafe { malloc(size_of::<VecBuilder>()) }.cast::<VecBuilder>();
    if builder.is_null() {
        halt("out of memory allocating list builder");
    }
    // SAFETY: `builder` is valid and unaliased.
    unsafe {
        builder.write(VecBuilder {
            data: ptr::null_mut(),
            len: 0,
            cap: 0,
            stride,
        });
    }
    ALIVE.fetch_add(1, Ordering::Relaxed);
    builder
}

/// Appends one element (bitwise move, taking ownership) to `builder`.
///
/// # Safety
///
/// `builder` must come from [`accord_vec_new`] and `elem` must point to
/// `builder.stride` initialized bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_vec_push(
    builder: *mut VecBuilder,
    elem: *const u8,
) -> *mut VecBuilder {
    // SAFETY: `builder` is uniquely owned by the caller.
    let b = unsafe { &mut *builder };
    if b.len == b.cap {
        let next_cap = if b.cap == 0 {
            8
        } else {
            b.cap
                .checked_mul(2)
                .unwrap_or_else(|| halt("list builder capacity overflow"))
        };
        let bytes = next_cap
            .checked_mul(b.stride)
            .unwrap_or_else(|| halt("list builder byte size overflow"));
        if bytes > 0 {
            // SAFETY: `b.data` is null or previously allocated by `malloc`/`realloc`.
            let grown = unsafe { realloc(b.data.cast(), bytes) }.cast::<u8>();
            if grown.is_null() {
                halt(&format!(
                    "out of memory growing list builder to {bytes} bytes"
                ));
            }
            b.data = grown;
        }
        b.cap = next_cap;
    }
    if b.stride > 0 {
        // SAFETY: `b.len < b.cap`, so destination has room for `b.stride` bytes.
        unsafe {
            ptr::copy_nonoverlapping(elem, b.data.add(b.len * b.stride), b.stride);
        }
    }
    b.len += 1;
    builder
}

/// Consumes `builder`, copying its initialized elements into a freshly
/// allocated exact-size `{ rc=1, len, [len x T] }` list and freeing scratch
/// storage.
///
/// # Safety
///
/// `builder` must come from [`accord_vec_new`] and not be used afterward.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_vec_freeze(builder: *mut VecBuilder) -> *mut Header {
    // SAFETY: `builder` is consumed once here.
    let b = unsafe { builder.read() };
    let list = accord_alloc(b.len as i64, b.stride as i64);
    let bytes = b.len * b.stride;
    if bytes > 0 {
        // SAFETY: `accord_alloc` allocated `bytes` after `Header`, and `b.data`
        // holds `bytes` initialized bytes.
        unsafe {
            ptr::copy_nonoverlapping(b.data, list.add(1).cast::<u8>(), bytes);
        }
    }
    if !b.data.is_null() {
        // SAFETY: `b.data` came from `realloc`.
        unsafe { free(b.data.cast()) };
    }
    if ALIVE.fetch_sub(1, Ordering::Relaxed) <= 0 {
        halt("a value was freed more often than allocated");
    }
    // SAFETY: `builder` came from `malloc`.
    unsafe { free(builder.cast()) };
    list
}

/// Scratch growable buffer of `(key, u32 index)` pairs for `sort` and `group`.
/// Each slot places `key` at offset 0 and `u32` index at `idx_offset`
/// (4-byte aligned), with `pair_stride` padded to an 8-byte multiple.
#[repr(C)]
pub struct PairBuilder {
    data: *mut u8,
    len: usize,
    cap: usize,
    key_stride: usize,
    idx_offset: usize,
    pair_stride: usize,
}

impl PairBuilder {
    fn key_ptr(&self, slot: usize) -> *mut u8 {
        // SAFETY: caller ensures `slot < self.len`.
        unsafe { self.data.add(slot * self.pair_stride) }
    }

    fn idx(&self, slot: usize) -> u32 {
        // SAFETY: `idx_offset` is 4-byte aligned and within `pair_stride`.
        unsafe {
            self.data
                .add(slot * self.pair_stride + self.idx_offset)
                .cast::<u32>()
                .read()
        }
    }
}

/// Allocates a new empty [`PairBuilder`] for keys of `key_stride` bytes.
#[unsafe(no_mangle)]
pub extern "C" fn accord_pairs_new(key_stride: usize) -> *mut PairBuilder {
    let idx_offset = (key_stride + 3) & !3;
    let pair_stride = (idx_offset + 4 + 7) & !7;
    // SAFETY: `malloc` allocates an aligned `PairBuilder`.
    let builder = unsafe { malloc(size_of::<PairBuilder>()) }.cast::<PairBuilder>();
    if builder.is_null() {
        halt("out of memory allocating pair builder");
    }
    // SAFETY: `builder` is valid and unaliased.
    unsafe {
        builder.write(PairBuilder {
            data: ptr::null_mut(),
            len: 0,
            cap: 0,
            key_stride,
            idx_offset,
            pair_stride,
        });
    }
    ALIVE.fetch_add(1, Ordering::Relaxed);
    builder
}

/// Appends `(key, idx)` to `builder`, taking ownership of `key`.
///
/// # Safety
///
/// `builder` must come from [`accord_pairs_new`] and `key` must point to
/// `key_stride` initialized bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_pairs_push(
    builder: *mut PairBuilder,
    key: *const u8,
    idx: i64,
) -> *mut PairBuilder {
    // SAFETY: `builder` is uniquely owned by the caller.
    let b = unsafe { &mut *builder };
    if b.len == b.cap {
        let next_cap = if b.cap == 0 {
            8
        } else {
            b.cap
                .checked_mul(2)
                .unwrap_or_else(|| halt("pair builder capacity overflow"))
        };
        let bytes = next_cap
            .checked_mul(b.pair_stride)
            .unwrap_or_else(|| halt("pair builder byte size overflow"));
        // SAFETY: `b.data` is null or previously allocated by `realloc`.
        let grown = unsafe { realloc(b.data.cast(), bytes) }.cast::<u8>();
        if grown.is_null() {
            halt(&format!(
                "out of memory growing pair builder to {bytes} bytes"
            ));
        }
        b.data = grown;
        b.cap = next_cap;
    }
    let slot = b.len;
    // SAFETY: `slot < b.cap`, `key` has `key_stride` bytes, and `idx_offset`
    // is 4-byte aligned within `pair_stride`.
    unsafe {
        let dst = b.data.add(slot * b.pair_stride);
        if b.key_stride > 0 {
            ptr::copy_nonoverlapping(key, dst, b.key_stride);
        }
        dst.add(b.idx_offset).cast::<u32>().write(idx as u32);
    }
    b.len += 1;
    builder
}

/// Stably sorts the slot indices `0..b.len` by key using Rust's `slice::sort`.
fn sorted_order(b: &PairBuilder, cmp_key: CmpFn) -> Vec<usize> {
    let mut order: Vec<usize> = (0..b.len).collect();
    order.sort_by(|&a, &c| {
        // SAFETY: `a` and `c` are `< b.len`, and `cmp_key` compares keys at those slots.
        let cmp = unsafe { cmp_key(b.key_ptr(a), b.key_ptr(c)) };
        cmp.cmp(&0)
    });
    order
}

/// Gathers `slots` from `xs` (or writes `idx as i64` when `xs` is null for
/// `indices(...)`) into a freshly allocated exact-size list.
unsafe fn gather_list(
    b: &PairBuilder,
    slots: &[usize],
    xs: *const Header,
    elem_desc: &TypeDesc,
) -> *mut Header {
    let stride = if xs.is_null() {
        size_of::<i64>()
    } else {
        elem_desc.size
    };
    let out = accord_alloc(slots.len() as i64, stride as i64);
    if slots.is_empty() {
        return out;
    }
    // SAFETY: `accord_alloc` allocated `slots.len() * stride` bytes after `Header`.
    let dst_base = unsafe { out.add(1).cast::<u8>() };
    if xs.is_null() {
        let dst = dst_base.cast::<i64>();
        for (j, &slot) in slots.iter().enumerate() {
            // SAFETY: `j < slots.len()`.
            unsafe { dst.add(j).write(i64::from(b.idx(slot))) };
        }
    } else {
        // SAFETY: `xs` is a valid list/Bytes header followed by its elements.
        let src_base = unsafe { xs.add(1).cast::<u8>() };
        for (j, &slot) in slots.iter().enumerate() {
            let src_idx = b.idx(slot) as usize;
            // SAFETY: `src_idx` came from `0..xs.length`, `j < slots.len()`.
            unsafe {
                let src = src_base.add(src_idx * stride);
                let dst = dst_base.add(j * stride);
                if stride > 0 {
                    ptr::copy_nonoverlapping(src, dst, stride);
                }
                if let Some(retain) = elem_desc.retain {
                    retain(dst);
                }
            }
        }
    }
    out
}

unsafe fn free_pairs(builder: *mut PairBuilder, b: PairBuilder) {
    if !b.data.is_null() {
        // SAFETY: `b.data` came from `realloc`.
        unsafe { free(b.data.cast()) };
    }
    if ALIVE.fetch_sub(1, Ordering::Relaxed) <= 0 {
        halt("a value was freed more often than allocated");
    }
    // SAFETY: `builder` came from `malloc`.
    unsafe { free(builder.cast()) };
}

/// Consumes `builder`, stably sorts its pairs by key, gathers the sorted
/// elements from `xs` (or indices when `xs` is null) into an exact-size list,
/// releases all keys, and frees `builder`.
///
/// # Safety
///
/// `builder` must come from [`accord_pairs_new`], `xs` must be null or a valid
/// list/`Bytes` header, and descriptors/comparator must match the stored types.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_pairs_sort_gather(
    builder: *mut PairBuilder,
    xs: *const Header,
    elem_desc: *const TypeDesc,
    key_desc: *const TypeDesc,
    cmp_key: CmpFn,
) -> *mut Header {
    // SAFETY: `builder`, `elem_desc`, and `key_desc` are valid pointers.
    let b = unsafe { builder.read() };
    let (elem, key) = unsafe { (&*elem_desc, &*key_desc) };
    let order = sorted_order(&b, cmp_key);
    // SAFETY: `xs` and `elem` match the caller's list element type.
    let out = unsafe { gather_list(&b, &order, xs, elem) };
    if let Some(release) = key.release {
        for slot in 0..b.len {
            // SAFETY: every slot in `0..b.len` holds an owned key.
            unsafe { release(b.key_ptr(slot)) };
        }
    }
    // SAFETY: `builder` is consumed once here.
    unsafe { free_pairs(builder, b) };
    out
}

/// Builds a weight-balanced binary tree from sorted distinct `(key, list)`
/// runs in O(m) with zero rotations (`|left - right| <= 1` at every node).
unsafe fn build_midpoint_tree(
    runs: &[(*const u8, *mut Header)],
    make_node: MakeNodeFn,
) -> *mut Header {
    if runs.is_empty() {
        return ptr::null_mut();
    }
    let mid = runs.len() / 2;
    // SAFETY: `runs` are valid distinct sorted entries.
    let left = unsafe { build_midpoint_tree(&runs[..mid], make_node) };
    let right = unsafe { build_midpoint_tree(&runs[mid + 1..], make_node) };
    let (key_ptr, list) = runs[mid];
    // SAFETY: `make_node` moves `key_ptr` and takes ownership of `list`, `left`, `right`.
    unsafe { make_node(key_ptr, list, left, right) }
}

/// Consumes `builder`, stably sorts its pairs by key, groups equal-key runs
/// into exact-size lists preserving input order, drops duplicate keys, and
/// builds a balanced map in O(m) via `make_node`.
///
/// # Safety
///
/// `builder` must come from [`accord_pairs_new`], `xs` must be null or a valid
/// list/`Bytes` header, and descriptors/callbacks must match the stored types.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_pairs_group(
    builder: *mut PairBuilder,
    xs: *const Header,
    elem_desc: *const TypeDesc,
    key_desc: *const TypeDesc,
    cmp_key: CmpFn,
    make_node: MakeNodeFn,
) -> *mut Header {
    // SAFETY: `builder`, `elem_desc`, and `key_desc` are valid pointers.
    let b = unsafe { builder.read() };
    let (elem, key) = unsafe { (&*elem_desc, &*key_desc) };
    if b.len == 0 {
        // SAFETY: `builder` is consumed once here.
        unsafe { free_pairs(builder, b) };
        return ptr::null_mut();
    }
    let order = sorted_order(&b, cmp_key);
    let mut runs: Vec<(*const u8, *mut Header)> = Vec::new();
    let mut start = 0;
    while start < order.len() {
        let first_key = b.key_ptr(order[start]);
        let mut end = start + 1;
        while end < order.len() {
            // SAFETY: both slots are in `0..b.len`.
            let cmp = unsafe { cmp_key(first_key, b.key_ptr(order[end])) };
            if cmp != 0 {
                break;
            }
            end += 1;
        }
        // SAFETY: `order[start..end]` are valid indices in input order.
        let list = unsafe { gather_list(&b, &order[start..end], xs, elem) };
        if let Some(release) = key.release {
            for &dup in &order[start + 1..end] {
                // SAFETY: duplicate keys are released; `first_key` is moved into the node.
                unsafe { release(b.key_ptr(dup)) };
            }
        }
        runs.push((first_key.cast_const(), list));
        start = end;
    }
    // SAFETY: `runs` is sorted by key with distinct keys.
    let root = unsafe { build_midpoint_tree(&runs, make_node) };
    // SAFETY: `builder` is consumed once here.
    unsafe { free_pairs(builder, b) };
    root
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{accord_free, elements};
    use std::sync::atomic::AtomicUsize;

    unsafe extern "C" fn cmp_i64(a: *const u8, b: *const u8) -> i32 {
        let (a, b) = unsafe { (a.cast::<i64>().read(), b.cast::<i64>().read()) };
        if a < b {
            -1
        } else if a > b {
            1
        } else {
            0
        }
    }

    #[test]
    fn vec_builder_grows_and_freezes_exact_list() {
        let mut b = accord_vec_new(size_of::<i64>());
        for i in 0..25i64 {
            b = unsafe { accord_vec_push(b, (&raw const i).cast()) };
        }
        let list = unsafe { accord_vec_freeze(b) };
        let items = unsafe { elements::<i64>(list) };
        assert_eq!(items.len(), 25);
        assert_eq!(items[0], 0);
        assert_eq!(items[24], 24);
        unsafe { accord_free(list) };
    }

    #[test]
    fn pairs_sort_gather_is_stable_and_handles_indices() {
        // Keys with ties: (5, 0), (2, 1), (5, 2), (2, 3), (1, 4)
        let mut b = accord_pairs_new(size_of::<i64>());
        for (idx, key) in [(0, 5i64), (1, 2), (2, 5), (3, 2), (4, 1)] {
            b = unsafe { accord_pairs_push(b, (&raw const key).cast(), idx) };
        }
        let desc = TypeDesc {
            size: size_of::<i64>(),
            align: align_of::<i64>(),
            retain: None,
            release: None,
        };
        let list = unsafe { accord_pairs_sort_gather(b, ptr::null(), &desc, &desc, cmp_i64) };
        let items = unsafe { elements::<i64>(list) };
        assert_eq!(items, &[4, 1, 3, 0, 2]);
        unsafe { accord_free(list) };
    }

    #[repr(C)]
    struct TestNode {
        header: Header,
        key: i64,
        list: *mut Header,
        left: *mut TestNode,
        right: *mut TestNode,
    }

    static RELEASES: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn count_release(_p: *mut u8) {
        RELEASES.fetch_add(1, Ordering::Relaxed);
    }

    unsafe extern "C" fn make_test_node(
        key: *const u8,
        list: *mut Header,
        left: *mut Header,
        right: *mut Header,
    ) -> *mut Header {
        let size =
            1 + if left.is_null() {
                0
            } else {
                unsafe { (*left).length }
            } + if right.is_null() {
                0
            } else {
                unsafe { (*right).length }
            };
        let node = accord_alloc(size, (size_of::<TestNode>() - size_of::<Header>()) as i64)
            .cast::<TestNode>();
        unsafe {
            (*node).key = key.cast::<i64>().read();
            (*node).list = list;
            (*node).left = left.cast();
            (*node).right = right.cast();
        }
        node.cast()
    }

    unsafe fn free_test_tree(node: *mut TestNode, out: &mut Vec<(i64, Vec<i64>)>) {
        if node.is_null() {
            return;
        }
        unsafe {
            free_test_tree((*node).left, out);
            out.push(((*node).key, elements::<i64>((*node).list).to_vec()));
            accord_free((*node).list);
            free_test_tree((*node).right, out);
            accord_free(node.cast());
        }
    }

    #[test]
    fn pairs_group_preserves_order_drops_duplicate_keys_and_builds_balanced_tree() {
        RELEASES.store(0, Ordering::Relaxed);
        let mut b = accord_pairs_new(size_of::<i64>());
        for (idx, key) in [(0, 20i64), (1, 10), (2, 20), (3, 30), (4, 10), (5, 20)] {
            b = unsafe { accord_pairs_push(b, (&raw const key).cast(), idx) };
        }
        let elem_desc = TypeDesc {
            size: size_of::<i64>(),
            align: align_of::<i64>(),
            retain: None,
            release: None,
        };
        let key_desc = TypeDesc {
            size: size_of::<i64>(),
            align: align_of::<i64>(),
            retain: None,
            release: Some(count_release),
        };
        let root = unsafe {
            accord_pairs_group(
                b,
                ptr::null(),
                &elem_desc,
                &key_desc,
                cmp_i64,
                make_test_node,
            )
        };
        // 6 keys total, 3 distinct -> 3 duplicate keys released.
        assert_eq!(RELEASES.load(Ordering::Relaxed), 3);
        let mut entries = Vec::new();
        unsafe { free_test_tree(root.cast(), &mut entries) };
        assert_eq!(
            entries,
            vec![(10, vec![1, 4]), (20, vec![0, 2, 5]), (30, vec![3])]
        );
    }
}
