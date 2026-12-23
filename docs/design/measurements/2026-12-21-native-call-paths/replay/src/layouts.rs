//! The first experiment's two layouts, step for step as its `maps.rs` has
//! them, over keys and values of known types. `Calls` says how the typed
//! functions are reached, which is all that differs between two builds of
//! one layout. Only what the replay needs is here: no sets, no equality.

use super::memory::{alloc, give_back};
use super::telemetry::{Event, event};

#[repr(C)]
pub struct Header {
    pub count: i64,
    pub length: i64,
}

/// The typed functions, reached by pointers to the values.
pub trait Calls {
    type K: Copy;
    type V: Copy;
    unsafe fn order(&self, a: *const Self::K, b: *const Self::K) -> i32;
    unsafe fn retain(&self, k: *const Self::K);
    unsafe fn release(&self, k: *const Self::K);
}

pub trait Layout<C: Calls>: Copy {
    fn empty() -> Self;
    unsafe fn size(self) -> i64;
    unsafe fn find(self, c: &C, key: *const C::K) -> *const C::V;
    /// Borrows the map; takes the key's reference.
    unsafe fn insert(self, c: &C, key: *const C::K, value: C::V) -> Self;
    /// A new reference to a list of the keys.
    unsafe fn keys(self, c: &C) -> *mut Header;
    unsafe fn retain(self);
    unsafe fn release(self, c: &C);
    /// Panics unless the layout's own rules hold.
    unsafe fn check(self, c: &C);
}

unsafe fn retain(value: *mut Header) {
    unsafe {
        if !value.is_null() && (*value).count != 0 {
            (*value).count += 1;
            event(Event::Retained, 1);
        }
    }
}

unsafe fn dropped(value: *mut Header) -> bool {
    unsafe {
        if value.is_null() || (*value).count == 0 {
            return false;
        }
        (*value).count -= 1;
        event(Event::Released, 1);
        (*value).count == 0
    }
}

unsafe fn buffer<T>(length: i64) -> *mut Header {
    unsafe {
        let new = alloc(size_of::<Header>() + length as usize * size_of::<T>()).cast::<Header>();
        new.write(Header { count: 1, length });
        new
    }
}

pub unsafe fn element<T>(of: *mut Header, k: i64) -> *mut T {
    unsafe { of.add(1).cast::<T>().add(k as usize) }
}

unsafe fn copy<T>(from: *mut Header, a: i64, to: *mut Header, b: i64, n: i64) {
    unsafe {
        event(Event::Copied, n as usize);
        std::ptr::copy_nonoverlapping(element::<T>(from, a), element::<T>(to, b), n as usize);
    }
}

unsafe fn share<C: Calls>(c: &C, from: *mut Header, a: i64, to: *mut Header, b: i64, n: i64) {
    unsafe {
        copy::<C::K>(from, a, to, b, n);
        for k in 0..n {
            c.retain(element(to, b + k));
        }
    }
}

pub unsafe fn free_keys<C: Calls>(c: &C, keys: *mut Header) {
    unsafe {
        if dropped(keys) {
            for k in 0..(*keys).length {
                c.release(element(keys, k));
            }
            let bytes = size_of::<Header>() + (*keys).length as usize * size_of::<C::K>();
            give_back(keys.cast(), bytes);
        }
    }
}

pub struct Split<K, V> {
    keys: *mut Header,
    values: *mut Header,
    of: std::marker::PhantomData<(K, V)>,
}
impl<K, V> Clone for Split<K, V> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<K, V> Copy for Split<K, V> {}

struct Constant(Header);
// SAFETY: a count of 0 is never written.
unsafe impl Sync for Constant {}
static EMPTY: Constant = Constant(Header { count: 0, length: 0 });

unsafe fn search<C: Calls>(c: &C, keys: *mut Header, key: *const C::K) -> i64 {
    unsafe {
        let (mut low, mut high) = (0, (*keys).length);
        while low < high {
            let middle = (low + high) >> 1;
            event(Event::Visited, 1);
            match c.order(key, element(keys, middle)) {
                0 => return middle,
                order if order < 0 => high = middle,
                _ => low = middle + 1,
            }
        }
        -1 - low
    }
}

impl<C: Calls> Layout<C> for Split<C::K, C::V> {
    fn empty() -> Self {
        let none = (&raw const EMPTY.0).cast_mut();
        Split { keys: none, values: none, of: std::marker::PhantomData }
    }
    unsafe fn size(self) -> i64 {
        unsafe { (*self.keys).length }
    }
    unsafe fn find(self, c: &C, key: *const C::K) -> *const C::V {
        unsafe {
            let at = search(c, self.keys, key);
            if at < 0 { std::ptr::null() } else { element(self.values, at) }
        }
    }
    unsafe fn insert(self, c: &C, key: *const C::K, value: C::V) -> Self {
        unsafe {
            let (keys, values) = (self.keys, self.values);
            let n = (*keys).length;
            let at = search(c, keys, key);
            if at >= 0 {
                retain(keys);
                c.release(key);
                let new = buffer::<C::V>(n);
                copy::<C::V>(values, 0, new, 0, at);
                element::<C::V>(new, at).write(value);
                copy::<C::V>(values, at + 1, new, at + 1, n - at - 1);
                return Split { keys, values: new, ..self };
            }
            let at = -1 - at;
            let new = buffer::<C::K>(n + 1);
            share(c, keys, 0, new, 0, at);
            element::<C::K>(new, at).write(key.read());
            share(c, keys, at, new, at + 1, n - at);
            let held = buffer::<C::V>(n + 1);
            copy::<C::V>(values, 0, held, 0, at);
            element::<C::V>(held, at).write(value);
            copy::<C::V>(values, at, held, at + 1, n - at);
            Split { keys: new, values: held, ..self }
        }
    }
    unsafe fn keys(self, _: &C) -> *mut Header {
        unsafe { retain(self.keys) };
        self.keys
    }
    unsafe fn retain(self) {
        unsafe {
            retain(self.keys);
            retain(self.values);
        }
    }
    unsafe fn release(self, c: &C) {
        unsafe {
            free_keys(c, self.keys);
            if dropped(self.values) {
                let bytes = size_of::<Header>() + (*self.values).length as usize * size_of::<C::V>();
                give_back(self.values.cast(), bytes);
            }
        }
    }
    unsafe fn check(self, c: &C) {
        unsafe {
            let n = (*self.keys).length;
            assert_eq!(n, (*self.values).length);
            for k in 1..n {
                assert!(c.order(element(self.keys, k - 1), element(self.keys, k)) < 0, "keys out of order");
            }
        }
    }
}

#[repr(C)]
pub struct Node<K, V> {
    head: Header,
    key: K,
    value: V,
    left: Tree<K, V>,
    right: Tree<K, V>,
}

pub struct Tree<K, V>(*mut Node<K, V>);
impl<K, V> Clone for Tree<K, V> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<K, V> Copy for Tree<K, V> {}

unsafe fn size<K, V>(t: Tree<K, V>) -> i64 {
    if t.0.is_null() { 0 } else { unsafe { (*t.0).head.length } }
}

unsafe fn node<K: Copy, V: Copy>(key: *const K, value: V, left: Tree<K, V>, right: Tree<K, V>) -> Tree<K, V> {
    unsafe {
        let new = alloc(size_of::<Node<K, V>>()).cast::<Node<K, V>>();
        let head = Header { count: 1, length: size(left) + size(right) + 1 };
        new.write(Node { head, key: key.read(), value, left, right });
        Tree(new)
    }
}

unsafe fn balance<C: Calls>(c: &C, key: *const C::K, value: C::V, left: Tree<C::K, C::V>, right: Tree<C::K, C::V>) -> Tree<C::K, C::V> {
    unsafe {
        let (l, r) = (size(left) + 1, size(right) + 1);
        if r > 3 * l {
            rotate(c, key, value, left, right, false)
        } else if l > 3 * r {
            rotate(c, key, value, right, left, true)
        } else {
            node(key, value, left, right)
        }
    }
}

unsafe fn rotate<C: Calls>(
    c: &C,
    key: *const C::K,
    value: C::V,
    light: Tree<C::K, C::V>,
    heavy: Tree<C::K, C::V>,
    mirror: bool,
) -> Tree<C::K, C::V> {
    unsafe {
        event(Event::Rotated, 1);
        let near = |t: Tree<C::K, C::V>| if mirror { (*t.0).right } else { (*t.0).left };
        let far = |t: Tree<C::K, C::V>| if mirror { (*t.0).left } else { (*t.0).right };
        let make = |k: *const C::K, v, a, b| if mirror { node(k, v, b, a) } else { node(k, v, a, b) };
        let own = |t: Tree<C::K, C::V>| (&raw const (*t.0).key, (*t.0).value);
        let (inner, outer) = (near(heavy), far(heavy));
        let (hk, hv) = own(heavy);
        c.retain(hk);
        retain(outer.0.cast());
        let top = if size(inner) + 1 < 2 * (size(outer) + 1) {
            retain(inner.0.cast());
            let low = make(key, value, light, inner);
            make(hk, hv, low, outer)
        } else {
            let (ik, iv) = own(inner);
            c.retain(ik);
            let (a, b) = (near(inner), far(inner));
            retain(a.0.cast());
            retain(b.0.cast());
            let low = make(key, value, light, a);
            let high = make(hk, hv, b, outer);
            make(ik, iv, low, high)
        };
        <Tree<C::K, C::V> as Layout<C>>::release(heavy, c);
        top
    }
}

unsafe fn grow<C: Calls>(c: &C, t: Tree<C::K, C::V>, key: *const C::K, value: C::V) -> Tree<C::K, C::V> {
    unsafe {
        if t.0.is_null() {
            return node(key, value, Tree(std::ptr::null_mut()), Tree(std::ptr::null_mut()));
        }
        event(Event::Visited, 1);
        let own = &raw const (*t.0).key;
        let order = c.order(key, own);
        let (left, right) = ((*t.0).left, (*t.0).right);
        if order == 0 {
            retain(left.0.cast());
            retain(right.0.cast());
            return node(key, value, left, right);
        }
        let grown = grow(c, if order < 0 { left } else { right }, key, value);
        c.retain(own);
        event(Event::Copied, 2);
        if order < 0 {
            retain(right.0.cast());
            balance(c, own, (*t.0).value, grown, right)
        } else {
            retain(left.0.cast());
            balance(c, own, (*t.0).value, left, grown)
        }
    }
}

unsafe fn fill<C: Calls>(c: &C, t: Tree<C::K, C::V>, to: *mut Header, place: i64) {
    unsafe {
        if t.0.is_null() {
            return;
        }
        let left = (*t.0).left;
        fill(c, left, to, place);
        let place = place + size(left);
        event(Event::Copied, 1);
        let own = &raw const (*t.0).key;
        c.retain(own);
        element::<C::K>(to, place).write(own.read());
        fill(c, (*t.0).right, to, place + 1);
    }
}

impl<C: Calls> Layout<C> for Tree<C::K, C::V> {
    fn empty() -> Self {
        Tree(std::ptr::null_mut())
    }
    unsafe fn size(self) -> i64 {
        unsafe { size(self) }
    }
    unsafe fn find(self, c: &C, key: *const C::K) -> *const C::V {
        unsafe {
            let mut t = self;
            while !t.0.is_null() {
                event(Event::Visited, 1);
                match c.order(key, &raw const (*t.0).key) {
                    0 => return &raw const (*t.0).value,
                    order if order < 0 => t = (*t.0).left,
                    _ => t = (*t.0).right,
                }
            }
            std::ptr::null()
        }
    }
    unsafe fn insert(self, c: &C, key: *const C::K, value: C::V) -> Self {
        unsafe { grow(c, self, key, value) }
    }
    unsafe fn keys(self, c: &C) -> *mut Header {
        unsafe {
            let list = buffer::<C::K>(size(self));
            fill(c, self, list, 0);
            list
        }
    }
    unsafe fn retain(self) {
        unsafe { retain(self.0.cast()) }
    }
    unsafe fn release(self, c: &C) {
        unsafe {
            if dropped(self.0.cast()) {
                c.release(&raw const (*self.0).key);
                <Self as Layout<C>>::release((*self.0).left, c);
                <Self as Layout<C>>::release((*self.0).right, c);
                give_back(self.0.cast(), size_of::<Node<C::K, C::V>>());
            }
        }
    }
    unsafe fn check(self, c: &C) {
        unsafe {
            if self.0.is_null() {
                return;
            }
            let (left, right) = ((*self.0).left, (*self.0).right);
            let (l, r) = (size(left) + 1, size(right) + 1);
            assert_eq!(size(self) + 1, l + r, "a node's size");
            assert!(l <= 3 * r && r <= 3 * l, "{l} against {r}");
            let own = &raw const (*self.0).key;
            assert!(left.0.is_null() || c.order(&raw const (*left.0).key, own) < 0);
            assert!(right.0.is_null() || c.order(own, &raw const (*right.0).key) < 0);
            <Self as Layout<C>>::check(left, c);
            <Self as Layout<C>>::check(right, c);
        }
    }
}
