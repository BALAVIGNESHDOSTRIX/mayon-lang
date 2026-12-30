//! Native C-ABI runtime library for Mayon (`List`, `Dict`, `Struct`, I/O, and traps).

use std::cell::{RefCell, UnsafeCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::{c_char, CStr, CString};
use std::process::Child;
use std::sync::atomic::{fence, AtomicBool, AtomicI64, AtomicPtr, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, OnceLock, RwLock};
use std::thread::JoinHandle;

/// Flips permanently to `true` before the first OS thread is spawned via `thread_spawn`.
/// While `false`, only the main thread exists so container accesses avoid lock overhead.
/// Once `true`, all container reads/writes synchronize through per-object `RwLock`s.
static MULTITHREADED: AtomicBool = AtomicBool::new(false);
static NEXT_THREAD_ID: AtomicI64 = AtomicI64::new(1);

thread_local! {
    static CUR_THREAD_ID: i64 = NEXT_THREAD_ID.fetch_add(1, Ordering::Relaxed);
}

struct SyncCell<T> {
    lock: RwLock<()>,
    inner: UnsafeCell<T>,
}

unsafe impl<T: Send> Sync for SyncCell<T> {}
unsafe impl<T: Send> Send for SyncCell<T> {}

impl<T> SyncCell<T> {
    fn new(val: T) -> Self {
        Self {
            lock: RwLock::new(()),
            inner: UnsafeCell::new(val),
        }
    }

    #[inline(always)]
    fn with_read<R>(&self, f: impl FnOnce(&T) -> R) -> R {
        if MULTITHREADED.load(Ordering::Relaxed) {
            let _g = self.lock.read().unwrap_or_else(|e| e.into_inner());
            f(unsafe { &*self.inner.get() })
        } else {
            f(unsafe { &*self.inner.get() })
        }
    }

    #[inline(always)]
    fn with_write<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        if MULTITHREADED.load(Ordering::Relaxed) {
            let _g = self.lock.write().unwrap_or_else(|e| e.into_inner());
            f(unsafe { &mut *self.inner.get() })
        } else {
            f(unsafe { &mut *self.inner.get() })
        }
    }

    fn get_mut(&mut self) -> &mut T {
        self.inner.get_mut()
    }
}

#[repr(C)]
struct ListObj {
    data_ptr: AtomicPtr<i64>, // offset 0: cached Vec::as_mut_ptr()
    len: AtomicUsize,         // offset 8: cached Vec::len()
    refcount: AtomicUsize,    // offset 16
    data: SyncCell<Vec<i64>>,
    elem_drop: SyncCell<Option<extern "C" fn(i64)>>,
}

impl Drop for ListObj {
    fn drop(&mut self) {
        if let Some(drop_fn) = *self.elem_drop.get_mut() {
            for &elem in self.data.get_mut().iter() {
                if elem != 0 {
                    drop_fn(elem);
                }
            }
        }
    }
}

#[repr(C)]
struct StructObj {
    data_ptr: AtomicPtr<i64>, // offset 0
    len: usize,               // offset 8
    refcount: AtomicUsize,    // offset 16
    data: SyncCell<Box<[i64]>>,
    field_drops: SyncCell<Option<Box<[Option<extern "C" fn(i64)>]>>>,
}

impl Drop for StructObj {
    fn drop(&mut self) {
        if let Some(drops) = self.field_drops.get_mut() {
            let data = self.data.get_mut();
            for (val, drop_opt) in data.iter().zip(drops.iter()) {
                if let Some(drop_fn) = drop_opt {
                    if *val != 0 {
                        drop_fn(*val);
                    }
                }
            }
        }
    }
}

struct FnvHasher(u64);

impl Default for FnvHasher {
    #[inline]
    fn default() -> Self {
        Self(0xcbf29ce484222325)
    }
}

impl std::hash::Hasher for FnvHasher {
    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        let mut h = self.0;
        for &b in bytes {
            h ^= b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        self.0 = h;
    }
}

type FastMap<K, V> = HashMap<K, V, std::hash::BuildHasherDefault<FnvHasher>>;

struct DictObj {
    refcount: AtomicUsize,
    data: SyncCell<FastMap<String, i64>>,
    val_drop: AtomicUsize,
}

impl Drop for DictObj {
    fn drop(&mut self) {
        if let Some(drop_fn) = decode_drop_fn(self.val_drop.load(Ordering::Acquire) as i64) {
            for &val in self.data.get_mut().values() {
                if val != 0 {
                    drop_fn(val);
                }
            }
        }
    }
}

struct MayonMutex {
    locked: Mutex<bool>,
    cvar: Condvar,
}

struct MayonChannel {
    state: Mutex<(VecDeque<i64>, bool)>, // (queue, closed)
    cvar: Condvar,
}

struct MayonThread {
    handle: Mutex<Option<JoinHandle<i64>>>,
}

struct MayonChild {
    child: Mutex<Child>,
    pid: u32,
}

thread_local! {
    static LAST_ERROR: RefCell<String> = const { RefCell::new(String::new()) };
}

fn set_last_error(msg: impl Into<String>) {
    let msg = msg.into();
    LAST_ERROR.with(|e| {
        *e.borrow_mut() = msg;
    });
}

fn clear_last_error() {
    LAST_ERROR.with(|e| {
        e.borrow_mut().clear();
    });
}

fn decode_drop_fn(drop_fn: i64) -> Option<extern "C" fn(i64)> {
    if drop_fn == 0 {
        None
    } else {
        Some(unsafe { std::mem::transmute::<usize, extern "C" fn(i64)>(drop_fn as usize) })
    }
}

fn tracked_strings() -> &'static Mutex<HashMap<usize, usize>> {
    static STRINGS: OnceLock<Mutex<HashMap<usize, usize>>> = OnceLock::new();
    STRINGS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn alloc_tracked_cstring(s: CString) -> i64 {
    let ptr = s.into_raw();
    if let Ok(mut map) = tracked_strings().lock() {
        map.insert(ptr as usize, 1);
    }
    ptr as i64
}

fn null_handle_trap(kind: &str, op: &str) -> ! {
    eprintln!("runtime error: null {} handle in {}", kind, op);
    std::process::exit(103);
}

#[no_mangle]
pub extern "C" fn print_int(v: i64) {
    println!("{}", v);
}

#[no_mangle]
pub extern "C" fn print_float(v: f64) {
    println!("{}", v);
}

#[no_mangle]
pub extern "C" fn print_bool(v: i8) {
    println!("{}", v != 0);
}

#[no_mangle]
pub extern "C" fn print_str(handle: i64) {
    if handle != 0 {
        let s = unsafe { CStr::from_ptr(handle as *const c_char) };
        println!("{}", s.to_string_lossy());
    }
}

#[no_mangle]
pub extern "C" fn __mayon_list_new() -> i64 {
    let mut v = Vec::new();
    let ptr = v.as_mut_ptr();
    let len = v.len();
    let obj = Box::new(ListObj {
        data_ptr: AtomicPtr::new(ptr),
        len: AtomicUsize::new(len),
        refcount: AtomicUsize::new(1),
        data: SyncCell::new(v),
        elem_drop: SyncCell::new(None),
    });
    Box::into_raw(obj) as i64
}

#[no_mangle]
pub extern "C" fn __mayon_list_set_elem_drop(handle: i64, drop_fn: i64) {
    if handle == 0 {
        return;
    }
    let obj = unsafe { &*(handle as *const ListObj) };
    obj.elem_drop.with_write(|slot| *slot = decode_drop_fn(drop_fn));
}

#[no_mangle]
pub extern "C" fn __mayon_list_push(handle: i64, val: i64) {
    if handle == 0 {
        null_handle_trap("list", "__mayon_list_push");
    }
    let obj = unsafe { &*(handle as *const ListObj) };
    let (ptr, len) = obj.data.with_write(|v| {
        v.push(val);
        (v.as_mut_ptr(), v.len())
    });
    obj.data_ptr.store(ptr, Ordering::Relaxed);
    obj.len.store(len, Ordering::Relaxed);
}

#[no_mangle]
pub extern "C" fn __mayon_list_len(handle: i64) -> i64 {
    if handle == 0 {
        return 0;
    }
    let obj = unsafe { &*(handle as *const ListObj) };
    obj.data.with_read(|v| v.len() as i64)
}

#[no_mangle]
pub extern "C" fn __mayon_list_get(handle: i64, idx: i64) -> i64 {
    if handle == 0 {
        null_handle_trap("list", "__mayon_list_get");
    }
    let obj = unsafe { &*(handle as *const ListObj) };
    obj.data.with_read(|v| {
        if idx < 0 || (idx as usize) >= v.len() {
            eprintln!(
                "runtime error: list index out of bounds: {} (len {})",
                idx,
                v.len()
            );
            std::process::exit(103);
        }
        v[idx as usize]
    })
}

#[no_mangle]
pub extern "C" fn __mayon_list_get_unchecked(handle: i64, idx: i64) -> i64 {
    if handle == 0 {
        null_handle_trap("list", "__mayon_list_get_unchecked");
    }
    let obj = unsafe { &*(handle as *const ListObj) };
    obj.data.with_read(|v| unsafe { *v.get_unchecked(idx as usize) })
}

#[no_mangle]
pub extern "C" fn __mayon_list_set(handle: i64, idx: i64, val: i64) {
    if handle == 0 {
        null_handle_trap("list", "__mayon_list_set");
    }
    let obj = unsafe { &*(handle as *const ListObj) };
    let old = obj.data.with_write(|v| {
        if idx < 0 || (idx as usize) >= v.len() {
            eprintln!(
                "runtime error: list index out of bounds: {} (len {})",
                idx,
                v.len()
            );
            std::process::exit(103);
        }
        let prev = v[idx as usize];
        v[idx as usize] = val;
        prev
    });
    if old != 0 && old != val {
        let drop_fn = obj.elem_drop.with_read(|d| *d);
        if let Some(f) = drop_fn {
            f(old);
        }
    }
}

#[no_mangle]
pub extern "C" fn __mayon_list_retain(handle: i64) {
    if handle != 0 {
        let obj = unsafe { &*(handle as *const ListObj) };
        obj.refcount.fetch_add(1, Ordering::Relaxed);
    }
}

#[no_mangle]
pub extern "C" fn __mayon_list_free(handle: i64) {
    if handle != 0 {
        let ptr = handle as *mut ListObj;
        let obj = unsafe { &*ptr };
        if obj.refcount.fetch_sub(1, Ordering::Release) == 1 {
            fence(Ordering::Acquire);
            unsafe {
                drop(Box::from_raw(ptr));
            }
        }
    }
}

#[no_mangle]
pub extern "C" fn __mayon_struct_new(num_fields: i64) -> i64 {
    let count = if num_fields < 0 {
        0
    } else {
        num_fields as usize
    };
    let mut fields = vec![0i64; count].into_boxed_slice();
    let data_ptr = AtomicPtr::new(fields.as_mut_ptr());
    let obj = Box::new(StructObj {
        data_ptr,
        len: count,
        refcount: AtomicUsize::new(1),
        data: SyncCell::new(fields),
        field_drops: SyncCell::new(None),
    });
    Box::into_raw(obj) as i64
}

#[no_mangle]
pub extern "C" fn __mayon_struct_set_field_drop(handle: i64, idx: i64, drop_fn: i64) {
    if handle == 0 {
        return;
    }
    let obj = unsafe { &*(handle as *const StructObj) };
    obj.field_drops.with_write(|drops| {
        if idx >= 0 && (idx as usize) < obj.len {
            let slice = drops.get_or_insert_with(|| vec![None; obj.len].into_boxed_slice());
            slice[idx as usize] = decode_drop_fn(drop_fn);
        }
    });
}

#[no_mangle]
pub extern "C" fn __mayon_struct_set(handle: i64, idx: i64, val: i64) {
    if handle == 0 {
        null_handle_trap("struct", "__mayon_struct_set");
    }
    let obj = unsafe { &*(handle as *const StructObj) };
    let old = obj.data.with_write(|fields| {
        if idx < 0 || (idx as usize) >= fields.len() {
            eprintln!(
                "runtime error: struct field index out of bounds: {} (len {})",
                idx,
                fields.len()
            );
            std::process::exit(103);
        }
        let prev = fields[idx as usize];
        fields[idx as usize] = val;
        prev
    });
    if old != 0 && old != val {
        let drop_fn = obj
            .field_drops
            .with_read(|d| d.as_ref().and_then(|s| s.get(idx as usize).copied().flatten()));
        if let Some(f) = drop_fn {
            f(old);
        }
    }
}

#[no_mangle]
pub extern "C" fn __mayon_struct_get(handle: i64, idx: i64) -> i64 {
    if handle == 0 {
        null_handle_trap("struct", "__mayon_struct_get");
    }
    let obj = unsafe { &*(handle as *const StructObj) };
    obj.data.with_read(|fields| {
        if idx < 0 || (idx as usize) >= fields.len() {
            eprintln!(
                "runtime error: struct field index out of bounds: {} (len {})",
                idx,
                fields.len()
            );
            std::process::exit(103);
        }
        fields[idx as usize]
    })
}

#[no_mangle]
pub extern "C" fn __mayon_struct_retain(handle: i64) {
    if handle != 0 {
        let obj = unsafe { &*(handle as *const StructObj) };
        obj.refcount.fetch_add(1, Ordering::Relaxed);
    }
}

#[no_mangle]
pub extern "C" fn __mayon_struct_free(handle: i64) {
    if handle != 0 {
        let ptr = handle as *mut StructObj;
        let obj = unsafe { &*ptr };
        if obj.refcount.fetch_sub(1, Ordering::Release) == 1 {
            fence(Ordering::Acquire);
            unsafe {
                drop(Box::from_raw(ptr));
            }
        }
    }
}

#[no_mangle]
pub extern "C" fn dict_new() -> i64 {
    let obj = Box::new(DictObj {
        refcount: AtomicUsize::new(1),
        data: SyncCell::new(HashMap::default()),
        val_drop: AtomicUsize::new(0),
    });
    Box::into_raw(obj) as i64
}

#[no_mangle]
pub extern "C" fn __mayon_dict_set_val_drop(handle: i64, drop_fn: i64) {
    if handle == 0 {
        return;
    }
    let obj = unsafe { &*(handle as *const DictObj) };
    obj.val_drop.store(drop_fn as usize, Ordering::Release);
}

#[no_mangle]
pub extern "C" fn __mayon_dict_set(handle: i64, key_handle: i64, val: i64) {
    if handle == 0 {
        null_handle_trap("dict", "__mayon_dict_set");
    }
    if key_handle == 0 {
        null_handle_trap("dict key", "__mayon_dict_set");
    }
    let obj = unsafe { &*(handle as *const DictObj) };
    let key = unsafe { CStr::from_ptr(key_handle as *const c_char) }.to_string_lossy();
    let old = obj.data.with_write(|map| {
        if let Some(slot) = map.get_mut(key.as_ref()) {
            let prev = *slot;
            *slot = val;
            Some(prev)
        } else {
            map.insert(key.into_owned(), val);
            None
        }
    });
    if let Some(old_val) = old {
        if old_val != 0 && old_val != val {
            let drop_ptr = obj.val_drop.load(Ordering::Acquire);
            if let Some(f) = decode_drop_fn(drop_ptr as i64) {
                f(old_val);
            }
        }
    }
}

#[no_mangle]
pub extern "C" fn __mayon_dict_get(handle: i64, key_handle: i64) -> i64 {
    if handle == 0 {
        null_handle_trap("dict", "__mayon_dict_get");
    }
    if key_handle == 0 {
        set_last_error("null dict key");
        return 0;
    }
    let obj = unsafe { &*(handle as *const DictObj) };
    let key = unsafe { CStr::from_ptr(key_handle as *const c_char) }.to_string_lossy();
    obj.data.with_read(|map| match map.get(key.as_ref()) {
        Some(&v) => {
            clear_last_error();
            v
        }
        None => {
            set_last_error(format!("key not found: {}", key));
            0
        }
    })
}

#[no_mangle]
pub extern "C" fn __mayon_dict_has(handle: i64, key_handle: i64) -> i8 {
    if handle == 0 || key_handle == 0 {
        return 0;
    }
    let obj = unsafe { &*(handle as *const DictObj) };
    let key = unsafe { CStr::from_ptr(key_handle as *const c_char) }.to_string_lossy();
    obj.data.with_read(|map| {
        if map.contains_key(key.as_ref()) {
            1
        } else {
            0
        }
    })
}

#[no_mangle]
pub extern "C" fn __mayon_dict_len(handle: i64) -> i64 {
    if handle == 0 {
        return 0;
    }
    let obj = unsafe { &*(handle as *const DictObj) };
    obj.data.with_read(|map| map.len() as i64)
}

#[no_mangle]
pub extern "C" fn __mayon_dict_retain(handle: i64) {
    if handle != 0 {
        let obj = unsafe { &*(handle as *const DictObj) };
        obj.refcount.fetch_add(1, Ordering::Relaxed);
    }
}

#[no_mangle]
pub extern "C" fn __mayon_dict_free(handle: i64) {
    if handle != 0 {
        let ptr = handle as *mut DictObj;
        let obj = unsafe { &*ptr };
        if obj.refcount.fetch_sub(1, Ordering::Release) == 1 {
            fence(Ordering::Acquire);
            unsafe {
                drop(Box::from_raw(ptr));
            }
        }
    }
}

#[no_mangle]
pub extern "C" fn __mayon_panic_div_zero() -> ! {
    eprintln!("runtime error: division or modulo by zero");
    std::process::exit(101);
}

#[no_mangle]
pub extern "C" fn __mayon_panic_div_zero_at(line: i64, col: i64) -> ! {
    eprintln!("runtime error at {}:{}: division or modulo by zero", line, col);
    std::process::exit(101);
}

#[no_mangle]
pub extern "C" fn __mayon_panic_contract(kind: i64) -> ! {
    if kind == 0 {
        eprintln!("runtime error: requires pre-condition violated");
    } else {
        eprintln!("runtime error: ensures post-condition violated");
    }
    std::process::exit(102);
}

#[no_mangle]
pub extern "C" fn __mayon_panic_contract_at(kind: i64, line: i64, col: i64) -> ! {
    if kind == 0 {
        eprintln!(
            "runtime error at {}:{}: requires pre-condition violated",
            line, col
        );
    } else {
        eprintln!(
            "runtime error at {}:{}: ensures post-condition violated",
            line, col
        );
    }
    std::process::exit(102);
}

#[no_mangle]
pub extern "C" fn __mayon_str_len(handle: i64) -> i64 {
    if handle == 0 {
        return 0;
    }
    let s = unsafe { CStr::from_ptr(handle as *const c_char) };
    s.to_bytes().len() as i64
}

#[no_mangle]
pub extern "C" fn __mayon_str_eq(a: i64, b: i64) -> i8 {
    if a == b {
        return 1;
    }
    if a == 0 || b == 0 {
        return 0;
    }
    let sa = unsafe { CStr::from_ptr(a as *const c_char) };
    let sb = unsafe { CStr::from_ptr(b as *const c_char) };
    if sa.to_bytes() == sb.to_bytes() {
        1
    } else {
        0
    }
}

#[no_mangle]
pub extern "C" fn __mayon_str_concat(a: i64, b: i64) -> i64 {
    let sa = if a == 0 {
        &b""[..]
    } else {
        unsafe { CStr::from_ptr(a as *const c_char) }.to_bytes()
    };
    let sb = if b == 0 {
        &b""[..]
    } else {
        unsafe { CStr::from_ptr(b as *const c_char) }.to_bytes()
    };
    let mut out = Vec::with_capacity(sa.len() + sb.len());
    out.extend_from_slice(sa);
    out.extend_from_slice(sb);
    let cstr = CString::new(out).unwrap_or_else(|_| CString::new("").unwrap());
    alloc_tracked_cstring(cstr)
}

#[no_mangle]
pub extern "C" fn __mayon_str_retain(handle: i64) {
    if handle == 0 {
        return;
    }
    let addr = handle as usize;
    if let Ok(mut map) = tracked_strings().lock() {
        if let Some(rc) = map.get_mut(&addr) {
            *rc += 1;
        }
    }
}

#[no_mangle]
pub extern "C" fn __mayon_str_free(handle: i64) {
    if handle == 0 {
        return;
    }
    let addr = handle as usize;
    let should_free = if let Ok(mut map) = tracked_strings().lock() {
        if let Some(rc) = map.get_mut(&addr) {
            if *rc > 1 {
                *rc -= 1;
                false
            } else {
                map.remove(&addr);
                true
            }
        } else {
            false
        }
    } else {
        false
    };
    if should_free {
        unsafe {
            drop(CString::from_raw(handle as *mut c_char));
        }
    }
}

#[no_mangle]
pub extern "C" fn __mayon_rt_tracked_string_count() -> i64 {
    if let Ok(map) = tracked_strings().lock() {
        map.len() as i64
    } else {
        0
    }
}

#[no_mangle]
pub extern "C" fn __mayon_rt_cleanup() {
    let ptrs: Vec<usize> = if let Ok(mut map) = tracked_strings().lock() {
        map.drain().map(|(addr, _)| addr).collect()
    } else {
        Vec::new()
    };
    for addr in ptrs {
        if addr != 0 {
            unsafe {
                drop(CString::from_raw(addr as *mut c_char));
            }
        }
    }
    let iter_ptrs: Vec<usize> = if let Ok(mut set) = tracked_range_iters().lock() {
        set.drain().collect()
    } else {
        Vec::new()
    };
    for addr in iter_ptrs {
        if addr != 0 {
            unsafe {
                drop(Box::from_raw(addr as *mut RangeIterObj));
            }
        }
    }
}

#[no_mangle]
pub extern "C" fn __mayon_print_exit(ret: i64) {
    if std::env::var("MAYON_VERBOSE")
        .is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
    {
        println!("main() returned: {}", ret);
    }
}

#[no_mangle]
pub extern "C" fn last_error() -> i64 {
    let msg = LAST_ERROR.with(|e| e.borrow().clone());
    let cstr = CString::new(msg).unwrap_or_else(|_| CString::new("").unwrap());
    alloc_tracked_cstring(cstr)
}

#[no_mangle]
pub extern "C" fn clear_error() {
    clear_last_error();
}

#[no_mangle]
pub extern "C" fn fs_write(path: i64, content: i64) -> i8 {
    if path == 0 || content == 0 {
        set_last_error("null path or content in fs_write");
        return 0;
    }
    let p = unsafe { CStr::from_ptr(path as *const c_char) }.to_string_lossy();
    let c = unsafe { CStr::from_ptr(content as *const c_char) }.to_bytes();
    match std::fs::write(p.as_ref(), c) {
        Ok(()) => {
            clear_last_error();
            1
        }
        Err(e) => {
            set_last_error(e.to_string());
            0
        }
    }
}

#[no_mangle]
pub extern "C" fn fs_read(path: i64) -> i64 {
    if path == 0 {
        set_last_error("null path in fs_read");
        return alloc_tracked_cstring(CString::new("").unwrap());
    }
    let p = unsafe { CStr::from_ptr(path as *const c_char) }.to_string_lossy();
    let content = match std::fs::read_to_string(p.as_ref()) {
        Ok(s) => {
            clear_last_error();
            s
        }
        Err(e) => {
            set_last_error(e.to_string());
            String::new()
        }
    };
    let cstr = CString::new(content).unwrap_or_else(|_| CString::new("").unwrap());
    alloc_tracked_cstring(cstr)
}

#[no_mangle]
pub extern "C" fn fs_exists(path: i64) -> i8 {
    if path == 0 {
        return 0;
    }
    let p = unsafe { CStr::from_ptr(path as *const c_char) }.to_string_lossy();
    if std::path::Path::new(p.as_ref()).exists() {
        1
    } else {
        0
    }
}

#[no_mangle]
pub extern "C" fn fs_remove(path: i64) -> i8 {
    if path == 0 {
        set_last_error("null path in fs_remove");
        return 0;
    }
    let p = unsafe { CStr::from_ptr(path as *const c_char) }.to_string_lossy();
    match std::fs::remove_file(p.as_ref()) {
        Ok(()) => {
            clear_last_error();
            1
        }
        Err(e) => {
            set_last_error(e.to_string());
            0
        }
    }
}

#[no_mangle]
pub extern "C" fn env_get(key: i64) -> i64 {
    if key == 0 {
        set_last_error("null key in env_get");
        return alloc_tracked_cstring(CString::new("").unwrap());
    }
    let k = unsafe { CStr::from_ptr(key as *const c_char) }.to_string_lossy();
    let val = match std::env::var(k.as_ref()) {
        Ok(v) => {
            clear_last_error();
            v
        }
        Err(_) => {
            set_last_error(format!("env var not set: {}", k));
            String::new()
        }
    };
    let cstr = CString::new(val).unwrap_or_else(|_| CString::new("").unwrap());
    alloc_tracked_cstring(cstr)
}

#[no_mangle]
pub extern "C" fn time_now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[no_mangle]
pub extern "C" fn time_sleep_ms(ms: i64) {
    if ms > 0 {
        std::thread::sleep(std::time::Duration::from_millis(ms as u64));
    }
}

#[no_mangle]
pub extern "C" fn fs_append(path: i64, content: i64) -> i8 {
    use std::io::Write;
    if path == 0 || content == 0 {
        set_last_error("null path or content in fs_append");
        return 0;
    }
    let p = unsafe { CStr::from_ptr(path as *const c_char) }.to_string_lossy();
    let c = unsafe { CStr::from_ptr(content as *const c_char) }.to_bytes();
    match std::fs::OpenOptions::new().create(true).append(true).open(p.as_ref()) {
        Ok(mut f) => match f.write_all(c) {
            Ok(()) => {
                clear_last_error();
                1
            }
            Err(e) => {
                set_last_error(e.to_string());
                0
            }
        },
        Err(e) => {
            set_last_error(e.to_string());
            0
        }
    }
}

#[no_mangle]
pub extern "C" fn fs_mkdir(path: i64) -> i8 {
    if path == 0 {
        set_last_error("null path in fs_mkdir");
        return 0;
    }
    let p = unsafe { CStr::from_ptr(path as *const c_char) }.to_string_lossy();
    match std::fs::create_dir_all(p.as_ref()) {
        Ok(()) => {
            clear_last_error();
            1
        }
        Err(e) => {
            set_last_error(e.to_string());
            0
        }
    }
}

#[no_mangle]
pub extern "C" fn fs_rmdir(path: i64) -> i8 {
    if path == 0 {
        set_last_error("null path in fs_rmdir");
        return 0;
    }
    let p = unsafe { CStr::from_ptr(path as *const c_char) }.to_string_lossy();
    match std::fs::remove_dir_all(p.as_ref()) {
        Ok(()) => {
            clear_last_error();
            1
        }
        Err(e) => {
            set_last_error(e.to_string());
            0
        }
    }
}

#[no_mangle]
pub extern "C" fn fs_is_file(path: i64) -> i8 {
    if path == 0 {
        return 0;
    }
    let p = unsafe { CStr::from_ptr(path as *const c_char) }.to_string_lossy();
    if std::path::Path::new(p.as_ref()).is_file() { 1 } else { 0 }
}

#[no_mangle]
pub extern "C" fn fs_is_dir(path: i64) -> i8 {
    if path == 0 {
        return 0;
    }
    let p = unsafe { CStr::from_ptr(path as *const c_char) }.to_string_lossy();
    if std::path::Path::new(p.as_ref()).is_dir() { 1 } else { 0 }
}

#[no_mangle]
pub extern "C" fn fs_copy(src: i64, dst: i64) -> i8 {
    if src == 0 || dst == 0 {
        set_last_error("null path in fs_copy");
        return 0;
    }
    let s = unsafe { CStr::from_ptr(src as *const c_char) }.to_string_lossy();
    let d = unsafe { CStr::from_ptr(dst as *const c_char) }.to_string_lossy();
    match std::fs::copy(s.as_ref(), d.as_ref()) {
        Ok(_) => {
            clear_last_error();
            1
        }
        Err(e) => {
            set_last_error(e.to_string());
            0
        }
    }
}

#[no_mangle]
pub extern "C" fn fs_rename(src: i64, dst: i64) -> i8 {
    if src == 0 || dst == 0 {
        set_last_error("null path in fs_rename");
        return 0;
    }
    let s = unsafe { CStr::from_ptr(src as *const c_char) }.to_string_lossy();
    let d = unsafe { CStr::from_ptr(dst as *const c_char) }.to_string_lossy();
    match std::fs::rename(s.as_ref(), d.as_ref()) {
        Ok(()) => {
            clear_last_error();
            1
        }
        Err(e) => {
            set_last_error(e.to_string());
            0
        }
    }
}

#[no_mangle]
pub extern "C" fn fs_size(path: i64) -> i64 {
    if path == 0 {
        set_last_error("null path in fs_size");
        return -1;
    }
    let p = unsafe { CStr::from_ptr(path as *const c_char) }.to_string_lossy();
    match std::fs::metadata(p.as_ref()) {
        Ok(m) => {
            clear_last_error();
            m.len() as i64
        }
        Err(e) => {
            set_last_error(e.to_string());
            -1
        }
    }
}

#[no_mangle]
pub extern "C" fn fs_list_dir(path: i64) -> i64 {
    let list = __mayon_list_new();
    if path == 0 {
        set_last_error("null path in fs_list_dir");
        return list;
    }
    let p = unsafe { CStr::from_ptr(path as *const c_char) }.to_string_lossy();
    match std::fs::read_dir(p.as_ref()) {
        Ok(entries) => {
            clear_last_error();
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                let cstr = CString::new(name).unwrap_or_else(|_| CString::new("").unwrap());
                let s_handle = alloc_tracked_cstring(cstr);
                __mayon_list_push(list, s_handle);
            }
        }
        Err(e) => {
            set_last_error(e.to_string());
        }
    }
    list
}

#[no_mangle]
pub extern "C" fn env_set(key: i64, val: i64) -> i8 {
    if key == 0 || val == 0 {
        set_last_error("null key or val in env_set");
        return 0;
    }
    let k = unsafe { CStr::from_ptr(key as *const c_char) }.to_string_lossy();
    let v = unsafe { CStr::from_ptr(val as *const c_char) }.to_string_lossy();
    std::env::set_var(k.as_ref(), v.as_ref());
    clear_last_error();
    1
}

#[no_mangle]
pub extern "C" fn env_remove(key: i64) -> i8 {
    if key == 0 {
        set_last_error("null key in env_remove");
        return 0;
    }
    let k = unsafe { CStr::from_ptr(key as *const c_char) }.to_string_lossy();
    std::env::remove_var(k.as_ref());
    clear_last_error();
    1
}

#[no_mangle]
pub extern "C" fn env_has(key: i64) -> i8 {
    if key == 0 {
        return 0;
    }
    let k = unsafe { CStr::from_ptr(key as *const c_char) }.to_string_lossy();
    if std::env::var_os(k.as_ref()).is_some() { 1 } else { 0 }
}

#[no_mangle]
pub extern "C" fn os_cwd() -> i64 {
    let cwd = match std::env::current_dir() {
        Ok(p) => {
            clear_last_error();
            p.to_string_lossy().into_owned()
        }
        Err(e) => {
            set_last_error(e.to_string());
            String::new()
        }
    };
    let cstr = CString::new(cwd).unwrap_or_else(|_| CString::new("").unwrap());
    alloc_tracked_cstring(cstr)
}

#[no_mangle]
pub extern "C" fn os_chdir(path: i64) -> i8 {
    if path == 0 {
        set_last_error("null path in os_chdir");
        return 0;
    }
    let p = unsafe { CStr::from_ptr(path as *const c_char) }.to_string_lossy();
    match std::env::set_current_dir(p.as_ref()) {
        Ok(()) => {
            clear_last_error();
            1
        }
        Err(e) => {
            set_last_error(e.to_string());
            0
        }
    }
}

#[no_mangle]
pub extern "C" fn os_name() -> i64 {
    let cstr = CString::new(std::env::consts::OS).unwrap_or_else(|_| CString::new("").unwrap());
    alloc_tracked_cstring(cstr)
}

#[no_mangle]
pub extern "C" fn os_arch() -> i64 {
    let cstr = CString::new(std::env::consts::ARCH).unwrap_or_else(|_| CString::new("").unwrap());
    alloc_tracked_cstring(cstr)
}

#[no_mangle]
pub extern "C" fn os_pid() -> i64 {
    std::process::id() as i64
}

#[no_mangle]
pub extern "C" fn os_exit(code: i64) {
    std::process::exit(code as i32);
}

#[no_mangle]
pub extern "C" fn proc_run(cmd: i64) -> i64 {
    if cmd == 0 {
        set_last_error("null cmd in proc_run");
        return -1;
    }
    let c = unsafe { CStr::from_ptr(cmd as *const c_char) }.to_string_lossy();
    let res = if cfg!(windows) {
        std::process::Command::new("cmd").args(["/C", c.as_ref()]).status()
    } else {
        std::process::Command::new("sh").args(["-c", c.as_ref()]).status()
    };
    match res {
        Ok(status) => {
            clear_last_error();
            status.code().unwrap_or(-1) as i64
        }
        Err(e) => {
            set_last_error(e.to_string());
            -1
        }
    }
}

#[no_mangle]
pub extern "C" fn proc_output(cmd: i64) -> i64 {
    if cmd == 0 {
        set_last_error("null cmd in proc_output");
        return alloc_tracked_cstring(CString::new("").unwrap());
    }
    let c = unsafe { CStr::from_ptr(cmd as *const c_char) }.to_string_lossy();
    let res = if cfg!(windows) {
        std::process::Command::new("cmd").args(["/C", c.as_ref()]).output()
    } else {
        std::process::Command::new("sh").args(["-c", c.as_ref()]).output()
    };
    let out_str = match res {
        Ok(output) => {
            clear_last_error();
            String::from_utf8_lossy(&output.stdout).into_owned()
        }
        Err(e) => {
            set_last_error(e.to_string());
            String::new()
        }
    };
    let cstr = CString::new(out_str).unwrap_or_else(|_| CString::new("").unwrap());
    alloc_tracked_cstring(cstr)
}

#[no_mangle]
pub extern "C" fn path_join(a: i64, b: i64) -> i64 {
    let sa = if a == 0 {
        String::new()
    } else {
        unsafe { CStr::from_ptr(a as *const c_char) }.to_string_lossy().into_owned()
    };
    let sb = if b == 0 {
        String::new()
    } else {
        unsafe { CStr::from_ptr(b as *const c_char) }.to_string_lossy().into_owned()
    };
    let joined = std::path::Path::new(&sa).join(&sb);
    let cstr = CString::new(joined.to_string_lossy().as_ref())
        .unwrap_or_else(|_| CString::new("").unwrap());
    alloc_tracked_cstring(cstr)
}

#[no_mangle]
pub extern "C" fn path_basename(p: i64) -> i64 {
    let out = if p == 0 {
        String::new()
    } else {
        let sp = unsafe { CStr::from_ptr(p as *const c_char) }.to_string_lossy();
        std::path::Path::new(sp.as_ref())
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let cstr = CString::new(out).unwrap_or_else(|_| CString::new("").unwrap());
    alloc_tracked_cstring(cstr)
}

#[no_mangle]
pub extern "C" fn path_dirname(p: i64) -> i64 {
    let out = if p == 0 {
        String::new()
    } else {
        let sp = unsafe { CStr::from_ptr(p as *const c_char) }.to_string_lossy();
        std::path::Path::new(sp.as_ref())
            .parent()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let cstr = CString::new(out).unwrap_or_else(|_| CString::new("").unwrap());
    alloc_tracked_cstring(cstr)
}

#[no_mangle]
pub extern "C" fn path_ext(p: i64) -> i64 {
    let out = if p == 0 {
        String::new()
    } else {
        let sp = unsafe { CStr::from_ptr(p as *const c_char) }.to_string_lossy();
        std::path::Path::new(sp.as_ref())
            .extension()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let cstr = CString::new(out).unwrap_or_else(|_| CString::new("").unwrap());
    alloc_tracked_cstring(cstr)
}

// ---------------------------------------------------------------------------
// Built-in Multithreading Primitives
// ---------------------------------------------------------------------------

#[no_mangle]
pub extern "C" fn cpu_count() -> i64 {
    std::thread::available_parallelism()
        .map(|n| n.get() as i64)
        .unwrap_or(1)
}

#[no_mangle]
pub extern "C" fn thread_id() -> i64 {
    CUR_THREAD_ID.with(|id| *id)
}

#[no_mangle]
pub extern "C" fn thread_sleep_ms(ms: i64) {
    time_sleep_ms(ms);
}

/// Spawns a new OS thread invoking `fn_ptr(arg) -> i64`.
/// Returns an opaque handle to be passed to `thread_join`.
#[no_mangle]
pub extern "C" fn thread_spawn(fn_ptr: i64, arg: i64) -> i64 {
    if fn_ptr == 0 {
        set_last_error("null function pointer in thread_spawn");
        return 0;
    }
    // Flip to synchronized container mode before the OS thread begins executing.
    MULTITHREADED.store(true, Ordering::SeqCst);
    let addr = fn_ptr as usize;
    let join_handle = std::thread::spawn(move || {
        let f: extern "C" fn(i64) -> i64 = unsafe { std::mem::transmute(addr) };
        f(arg)
    });
    let obj = Box::new(MayonThread {
        handle: Mutex::new(Some(join_handle)),
    });
    clear_last_error();
    Box::into_raw(obj) as i64
}

/// Joins a thread spawned by `thread_spawn`, returning its `i64` result and freeing the handle.
#[no_mangle]
pub extern "C" fn thread_join(handle: i64) -> i64 {
    if handle == 0 {
        set_last_error("null handle in thread_join");
        return 0;
    }
    let obj = unsafe { Box::from_raw(handle as *mut MayonThread) };
    let mut guard = obj.handle.lock().unwrap_or_else(|e| e.into_inner());
    match guard.take() {
        Some(jh) => match jh.join() {
            Ok(val) => {
                clear_last_error();
                val
            }
            Err(_) => {
                set_last_error("worker thread panicked");
                0
            }
        },
        None => {
            set_last_error("thread already joined");
            0
        }
    }
}

type TaskCompletion = std::sync::Arc<(Mutex<Option<i64>>, std::sync::Condvar)>;

struct PoolJob {
    fn_addr: usize,
    arg: i64,
    completion: TaskCompletion,
}

fn task_pool_sender() -> &'static std::sync::mpsc::Sender<PoolJob> {
    static POOL: OnceLock<std::sync::mpsc::Sender<PoolJob>> = OnceLock::new();
    POOL.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<PoolJob>();
        let shared_rx = std::sync::Arc::new(Mutex::new(rx));
        let num_workers = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4);
        for _ in 0..num_workers {
            let rx_clone = std::sync::Arc::clone(&shared_rx);
            std::thread::spawn(move || loop {
                let job = {
                    let guard = rx_clone.lock().unwrap_or_else(|e| e.into_inner());
                    guard.recv()
                };
                let Ok(job) = job else { break };
                let f: extern "C" fn(i64) -> i64 = unsafe { std::mem::transmute(job.fn_addr) };
                let res = f(job.arg);
                let (lock, cvar) = &*job.completion;
                let mut done = lock.lock().unwrap_or_else(|e| e.into_inner());
                *done = Some(res);
                cvar.notify_one();
            });
        }
        tx
    })
}

/// Schedules an `async def` function on the multi-core worker pool and returns a `Task[T]` handle.
#[no_mangle]
pub extern "C" fn mayon_task_spawn(fn_ptr: i64, arg: i64) -> i64 {
    if fn_ptr == 0 {
        set_last_error("null function pointer in mayon_task_spawn");
        return 0;
    }
    MULTITHREADED.store(true, Ordering::SeqCst);
    let completion: TaskCompletion =
        std::sync::Arc::new((Mutex::new(None), std::sync::Condvar::new()));
    let job = PoolJob {
        fn_addr: fn_ptr as usize,
        arg,
        completion: std::sync::Arc::clone(&completion),
    };
    if task_pool_sender().send(job).is_err() {
        set_last_error("task pool shut down");
        return 0;
    }
    Box::into_raw(Box::new(completion)) as i64
}

/// Awaits a `Task[T]` handle, returning its `i64` result and freeing the task handle.
#[no_mangle]
pub extern "C" fn mayon_task_await(handle: i64) -> i64 {
    if handle == 0 {
        set_last_error("null task handle in await");
        return 0;
    }
    let completion = unsafe { Box::from_raw(handle as *mut TaskCompletion) };
    let (lock, cvar) = &**completion;
    let mut done = lock.lock().unwrap_or_else(|e| e.into_inner());
    while done.is_none() {
        done = cvar.wait(done).unwrap_or_else(|e| e.into_inner());
    }
    done.unwrap_or(0)
}

/// Returns `true` (1) if the thread has finished executing without blocking.
#[no_mangle]
pub extern "C" fn thread_is_finished(handle: i64) -> i8 {
    if handle == 0 {
        return 1;
    }
    let obj = unsafe { &*(handle as *const MayonThread) };
    let guard = obj.handle.lock().unwrap_or_else(|e| e.into_inner());
    match guard.as_ref() {
        Some(jh) => if jh.is_finished() { 1 } else { 0 },
        None => 1,
    }
}

// --- Mutex ---

#[no_mangle]
pub extern "C" fn mutex_new() -> i64 {
    let m = Box::new(MayonMutex {
        locked: Mutex::new(false),
        cvar: Condvar::new(),
    });
    Box::into_raw(m) as i64
}

#[no_mangle]
pub extern "C" fn mutex_lock(handle: i64) {
    if handle == 0 {
        null_handle_trap("mutex", "mutex_lock");
    }
    let m = unsafe { &*(handle as *const MayonMutex) };
    let mut guard = m.locked.lock().unwrap_or_else(|e| e.into_inner());
    while *guard {
        guard = m.cvar.wait(guard).unwrap_or_else(|e| e.into_inner());
    }
    *guard = true;
}

#[no_mangle]
pub extern "C" fn mutex_unlock(handle: i64) {
    if handle == 0 {
        return;
    }
    let m = unsafe { &*(handle as *const MayonMutex) };
    let mut guard = m.locked.lock().unwrap_or_else(|e| e.into_inner());
    *guard = false;
    m.cvar.notify_one();
}

#[no_mangle]
pub extern "C" fn mutex_free(handle: i64) {
    if handle != 0 {
        unsafe {
            drop(Box::from_raw(handle as *mut MayonMutex));
        }
    }
}

// --- AtomicInt ---

#[no_mangle]
pub extern "C" fn atomic_new(initial: i64) -> i64 {
    let a = Box::new(AtomicI64::new(initial));
    Box::into_raw(a) as i64
}

#[no_mangle]
pub extern "C" fn atomic_load(handle: i64) -> i64 {
    if handle == 0 {
        null_handle_trap("atomic", "atomic_load");
    }
    let a = unsafe { &*(handle as *const AtomicI64) };
    a.load(Ordering::SeqCst)
}

#[no_mangle]
pub extern "C" fn atomic_store(handle: i64, val: i64) {
    if handle == 0 {
        null_handle_trap("atomic", "atomic_store");
    }
    let a = unsafe { &*(handle as *const AtomicI64) };
    a.store(val, Ordering::SeqCst);
}

#[no_mangle]
pub extern "C" fn atomic_add(handle: i64, delta: i64) -> i64 {
    if handle == 0 {
        null_handle_trap("atomic", "atomic_add");
    }
    let a = unsafe { &*(handle as *const AtomicI64) };
    a.fetch_add(delta, Ordering::SeqCst)
}

#[no_mangle]
pub extern "C" fn atomic_cas(handle: i64, expected: i64, new_val: i64) -> i8 {
    if handle == 0 {
        null_handle_trap("atomic", "atomic_cas");
    }
    let a = unsafe { &*(handle as *const AtomicI64) };
    if a.compare_exchange(expected, new_val, Ordering::SeqCst, Ordering::SeqCst)
        .is_ok()
    {
        1
    } else {
        0
    }
}

#[no_mangle]
pub extern "C" fn atomic_free(handle: i64) {
    if handle != 0 {
        unsafe {
            drop(Box::from_raw(handle as *mut AtomicI64));
        }
    }
}

// --- Channel (MPMC unbounded queue) ---

#[no_mangle]
pub extern "C" fn chan_new() -> i64 {
    let ch = Box::new(MayonChannel {
        state: Mutex::new((VecDeque::new(), false)),
        cvar: Condvar::new(),
    });
    Box::into_raw(ch) as i64
}

#[no_mangle]
pub extern "C" fn chan_send(handle: i64, val: i64) -> i8 {
    if handle == 0 {
        return 0;
    }
    let ch = unsafe { &*(handle as *const MayonChannel) };
    let mut guard = ch.state.lock().unwrap_or_else(|e| e.into_inner());
    if guard.1 {
        set_last_error("send on closed channel");
        return 0;
    }
    guard.0.push_back(val);
    ch.cvar.notify_one();
    1
}

#[no_mangle]
pub extern "C" fn chan_recv(handle: i64) -> i64 {
    if handle == 0 {
        null_handle_trap("channel", "chan_recv");
    }
    let ch = unsafe { &*(handle as *const MayonChannel) };
    let mut guard = ch.state.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        if let Some(v) = guard.0.pop_front() {
            clear_last_error();
            return v;
        }
        if guard.1 {
            set_last_error("channel closed");
            return 0;
        }
        guard = ch.cvar.wait(guard).unwrap_or_else(|e| e.into_inner());
    }
}

#[no_mangle]
pub extern "C" fn chan_try_recv(handle: i64) -> i64 {
    if handle == 0 {
        set_last_error("null channel handle");
        return 0;
    }
    let ch = unsafe { &*(handle as *const MayonChannel) };
    let mut guard = ch.state.lock().unwrap_or_else(|e| e.into_inner());
    match guard.0.pop_front() {
        Some(v) => {
            clear_last_error();
            v
        }
        None => {
            set_last_error("channel empty");
            0
        }
    }
}

#[no_mangle]
pub extern "C" fn chan_len(handle: i64) -> i64 {
    if handle == 0 {
        return 0;
    }
    let ch = unsafe { &*(handle as *const MayonChannel) };
    let guard = ch.state.lock().unwrap_or_else(|e| e.into_inner());
    guard.0.len() as i64
}

#[no_mangle]
pub extern "C" fn chan_close(handle: i64) {
    if handle == 0 {
        return;
    }
    let ch = unsafe { &*(handle as *const MayonChannel) };
    let mut guard = ch.state.lock().unwrap_or_else(|e| e.into_inner());
    guard.1 = true;
    ch.cvar.notify_all();
}

#[no_mangle]
pub extern "C" fn chan_free(handle: i64) {
    if handle != 0 {
        unsafe {
            drop(Box::from_raw(handle as *mut MayonChannel));
        }
    }
}

// ---------------------------------------------------------------------------
// Built-in Multiprocessing Primitives
// ---------------------------------------------------------------------------

/// Spawns a child OS process asynchronously and returns an opaque process handle (0 on error).
#[no_mangle]
pub extern "C" fn proc_spawn(cmd: i64) -> i64 {
    if cmd == 0 {
        set_last_error("null cmd in proc_spawn");
        return 0;
    }
    let c = unsafe { CStr::from_ptr(cmd as *const c_char) }.to_string_lossy();
    let res = if cfg!(windows) {
        std::process::Command::new("cmd")
            .args(["/C", c.as_ref()])
            .spawn()
    } else {
        std::process::Command::new("sh")
            .args(["-c", c.as_ref()])
            .spawn()
    };
    match res {
        Ok(child) => {
            let pid = child.id();
            let obj = Box::new(MayonChild {
                child: Mutex::new(child),
                pid,
            });
            clear_last_error();
            Box::into_raw(obj) as i64
        }
        Err(e) => {
            set_last_error(e.to_string());
            0
        }
    }
}

/// Returns the OS PID of a process spawned by `proc_spawn`.
#[no_mangle]
pub extern "C" fn proc_pid(handle: i64) -> i64 {
    if handle == 0 {
        return -1;
    }
    let obj = unsafe { &*(handle as *const MayonChild) };
    obj.pid as i64
}

/// Blocks until the spawned child process exits, returns its exit code, and frees the handle.
#[no_mangle]
pub extern "C" fn proc_wait(handle: i64) -> i64 {
    if handle == 0 {
        set_last_error("null handle in proc_wait");
        return -1;
    }
    let obj = unsafe { Box::from_raw(handle as *mut MayonChild) };
    let mut guard = obj.child.lock().unwrap_or_else(|e| e.into_inner());
    match guard.wait() {
        Ok(status) => {
            clear_last_error();
            status.code().unwrap_or(-1) as i64
        }
        Err(e) => {
            set_last_error(e.to_string());
            -1
        }
    }
}

/// Non-blocking status check for a spawned child process.
/// Returns `-2` if still running, `-1` on error, or the process exit code if exited.
#[no_mangle]
pub extern "C" fn proc_try_wait(handle: i64) -> i64 {
    if handle == 0 {
        set_last_error("null handle in proc_try_wait");
        return -1;
    }
    let obj = unsafe { &*(handle as *const MayonChild) };
    let mut guard = obj.child.lock().unwrap_or_else(|e| e.into_inner());
    match guard.try_wait() {
        Ok(Some(status)) => {
            clear_last_error();
            status.code().unwrap_or(-1) as i64
        }
        Ok(None) => -2,
        Err(e) => {
            set_last_error(e.to_string());
            -1
        }
    }
}

/// Terminates a running child process spawned by `proc_spawn`.
#[no_mangle]
pub extern "C" fn proc_kill(handle: i64) -> i8 {
    if handle == 0 {
        set_last_error("null handle in proc_kill");
        return 0;
    }
    let obj = unsafe { &*(handle as *const MayonChild) };
    let mut guard = obj.child.lock().unwrap_or_else(|e| e.into_inner());
    match guard.kill() {
        Ok(()) => {
            clear_last_error();
            1
        }
        Err(e) => {
            set_last_error(e.to_string());
            0
        }
    }
}

// ============================================================================
// JSON (zero-dependency recursive-descent parser & serializer)
// ============================================================================

#[derive(Debug, Clone, PartialEq)]
enum JsonVal {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Array(Vec<JsonVal>),
    Object(Vec<(String, JsonVal)>),
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            bytes: src.as_bytes(),
            pos: 0,
        }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn parse_val(&mut self) -> Result<JsonVal, String> {
        self.skip_ws();
        let &b = self
            .bytes
            .get(self.pos)
            .ok_or_else(|| "unexpected end of JSON".to_string())?;
        match b {
            b'n' => {
                if self.bytes[self.pos..].starts_with(b"null") {
                    self.pos += 4;
                    Ok(JsonVal::Null)
                } else {
                    Err("invalid literal in JSON".to_string())
                }
            }
            b't' => {
                if self.bytes[self.pos..].starts_with(b"true") {
                    self.pos += 4;
                    Ok(JsonVal::Bool(true))
                } else {
                    Err("invalid literal in JSON".to_string())
                }
            }
            b'f' => {
                if self.bytes[self.pos..].starts_with(b"false") {
                    self.pos += 5;
                    Ok(JsonVal::Bool(false))
                } else {
                    Err("invalid literal in JSON".to_string())
                }
            }
            b'"' => self.parse_str().map(JsonVal::Str),
            b'[' => self.parse_array(),
            b'{' => self.parse_object(),
            b'-' | b'0'..=b'9' => self.parse_number(),
            _ => Err(format!("unexpected byte '{}' in JSON", b as char)),
        }
    }

    fn parse_str(&mut self) -> Result<String, String> {
        if self.bytes.get(self.pos) != Some(&b'"') {
            return Err("expected '\"'".to_string());
        }
        self.pos += 1;
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            self.pos += 1;
            match b {
                b'"' => return Ok(out),
                b'\\' => {
                    let esc = *self
                        .bytes
                        .get(self.pos)
                        .ok_or_else(|| "unterminated escape in JSON string".to_string())?;
                    self.pos += 1;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'b' => out.push('\u{0008}'),
                        b'f' => out.push('\u{000C}'),
                        other => out.push(other as char),
                    }
                }
                _ => {
                    // Preserve UTF-8 sequences
                    self.pos -= 1;
                    let rest = std::str::from_utf8(&self.bytes[self.pos..])
                        .map_err(|_| "invalid UTF-8 in JSON string".to_string())?;
                    let ch = rest.chars().next().unwrap();
                    out.push(ch);
                    self.pos += ch.len_utf8();
                }
            }
        }
        Err("unterminated JSON string".to_string())
    }

    fn parse_number(&mut self) -> Result<JsonVal, String> {
        let start = self.pos;
        if self.bytes.get(self.pos) == Some(&b'-') {
            self.pos += 1;
        }
        let mut is_float = false;
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
            self.pos += 1;
        }
        if self.bytes.get(self.pos) == Some(&b'.') {
            is_float = true;
            self.pos += 1;
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                self.pos += 1;
            }
        }
        if matches!(self.bytes.get(self.pos), Some(b'e' | b'E')) {
            is_float = true;
            self.pos += 1;
            if matches!(self.bytes.get(self.pos), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                self.pos += 1;
            }
        }
        let s = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|_| "invalid UTF-8 in JSON number".to_string())?;
        if is_float {
            s.parse::<f64>()
                .map(JsonVal::Float)
                .map_err(|_| format!("invalid JSON float '{}'", s))
        } else {
            s.parse::<i64>()
                .map(JsonVal::Int)
                .map_err(|_| format!("invalid JSON int '{}'", s))
        }
    }

    fn parse_array(&mut self) -> Result<JsonVal, String> {
        self.pos += 1; // '['
        let mut elems = Vec::new();
        self.skip_ws();
        if self.bytes.get(self.pos) == Some(&b']') {
            self.pos += 1;
            return Ok(JsonVal::Array(elems));
        }
        loop {
            elems.push(self.parse_val()?);
            self.skip_ws();
            match self.bytes.get(self.pos) {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Ok(JsonVal::Array(elems));
                }
                _ => return Err("expected ',' or ']' in JSON array".to_string()),
            }
        }
    }

    fn parse_object(&mut self) -> Result<JsonVal, String> {
        self.pos += 1; // '{'
        let mut entries = Vec::new();
        self.skip_ws();
        if self.bytes.get(self.pos) == Some(&b'}') {
            self.pos += 1;
            return Ok(JsonVal::Object(entries));
        }
        loop {
            self.skip_ws();
            let key = self.parse_str()?;
            self.skip_ws();
            if self.bytes.get(self.pos) != Some(&b':') {
                return Err("expected ':' after JSON object key".to_string());
            }
            self.pos += 1;
            let val = self.parse_val()?;
            entries.push((key, val));
            self.skip_ws();
            match self.bytes.get(self.pos) {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(JsonVal::Object(entries));
                }
                _ => return Err("expected ',' or '}' in JSON object".to_string()),
            }
        }
    }
}

fn json_escape_str(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

fn json_write(val: &JsonVal, out: &mut String) {
    match val {
        JsonVal::Null => out.push_str("null"),
        JsonVal::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        JsonVal::Int(n) => out.push_str(&n.to_string()),
        JsonVal::Float(f) => out.push_str(&f.to_string()),
        JsonVal::Str(s) => json_escape_str(s, out),
        JsonVal::Array(arr) => {
            out.push('[');
            for (i, item) in arr.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                json_write(item, out);
            }
            out.push(']');
        }
        JsonVal::Object(entries) => {
            out.push('{');
            for (i, (k, v)) in entries.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                json_escape_str(k, out);
                out.push(':');
                json_write(v, out);
            }
            out.push('}');
        }
    }
}

fn json_find<'a>(val: &'a JsonVal, key: &str) -> Option<&'a JsonVal> {
    if let JsonVal::Object(entries) = val {
        entries.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v)
    } else {
        None
    }
}

#[no_mangle]
pub extern "C" fn json_parse(src: i64) -> i64 {
    if src == 0 {
        set_last_error("json_parse: null string");
        return 0;
    }
    let s = unsafe { CStr::from_ptr(src as *const c_char) }.to_string_lossy();
    let mut parser = JsonParser::new(&s);
    match parser.parse_val() {
        Ok(val) => {
            parser.skip_ws();
            if parser.pos != parser.bytes.len() {
                set_last_error("json_parse: trailing characters after JSON value");
                return 0;
            }
            clear_last_error();
            Box::into_raw(Box::new(val)) as i64
        }
        Err(e) => {
            set_last_error(e);
            0
        }
    }
}

#[no_mangle]
pub extern "C" fn json_is_valid(src: i64) -> i8 {
    if src == 0 {
        return 0;
    }
    let s = unsafe { CStr::from_ptr(src as *const c_char) }.to_string_lossy();
    let mut parser = JsonParser::new(&s);
    match parser.parse_val() {
        Ok(_) => {
            parser.skip_ws();
            if parser.pos == parser.bytes.len() {
                1
            } else {
                0
            }
        }
        Err(_) => 0,
    }
}

#[no_mangle]
pub extern "C" fn json_has(h: i64, key: i64) -> i8 {
    if h == 0 || key == 0 {
        return 0;
    }
    let val = unsafe { &*(h as *const JsonVal) };
    let k = unsafe { CStr::from_ptr(key as *const c_char) }.to_string_lossy();
    if json_find(val, &k).is_some() {
        1
    } else {
        0
    }
}

#[no_mangle]
pub extern "C" fn json_get_str(h: i64, key: i64) -> i64 {
    if h == 0 || key == 0 {
        set_last_error("json_get_str: null handle or key");
        return alloc_tracked_cstring(CString::new("").unwrap());
    }
    let val = unsafe { &*(h as *const JsonVal) };
    let k = unsafe { CStr::from_ptr(key as *const c_char) }.to_string_lossy();
    match json_find(val, &k) {
        Some(JsonVal::Str(s)) => {
            clear_last_error();
            alloc_tracked_cstring(CString::new(s.as_str()).unwrap_or_else(|_| CString::new("").unwrap()))
        }
        _ => {
            set_last_error(format!("json_get_str: missing or non-string key '{}'", k));
            alloc_tracked_cstring(CString::new("").unwrap())
        }
    }
}

#[no_mangle]
pub extern "C" fn json_get_int(h: i64, key: i64) -> i64 {
    if h == 0 || key == 0 {
        return 0;
    }
    let val = unsafe { &*(h as *const JsonVal) };
    let k = unsafe { CStr::from_ptr(key as *const c_char) }.to_string_lossy();
    match json_find(val, &k) {
        Some(JsonVal::Int(n)) => *n,
        Some(JsonVal::Float(f)) => *f as i64,
        _ => 0,
    }
}

#[no_mangle]
pub extern "C" fn json_get_float(h: i64, key: i64) -> f64 {
    if h == 0 || key == 0 {
        return 0.0;
    }
    let val = unsafe { &*(h as *const JsonVal) };
    let k = unsafe { CStr::from_ptr(key as *const c_char) }.to_string_lossy();
    match json_find(val, &k) {
        Some(JsonVal::Float(f)) => *f,
        Some(JsonVal::Int(n)) => *n as f64,
        _ => 0.0,
    }
}

#[no_mangle]
pub extern "C" fn json_get_bool(h: i64, key: i64) -> i8 {
    if h == 0 || key == 0 {
        return 0;
    }
    let val = unsafe { &*(h as *const JsonVal) };
    let k = unsafe { CStr::from_ptr(key as *const c_char) }.to_string_lossy();
    match json_find(val, &k) {
        Some(JsonVal::Bool(true)) => 1,
        _ => 0,
    }
}

#[no_mangle]
pub extern "C" fn json_stringify(h: i64) -> i64 {
    if h == 0 {
        return alloc_tracked_cstring(CString::new("null").unwrap());
    }
    let val = unsafe { &*(h as *const JsonVal) };
    let mut out = String::new();
    json_write(val, &mut out);
    alloc_tracked_cstring(CString::new(out).unwrap_or_else(|_| CString::new("null").unwrap()))
}

#[no_mangle]
pub extern "C" fn json_obj_new() -> i64 {
    Box::into_raw(Box::new(JsonVal::Object(Vec::new()))) as i64
}

fn json_obj_set(h: i64, key: i64, val: JsonVal) {
    if h == 0 || key == 0 {
        return;
    }
    let obj = unsafe { &mut *(h as *mut JsonVal) };
    let k = unsafe { CStr::from_ptr(key as *const c_char) }
        .to_string_lossy()
        .into_owned();
    if let JsonVal::Object(entries) = obj {
        if let Some(existing) = entries.iter_mut().find(|(ek, _)| ek == &k) {
            existing.1 = val;
        } else {
            entries.push((k, val));
        }
    }
}

#[no_mangle]
pub extern "C" fn json_obj_set_str(h: i64, key: i64, val: i64) {
    let s = if val == 0 {
        String::new()
    } else {
        unsafe { CStr::from_ptr(val as *const c_char) }
            .to_string_lossy()
            .into_owned()
    };
    json_obj_set(h, key, JsonVal::Str(s));
}

#[no_mangle]
pub extern "C" fn json_obj_set_int(h: i64, key: i64, val: i64) {
    json_obj_set(h, key, JsonVal::Int(val));
}

#[no_mangle]
pub extern "C" fn json_obj_set_bool(h: i64, key: i64, val: i8) {
    json_obj_set(h, key, JsonVal::Bool(val != 0));
}

#[no_mangle]
pub extern "C" fn json_free(h: i64) {
    if h != 0 {
        unsafe {
            drop(Box::from_raw(h as *mut JsonVal));
        }
    }
}

// ============================================================================
// TCP & HTTP (std::net)
// ============================================================================

#[no_mangle]
pub extern "C" fn net_tcp_listen(addr: i64) -> i64 {
    if addr == 0 {
        set_last_error("net_tcp_listen: null address");
        return 0;
    }
    let a = unsafe { CStr::from_ptr(addr as *const c_char) }.to_string_lossy();
    match std::net::TcpListener::bind(a.as_ref()) {
        Ok(listener) => {
            clear_last_error();
            Box::into_raw(Box::new(listener)) as i64
        }
        Err(e) => {
            set_last_error(format!("net_tcp_listen: {}", e));
            0
        }
    }
}

#[no_mangle]
pub extern "C" fn net_tcp_local_port(listener: i64) -> i64 {
    if listener == 0 {
        return -1;
    }
    let l = unsafe { &*(listener as *const std::net::TcpListener) };
    l.local_addr().map(|a| a.port() as i64).unwrap_or(-1)
}

#[no_mangle]
pub extern "C" fn net_tcp_accept(listener: i64) -> i64 {
    if listener == 0 {
        set_last_error("net_tcp_accept: null listener");
        return 0;
    }
    let l = unsafe { &*(listener as *const std::net::TcpListener) };
    match l.accept() {
        Ok((stream, _)) => {
            clear_last_error();
            Box::into_raw(Box::new(stream)) as i64
        }
        Err(e) => {
            set_last_error(format!("net_tcp_accept: {}", e));
            0
        }
    }
}

#[no_mangle]
pub extern "C" fn net_tcp_connect(addr: i64) -> i64 {
    if addr == 0 {
        set_last_error("net_tcp_connect: null address");
        return 0;
    }
    let a = unsafe { CStr::from_ptr(addr as *const c_char) }.to_string_lossy();
    match std::net::TcpStream::connect(a.as_ref()) {
        Ok(stream) => {
            clear_last_error();
            Box::into_raw(Box::new(stream)) as i64
        }
        Err(e) => {
            set_last_error(format!("net_tcp_connect: {}", e));
            0
        }
    }
}

#[no_mangle]
pub extern "C" fn net_tcp_write(stream: i64, data: i64) -> i64 {
    use std::io::Write;
    if stream == 0 || data == 0 {
        return -1;
    }
    let s = unsafe { &mut *(stream as *mut std::net::TcpStream) };
    let bytes = unsafe { CStr::from_ptr(data as *const c_char) }.to_bytes();
    match s.write(bytes) {
        Ok(n) => {
            let _ = s.flush();
            clear_last_error();
            n as i64
        }
        Err(e) => {
            set_last_error(format!("net_tcp_write: {}", e));
            -1
        }
    }
}

#[no_mangle]
pub extern "C" fn net_tcp_read(stream: i64, max_bytes: i64) -> i64 {
    use std::io::Read;
    if stream == 0 || max_bytes <= 0 {
        return alloc_tracked_cstring(CString::new("").unwrap());
    }
    let s = unsafe { &mut *(stream as *mut std::net::TcpStream) };
    let cap = (max_bytes as usize).min(16 * 1024 * 1024);
    let mut buf = vec![0u8; cap];
    match s.read(&mut buf) {
        Ok(n) => {
            clear_last_error();
            buf.truncate(n);
            let text = String::from_utf8_lossy(&buf);
            alloc_tracked_cstring(
                CString::new(text.as_ref()).unwrap_or_else(|_| CString::new("").unwrap()),
            )
        }
        Err(e) => {
            set_last_error(format!("net_tcp_read: {}", e));
            alloc_tracked_cstring(CString::new("").unwrap())
        }
    }
}

#[no_mangle]
pub extern "C" fn net_tcp_close(stream: i64) {
    if stream != 0 {
        unsafe {
            drop(Box::from_raw(stream as *mut std::net::TcpStream));
        }
    }
}

#[no_mangle]
pub extern "C" fn net_tcp_listener_close(listener: i64) {
    if listener != 0 {
        unsafe {
            drop(Box::from_raw(listener as *mut std::net::TcpListener));
        }
    }
}

#[no_mangle]
pub extern "C" fn http_get(url: i64) -> i64 {
    use std::io::{Read, Write};
    if url == 0 {
        set_last_error("http_get: null url");
        return alloc_tracked_cstring(CString::new("").unwrap());
    }
    let raw = unsafe { CStr::from_ptr(url as *const c_char) }.to_string_lossy();
    let rest = raw.strip_prefix("http://").unwrap_or(raw.as_ref());
    let (host_port, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    let addr = if host_port.contains(':') {
        host_port.to_string()
    } else {
        format!("{}:80", host_port)
    };
    let mut stream = match std::net::TcpStream::connect(&addr) {
        Ok(s) => s,
        Err(e) => {
            set_last_error(format!("http_get connect: {}", e));
            return alloc_tracked_cstring(CString::new("").unwrap());
        }
    };
    let req = format!(
        "GET {} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
        path, host_port
    );
    if let Err(e) = stream.write_all(req.as_bytes()) {
        set_last_error(format!("http_get write: {}", e));
        return alloc_tracked_cstring(CString::new("").unwrap());
    }
    let mut resp = Vec::new();
    if let Err(e) = stream.read_to_end(&mut resp) {
        set_last_error(format!("http_get read: {}", e));
        return alloc_tracked_cstring(CString::new("").unwrap());
    }
    clear_last_error();
    let text = String::from_utf8_lossy(&resp);
    let body = match text.find("\r\n\r\n") {
        Some(idx) => &text[idx + 4..],
        None => text.as_ref(),
    };
    alloc_tracked_cstring(CString::new(body).unwrap_or_else(|_| CString::new("").unwrap()))
}

#[no_mangle]
pub extern "C" fn http_respond(stream: i64, status: i64, content_type: i64, body: i64) -> i64 {
    use std::io::Write;
    if stream == 0 {
        return -1;
    }
    let s = unsafe { &mut *(stream as *mut std::net::TcpStream) };
    let ct = if content_type == 0 {
        "text/plain".to_string()
    } else {
        unsafe { CStr::from_ptr(content_type as *const c_char) }
            .to_string_lossy()
            .into_owned()
    };
    let body_bytes = if body == 0 {
        &b""[..]
    } else {
        unsafe { CStr::from_ptr(body as *const c_char) }.to_bytes()
    };
    let reason = match status {
        200 => "OK",
        201 => "Created",
        400 => "Bad Request",
        404 => "Not Found",
        500 => "Internal Server Error",
        _ => "OK",
    };
    let header = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        status,
        reason,
        ct,
        body_bytes.len()
    );
    if s.write_all(header.as_bytes()).is_err() || s.write_all(body_bytes).is_err() {
        return -1;
    }
    let _ = s.flush();
    (header.len() + body_bytes.len()) as i64
}

// ============================================================================
// Streaming File Handling (Python-like `io` & recursive `fs`)
// ============================================================================

enum MayonFile {
    Reader(std::io::BufReader<std::fs::File>),
    Writer(std::io::BufWriter<std::fs::File>),
    ReadWrite(std::fs::File),
}

#[no_mangle]
pub extern "C" fn io_open(path: i64, mode: i64) -> i64 {
    if path == 0 || mode == 0 {
        set_last_error("io_open: null path or mode");
        return 0;
    }
    let p = unsafe { CStr::from_ptr(path as *const c_char) }.to_string_lossy();
    let m = unsafe { CStr::from_ptr(mode as *const c_char) }.to_string_lossy();
    let mut opts = std::fs::OpenOptions::new();
    match m.as_ref() {
        "r" => {
            opts.read(true);
        }
        "w" => {
            opts.write(true).create(true).truncate(true);
        }
        "a" => {
            opts.write(true).create(true).append(true);
        }
        "r+" => {
            opts.read(true).write(true);
        }
        "w+" => {
            opts.read(true).write(true).create(true).truncate(true);
        }
        "a+" => {
            opts.read(true).write(true).create(true).append(true);
        }
        other => {
            set_last_error(format!("io_open: unsupported mode '{}'", other));
            return 0;
        }
    }
    match opts.open(p.as_ref()) {
        Ok(file) => {
            clear_last_error();
            let wrapped = match m.as_ref() {
                "r" => MayonFile::Reader(std::io::BufReader::with_capacity(64 * 1024, file)),
                "w" | "a" => MayonFile::Writer(std::io::BufWriter::with_capacity(64 * 1024, file)),
                _ => MayonFile::ReadWrite(file),
            };
            Box::into_raw(Box::new(wrapped)) as i64
        }
        Err(e) => {
            set_last_error(format!("io_open: {}", e));
            0
        }
    }
}

#[no_mangle]
pub extern "C" fn io_read(f: i64) -> i64 {
    use std::io::Read;
    if f == 0 {
        set_last_error("io_read: null file handle");
        return alloc_tracked_cstring(CString::new("").unwrap());
    }
    let mf = unsafe { &mut *(f as *mut MayonFile) };
    let mut buf = Vec::new();
    let res = match mf {
        MayonFile::Reader(r) => r.read_to_end(&mut buf),
        MayonFile::ReadWrite(file) => file.read_to_end(&mut buf),
        MayonFile::Writer(_) => {
            set_last_error("io_read: file not opened for reading");
            return alloc_tracked_cstring(CString::new("").unwrap());
        }
    };
    match res {
        Ok(_) => {
            clear_last_error();
            let text = String::from_utf8_lossy(&buf);
            alloc_tracked_cstring(
                CString::new(text.as_ref()).unwrap_or_else(|_| CString::new("").unwrap()),
            )
        }
        Err(e) => {
            set_last_error(format!("io_read: {}", e));
            alloc_tracked_cstring(CString::new("").unwrap())
        }
    }
}

#[no_mangle]
pub extern "C" fn io_read_n(f: i64, n: i64) -> i64 {
    use std::io::Read;
    if f == 0 || n <= 0 {
        return alloc_tracked_cstring(CString::new("").unwrap());
    }
    let mf = unsafe { &mut *(f as *mut MayonFile) };
    let cap = (n as usize).min(64 * 1024 * 1024);
    let mut buf = vec![0u8; cap];
    let res = match mf {
        MayonFile::Reader(r) => r.read(&mut buf),
        MayonFile::ReadWrite(file) => file.read(&mut buf),
        MayonFile::Writer(_) => {
            set_last_error("io_read_n: file not opened for reading");
            return alloc_tracked_cstring(CString::new("").unwrap());
        }
    };
    match res {
        Ok(read_len) => {
            clear_last_error();
            buf.truncate(read_len);
            let text = String::from_utf8_lossy(&buf);
            alloc_tracked_cstring(
                CString::new(text.as_ref()).unwrap_or_else(|_| CString::new("").unwrap()),
            )
        }
        Err(e) => {
            set_last_error(format!("io_read_n: {}", e));
            alloc_tracked_cstring(CString::new("").unwrap())
        }
    }
}

#[no_mangle]
pub extern "C" fn io_readline(f: i64) -> i64 {
    use std::io::{BufRead, Read};
    if f == 0 {
        return alloc_tracked_cstring(CString::new("").unwrap());
    }
    let mf = unsafe { &mut *(f as *mut MayonFile) };
    let mut line = Vec::new();
    match mf {
        MayonFile::Reader(r) => match r.read_until(b'\n', &mut line) {
            Ok(_) => {
                if line.last() == Some(&b'\n') {
                    line.pop();
                }
            }
            Err(e) => {
                set_last_error(format!("io_readline: {}", e));
                return alloc_tracked_cstring(CString::new("").unwrap());
            }
        },
        MayonFile::ReadWrite(file) => {
            let mut byte = [0u8; 1];
            loop {
                match file.read(&mut byte) {
                    Ok(0) => break,
                    Ok(_) => {
                        if byte[0] == b'\n' {
                            break;
                        }
                        line.push(byte[0]);
                    }
                    Err(e) => {
                        set_last_error(format!("io_readline: {}", e));
                        return alloc_tracked_cstring(CString::new("").unwrap());
                    }
                }
            }
        }
        MayonFile::Writer(_) => {
            set_last_error("io_readline: file not opened for reading");
            return alloc_tracked_cstring(CString::new("").unwrap());
        }
    }
    if line.last() == Some(&b'\r') {
        line.pop();
    }
    clear_last_error();
    let text = String::from_utf8_lossy(&line);
    alloc_tracked_cstring(
        CString::new(text.as_ref()).unwrap_or_else(|_| CString::new("").unwrap()),
    )
}

#[no_mangle]
pub extern "C" fn io_readlines(f: i64) -> i64 {
    use std::io::Read;
    let list = __mayon_list_new();
    __mayon_list_set_elem_drop(list, __mayon_str_free as *const () as usize as i64);
    if f == 0 {
        return list;
    }
    let mf = unsafe { &mut *(f as *mut MayonFile) };
    let mut buf = Vec::new();
    let res = match mf {
        MayonFile::Reader(r) => r.read_to_end(&mut buf),
        MayonFile::ReadWrite(file) => file.read_to_end(&mut buf),
        MayonFile::Writer(_) => {
            set_last_error("io_readlines: file not opened for reading");
            return list;
        }
    };
    if let Err(e) = res {
        set_last_error(format!("io_readlines: {}", e));
        return list;
    }
    clear_last_error();
    let text = String::from_utf8_lossy(&buf);
    for l in text.lines() {
        let cs = alloc_tracked_cstring(CString::new(l).unwrap_or_else(|_| CString::new("").unwrap()));
        __mayon_list_push(list, cs);
    }
    list
}

#[no_mangle]
pub extern "C" fn io_write(f: i64, data: i64) -> i64 {
    use std::io::Write;
    if f == 0 || data == 0 {
        return -1;
    }
    let mf = unsafe { &mut *(f as *mut MayonFile) };
    let bytes = unsafe { CStr::from_ptr(data as *const c_char) }.to_bytes();
    match mf {
        MayonFile::Writer(w) => match w.write_all(bytes) {
            Ok(()) => {
                clear_last_error();
                bytes.len() as i64
            }
            Err(e) => {
                set_last_error(format!("io_write: {}", e));
                -1
            }
        },
        MayonFile::ReadWrite(file) => match file.write(bytes) {
            Ok(n) => {
                clear_last_error();
                n as i64
            }
            Err(e) => {
                set_last_error(format!("io_write: {}", e));
                -1
            }
        },
        MayonFile::Reader(_) => {
            set_last_error("io_write: file not opened for writing");
            -1
        }
    }
}

#[no_mangle]
pub extern "C" fn io_flush(f: i64) -> i8 {
    use std::io::Write;
    if f == 0 {
        return 0;
    }
    let mf = unsafe { &mut *(f as *mut MayonFile) };
    let res = match mf {
        MayonFile::Writer(w) => w.flush(),
        MayonFile::ReadWrite(file) => file.flush(),
        MayonFile::Reader(_) => Ok(()),
    };
    match res {
        Ok(()) => {
            clear_last_error();
            1
        }
        Err(e) => {
            set_last_error(format!("io_flush: {}", e));
            0
        }
    }
}

#[no_mangle]
pub extern "C" fn io_seek(f: i64, offset: i64) -> i64 {
    use std::io::{Seek, SeekFrom};
    if f == 0 || offset < 0 {
        return -1;
    }
    let mf = unsafe { &mut *(f as *mut MayonFile) };
    let res = match mf {
        MayonFile::Reader(r) => r.seek(SeekFrom::Start(offset as u64)),
        MayonFile::Writer(w) => w.seek(SeekFrom::Start(offset as u64)),
        MayonFile::ReadWrite(file) => file.seek(SeekFrom::Start(offset as u64)),
    };
    match res {
        Ok(pos) => {
            clear_last_error();
            pos as i64
        }
        Err(e) => {
            set_last_error(format!("io_seek: {}", e));
            -1
        }
    }
}

#[no_mangle]
pub extern "C" fn io_tell(f: i64) -> i64 {
    use std::io::Seek;
    if f == 0 {
        return -1;
    }
    let mf = unsafe { &mut *(f as *mut MayonFile) };
    let res = match mf {
        MayonFile::Reader(r) => r.stream_position(),
        MayonFile::Writer(w) => w.stream_position(),
        MayonFile::ReadWrite(file) => file.stream_position(),
    };
    res.map(|p| p as i64).unwrap_or(-1)
}

#[no_mangle]
pub extern "C" fn io_close(f: i64) {
    if f != 0 {
        unsafe {
            drop(Box::from_raw(f as *mut MayonFile));
        }
    }
}

#[no_mangle]
pub extern "C" fn fs_mkdir_all(path: i64) -> i8 {
    if path == 0 {
        return 0;
    }
    let p = unsafe { CStr::from_ptr(path as *const c_char) }.to_string_lossy();
    match std::fs::create_dir_all(p.as_ref()) {
        Ok(()) => {
            clear_last_error();
            1
        }
        Err(e) => {
            set_last_error(format!("fs_mkdir_all: {}", e));
            0
        }
    }
}

#[no_mangle]
pub extern "C" fn fs_remove_all(path: i64) -> i8 {
    if path == 0 {
        return 0;
    }
    let p = unsafe { CStr::from_ptr(path as *const c_char) }.to_string_lossy();
    let p_ref = std::path::Path::new(p.as_ref());
    let res = if p_ref.is_dir() {
        std::fs::remove_dir_all(p_ref)
    } else {
        std::fs::remove_file(p_ref)
    };
    match res {
        Ok(()) => {
            clear_last_error();
            1
        }
        Err(e) => {
            set_last_error(format!("fs_remove_all: {}", e));
            0
        }
    }
}

#[no_mangle]
pub extern "C" fn fs_read_lines(path: i64) -> i64 {
    let list = __mayon_list_new();
    __mayon_list_set_elem_drop(list, __mayon_str_free as *const () as usize as i64);
    if path == 0 {
        return list;
    }
    let p = unsafe { CStr::from_ptr(path as *const c_char) }.to_string_lossy();
    match std::fs::read_to_string(p.as_ref()) {
        Ok(content) => {
            clear_last_error();
            for line in content.lines() {
                let cs = alloc_tracked_cstring(
                    CString::new(line).unwrap_or_else(|_| CString::new("").unwrap()),
                );
                __mayon_list_push(list, cs);
            }
            list
        }
        Err(e) => {
            set_last_error(format!("fs_read_lines: {}", e));
            list
        }
    }
}

// ============================================================================
// Extended OS, Time & Tempfile Packages (Phase 2)
// ============================================================================

#[no_mangle]
pub extern "C" fn os_argc() -> i64 {
    std::env::args().count() as i64
}

#[no_mangle]
pub extern "C" fn os_argv(idx: i64) -> i64 {
    if idx < 0 {
        return alloc_tracked_cstring(CString::new("").unwrap());
    }
    let val = std::env::args().nth(idx as usize).unwrap_or_default();
    alloc_tracked_cstring(CString::new(val).unwrap_or_else(|_| CString::new("").unwrap()))
}

#[no_mangle]
pub extern "C" fn os_args() -> i64 {
    let list = __mayon_list_new();
    __mayon_list_set_elem_drop(list, __mayon_str_free as *const () as usize as i64);
    for arg in std::env::args() {
        let cs = alloc_tracked_cstring(CString::new(arg).unwrap_or_else(|_| CString::new("").unwrap()));
        __mayon_list_push(list, cs);
    }
    list
}

#[no_mangle]
pub extern "C" fn os_home_dir() -> i64 {
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .unwrap_or_default();
    alloc_tracked_cstring(CString::new(home).unwrap_or_else(|_| CString::new("").unwrap()))
}

#[no_mangle]
pub extern "C" fn path_abs(p: i64) -> i64 {
    if p == 0 {
        return alloc_tracked_cstring(CString::new("").unwrap());
    }
    let s = unsafe { CStr::from_ptr(p as *const c_char) }.to_string_lossy();
    let path = std::path::Path::new(s.as_ref());
    let abs = std::fs::canonicalize(path).unwrap_or_else(|_| {
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir()
                .map(|cwd| cwd.join(path))
                .unwrap_or_else(|_| path.to_path_buf())
        }
    });
    alloc_tracked_cstring(
        CString::new(abs.to_string_lossy().as_ref()).unwrap_or_else(|_| CString::new("").unwrap()),
    )
}

#[no_mangle]
pub extern "C" fn path_is_abs(p: i64) -> i8 {
    if p == 0 {
        return 0;
    }
    let s = unsafe { CStr::from_ptr(p as *const c_char) }.to_string_lossy();
    if std::path::Path::new(s.as_ref()).is_absolute() {
        1
    } else {
        0
    }
}

fn monotonic_origin() -> &'static std::time::Instant {
    static ORIGIN: OnceLock<std::time::Instant> = OnceLock::new();
    ORIGIN.get_or_init(std::time::Instant::now)
}

#[no_mangle]
pub extern "C" fn time_now_sec() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

#[no_mangle]
pub extern "C" fn time_sleep_sec(secs: f64) {
    if secs > 0.0 && secs.is_finite() {
        std::thread::sleep(std::time::Duration::from_secs_f64(secs));
    }
}

#[no_mangle]
pub extern "C" fn time_monotonic_ms() -> i64 {
    monotonic_origin().elapsed().as_millis() as i64
}

#[no_mangle]
pub extern "C" fn time_monotonic_ns() -> i64 {
    monotonic_origin().elapsed().as_nanos() as i64
}

#[no_mangle]
pub extern "C" fn time_perf_counter() -> f64 {
    monotonic_origin().elapsed().as_secs_f64()
}

fn utc_components(ts_sec: i64) -> (i64, u32, u32, u32, u32, u32) {
    let days = ts_sec.div_euclid(86_400);
    let rem = ts_sec.rem_euclid(86_400) as u32;
    let hour = rem / 3_600;
    let min = (rem % 3_600) / 60;
    let sec = rem % 60;

    // Howard Hinnant's civil_from_days
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u32;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if month <= 2 { 1 } else { 0 };
    (year, month, day, hour, min, sec)
}

#[no_mangle]
pub extern "C" fn time_utc_iso() -> i64 {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let (y, m, d, hh, mm, ss) = utc_components(secs);
    let iso = format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z", y, m, d, hh, mm, ss);
    alloc_tracked_cstring(CString::new(iso).unwrap())
}

#[no_mangle]
pub extern "C" fn time_format_utc(ts_sec: i64, fmt: i64) -> i64 {
    let fmt_str = if fmt == 0 {
        "%Y-%m-%dT%H:%M:%SZ".to_string()
    } else {
        unsafe { CStr::from_ptr(fmt as *const c_char) }
            .to_string_lossy()
            .into_owned()
    };
    let (y, m, d, hh, mm, ss) = utc_components(ts_sec);
    let formatted = fmt_str
        .replace("%Y", &format!("{:04}", y))
        .replace("%m", &format!("{:02}", m))
        .replace("%d", &format!("{:02}", d))
        .replace("%H", &format!("{:02}", hh))
        .replace("%M", &format!("{:02}", mm))
        .replace("%S", &format!("{:02}", ss));
    alloc_tracked_cstring(
        CString::new(formatted).unwrap_or_else(|_| CString::new("").unwrap()),
    )
}

fn next_temp_id() -> u64 {
    use std::sync::atomic::AtomicU64;
    static TEMP_COUNTER: AtomicU64 = AtomicU64::new(1);
    TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
}

#[no_mangle]
pub extern "C" fn tempfile_gettempdir() -> i64 {
    let dir = std::env::temp_dir();
    alloc_tracked_cstring(
        CString::new(dir.to_string_lossy().as_ref()).unwrap_or_else(|_| CString::new("").unwrap()),
    )
}

#[no_mangle]
pub extern "C" fn tempfile_mkstemp(prefix: i64, suffix: i64) -> i64 {
    let pre = if prefix == 0 {
        "mayon_".to_string()
    } else {
        unsafe { CStr::from_ptr(prefix as *const c_char) }
            .to_string_lossy()
            .into_owned()
    };
    let suf = if suffix == 0 {
        String::new()
    } else {
        unsafe { CStr::from_ptr(suffix as *const c_char) }
            .to_string_lossy()
            .into_owned()
    };
    let dir = std::env::temp_dir();
    let pid = std::process::id();
    for _ in 0..64 {
        let id = next_temp_id();
        let candidate = dir.join(format!("{}{}_{}{}", pre, pid, id, suf));
        if std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
            .is_ok()
        {
            clear_last_error();
            return alloc_tracked_cstring(
                CString::new(candidate.to_string_lossy().as_ref())
                    .unwrap_or_else(|_| CString::new("").unwrap()),
            );
        }
    }
    set_last_error("tempfile_mkstemp: failed to create unique temp file");
    alloc_tracked_cstring(CString::new("").unwrap())
}

#[no_mangle]
pub extern "C" fn tempfile_mkdtemp(prefix: i64) -> i64 {
    let pre = if prefix == 0 {
        "mayon_dir_".to_string()
    } else {
        unsafe { CStr::from_ptr(prefix as *const c_char) }
            .to_string_lossy()
            .into_owned()
    };
    let dir = std::env::temp_dir();
    let pid = std::process::id();
    for _ in 0..64 {
        let id = next_temp_id();
        let candidate = dir.join(format!("{}{}_{}", pre, pid, id));
        if !candidate.exists() && std::fs::create_dir(&candidate).is_ok() {
            clear_last_error();
            return alloc_tracked_cstring(
                CString::new(candidate.to_string_lossy().as_ref())
                    .unwrap_or_else(|_| CString::new("").unwrap()),
            );
        }
    }
    set_last_error("tempfile_mkdtemp: failed to create unique temp directory");
    alloc_tracked_cstring(CString::new("").unwrap())
}

#[no_mangle]
pub extern "C" fn tempfile_write_temp(prefix: i64, suffix: i64, content: i64) -> i64 {
    let path_ptr = tempfile_mkstemp(prefix, suffix);
    let p = unsafe { CStr::from_ptr(path_ptr as *const c_char) }.to_string_lossy();
    if p.is_empty() {
        return path_ptr;
    }
    let bytes = if content == 0 {
        &b""[..]
    } else {
        unsafe { CStr::from_ptr(content as *const c_char) }.to_bytes()
    };
    if let Err(e) = std::fs::write(p.as_ref(), bytes) {
        set_last_error(format!("tempfile_write_temp: {}", e));
    }
    path_ptr
}

#[no_mangle]
pub extern "C" fn tempfile_cleanup(path: i64) -> i8 {
    fs_remove_all(path)
}

// ============================================================================
// Extended Network Package: TCP Timeouts, UDP, DNS & HTTP POST (Phase 3)
// ============================================================================

#[no_mangle]
pub extern "C" fn net_tcp_set_timeout_ms(stream: i64, ms: i64) -> i8 {
    if stream == 0 {
        return 0;
    }
    let s = unsafe { &*(stream as *const std::net::TcpStream) };
    let dur = if ms <= 0 {
        None
    } else {
        Some(std::time::Duration::from_millis(ms as u64))
    };
    if s.set_read_timeout(dur).is_ok() && s.set_write_timeout(dur).is_ok() {
        clear_last_error();
        1
    } else {
        set_last_error("net_tcp_set_timeout_ms: failed to set socket timeout");
        0
    }
}

#[no_mangle]
pub extern "C" fn net_udp_bind(addr: i64) -> i64 {
    if addr == 0 {
        set_last_error("net_udp_bind: null address");
        return 0;
    }
    let a = unsafe { CStr::from_ptr(addr as *const c_char) }.to_string_lossy();
    match std::net::UdpSocket::bind(a.as_ref()) {
        Ok(sock) => {
            clear_last_error();
            Box::into_raw(Box::new(sock)) as i64
        }
        Err(e) => {
            set_last_error(format!("net_udp_bind: {}", e));
            0
        }
    }
}

#[no_mangle]
pub extern "C" fn net_udp_local_port(sock: i64) -> i64 {
    if sock == 0 {
        return -1;
    }
    let u = unsafe { &*(sock as *const std::net::UdpSocket) };
    u.local_addr().map(|a| a.port() as i64).unwrap_or(-1)
}

#[no_mangle]
pub extern "C" fn net_udp_send_to(sock: i64, addr: i64, data: i64) -> i64 {
    if sock == 0 || addr == 0 || data == 0 {
        return -1;
    }
    let u = unsafe { &*(sock as *const std::net::UdpSocket) };
    let a = unsafe { CStr::from_ptr(addr as *const c_char) }.to_string_lossy();
    let bytes = unsafe { CStr::from_ptr(data as *const c_char) }.to_bytes();
    match u.send_to(bytes, a.as_ref()) {
        Ok(n) => {
            clear_last_error();
            n as i64
        }
        Err(e) => {
            set_last_error(format!("net_udp_send_to: {}", e));
            -1
        }
    }
}

#[no_mangle]
pub extern "C" fn net_udp_recv_from(sock: i64, max_bytes: i64) -> i64 {
    if sock == 0 || max_bytes <= 0 {
        return alloc_tracked_cstring(CString::new("").unwrap());
    }
    let u = unsafe { &*(sock as *const std::net::UdpSocket) };
    let cap = (max_bytes as usize).min(65536);
    let mut buf = vec![0u8; cap];
    match u.recv_from(&mut buf) {
        Ok((n, _)) => {
            clear_last_error();
            buf.truncate(n);
            let text = String::from_utf8_lossy(&buf);
            alloc_tracked_cstring(
                CString::new(text.as_ref()).unwrap_or_else(|_| CString::new("").unwrap()),
            )
        }
        Err(e) => {
            set_last_error(format!("net_udp_recv_from: {}", e));
            alloc_tracked_cstring(CString::new("").unwrap())
        }
    }
}

#[no_mangle]
pub extern "C" fn net_udp_close(sock: i64) {
    if sock != 0 {
        unsafe {
            drop(Box::from_raw(sock as *mut std::net::UdpSocket));
        }
    }
}

#[no_mangle]
pub extern "C" fn net_dns_lookup(host: i64) -> i64 {
    use std::net::ToSocketAddrs;
    if host == 0 {
        set_last_error("net_dns_lookup: null host");
        return alloc_tracked_cstring(CString::new("").unwrap());
    }
    let h = unsafe { CStr::from_ptr(host as *const c_char) }.to_string_lossy();
    let target = if h.contains(':') {
        h.into_owned()
    } else {
        format!("{}:0", h)
    };
    match target.to_socket_addrs() {
        Ok(mut addrs) => {
            if let Some(addr) = addrs.next() {
                clear_last_error();
                let ip = addr.ip().to_string();
                alloc_tracked_cstring(CString::new(ip).unwrap_or_else(|_| CString::new("").unwrap()))
            } else {
                set_last_error("net_dns_lookup: no addresses resolved");
                alloc_tracked_cstring(CString::new("").unwrap())
            }
        }
        Err(e) => {
            set_last_error(format!("net_dns_lookup: {}", e));
            alloc_tracked_cstring(CString::new("").unwrap())
        }
    }
}

#[no_mangle]
pub extern "C" fn http_post(url: i64, content_type: i64, body: i64) -> i64 {
    use std::io::{Read, Write};
    if url == 0 {
        set_last_error("http_post: null url");
        return alloc_tracked_cstring(CString::new("").unwrap());
    }
    let raw = unsafe { CStr::from_ptr(url as *const c_char) }.to_string_lossy();
    let rest = raw.strip_prefix("http://").unwrap_or(raw.as_ref());
    let (host_port, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    let addr = if host_port.contains(':') {
        host_port.to_string()
    } else {
        format!("{}:80", host_port)
    };
    let ct = if content_type == 0 {
        "application/json".to_string()
    } else {
        unsafe { CStr::from_ptr(content_type as *const c_char) }
            .to_string_lossy()
            .into_owned()
    };
    let body_bytes = if body == 0 {
        &b""[..]
    } else {
        unsafe { CStr::from_ptr(body as *const c_char) }.to_bytes()
    };
    let mut stream = match std::net::TcpStream::connect(&addr) {
        Ok(s) => s,
        Err(e) => {
            set_last_error(format!("http_post connect: {}", e));
            return alloc_tracked_cstring(CString::new("").unwrap());
        }
    };
    let mut req_buf = format!(
        "POST {} HTTP/1.1\r\nHost: {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        path,
        host_port,
        ct,
        body_bytes.len()
    )
    .into_bytes();
    req_buf.extend_from_slice(body_bytes);
    if stream.write_all(&req_buf).is_err() {
        set_last_error("http_post: write failed");
        return alloc_tracked_cstring(CString::new("").unwrap());
    }
    let mut resp = Vec::new();
    if let Err(e) = stream.read_to_end(&mut resp) {
        set_last_error(format!("http_post read: {}", e));
        return alloc_tracked_cstring(CString::new("").unwrap());
    }
    clear_last_error();
    let text = String::from_utf8_lossy(&resp);
    let resp_body = match text.find("\r\n\r\n") {
        Some(idx) => &text[idx + 4..],
        None => text.as_ref(),
    };
    alloc_tracked_cstring(CString::new(resp_body).unwrap_or_else(|_| CString::new("").unwrap()))
}

// ============================================================================
// Interactive Source-Level Debugger (`mayon debug` / `breakpoint()`)
// ============================================================================

#[derive(Debug, Clone)]
struct DebugFrame {
    fn_name: String,
    line: i64,
    locals: Vec<(String, i64, i64)>, // (name, type_tag: 0=int,1=float,2=bool,3=str,4=handle, raw_i64)
}

#[derive(Default)]
struct DebugState {
    enabled: bool,
    step_mode: bool,
    breakpoints: HashSet<i64>,
    source_path: String,
    source_lines: Vec<String>,
    frames: Vec<DebugFrame>,
    script: VecDeque<String>,
    output_log: Vec<String>,
}

fn dbg_state() -> &'static Mutex<DebugState> {
    static STATE: OnceLock<Mutex<DebugState>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(DebugState::default()))
}

pub fn dbg_configure(path: &str, source: &str, start_paused: bool) {
    if let Ok(mut st) = dbg_state().lock() {
        st.enabled = true;
        st.step_mode = start_paused;
        st.source_path = path.to_string();
        st.source_lines = source.lines().map(|l| l.to_string()).collect();
        st.frames.clear();
    }
}

pub fn dbg_reset() {
    if let Ok(mut st) = dbg_state().lock() {
        st.enabled = false;
        st.step_mode = false;
        st.breakpoints.clear();
        st.frames.clear();
        st.script.clear();
    }
}

pub fn dbg_set_script(cmds: Vec<String>) {
    if let Ok(mut st) = dbg_state().lock() {
        st.script = cmds.into_iter().collect();
        st.output_log.clear();
    }
}

pub fn dbg_take_output() -> Vec<String> {
    if let Ok(mut st) = dbg_state().lock() {
        std::mem::take(&mut st.output_log)
    } else {
        Vec::new()
    }
}

fn dbg_format_val(type_tag: i64, raw: i64) -> String {
    match type_tag {
        0 => raw.to_string(),
        1 => format!("{}", f64::from_bits(raw as u64)),
        2 => {
            if raw != 0 {
                "true".to_string()
            } else {
                "false".to_string()
            }
        }
        3 => {
            if raw == 0 {
                "\"\"".to_string()
            } else {
                let s = unsafe { CStr::from_ptr(raw as *const c_char) }.to_string_lossy();
                format!("{:?}", s.as_ref())
            }
        }
        _ => format!("<handle 0x{:x}>", raw),
    }
}

fn dbg_emit(st: &mut DebugState, msg: impl Into<String>) {
    let s = msg.into();
    if st.script.is_empty() && st.output_log.is_empty() {
        println!("{}", s);
    } else {
        st.output_log.push(s);
    }
}

fn dbg_pause_loop(line: i64, col: i64) {
    use std::io::{BufRead, Write};
    loop {
        let (prompt_hdr, has_script, next_cmd) = {
            let mut st = dbg_state().lock().unwrap_or_else(|e| e.into_inner());
            let fn_name = st
                .frames
                .last()
                .map(|f| f.fn_name.as_str())
                .unwrap_or("<main>");
            let src_line = st
                .source_lines
                .get((line.saturating_sub(1)) as usize)
                .map(|s| s.as_str())
                .unwrap_or("");
            let hdr = format!(
                "> {}({}:{}) in {}\n  {}",
                st.source_path, line, col, fn_name, src_line
            );
            let scripted = st.script.pop_front();
            let is_scripted = scripted.is_some() || !st.output_log.is_empty();
            (hdr, is_scripted, scripted)
        };

        let cmd_line = if let Some(cmd) = next_cmd {
            cmd
        } else if has_script {
            return;
        } else {
            println!("{}", prompt_hdr);
            print!("(mdb) ");
            let _ = std::io::stdout().flush();
            let mut input = String::new();
            let stdin = std::io::stdin();
            if stdin.lock().read_line(&mut input).unwrap_or(0) == 0 {
                return;
            }
            input.trim().to_string()
        };

        let mut parts = cmd_line.splitn(2, char::is_whitespace);
        let cmd = parts.next().unwrap_or("");
        let arg = parts.next().unwrap_or("").trim();

        let mut st = dbg_state().lock().unwrap_or_else(|e| e.into_inner());
        match cmd {
            "c" | "continue" => {
                st.step_mode = false;
                return;
            }
            "n" | "next" | "s" | "step" | "" => {
                st.step_mode = true;
                return;
            }
            "b" | "break" => {
                if let Ok(bp) = arg.parse::<i64>() {
                    st.breakpoints.insert(bp);
                    dbg_emit(&mut st, format!("Breakpoint set at line {}", bp));
                } else {
                    dbg_emit(&mut st, "Usage: b <line>");
                }
            }
            "d" | "delete" => {
                if let Ok(bp) = arg.parse::<i64>() {
                    st.breakpoints.remove(&bp);
                    dbg_emit(&mut st, format!("Breakpoint removed at line {}", bp));
                } else {
                    dbg_emit(&mut st, "Usage: d <line>");
                }
            }
            "l" | "list" => {
                let start = line.saturating_sub(3).max(1) as usize;
                let end = (line as usize + 3).min(st.source_lines.len());
                let mut listing = String::new();
                for ln in start..=end {
                    let marker = if ln as i64 == line { "->" } else { "  " };
                    listing.push_str(&format!(
                        "{} {:>4} | {}\n",
                        marker,
                        ln,
                        st.source_lines.get(ln - 1).map(|s| s.as_str()).unwrap_or("")
                    ));
                }
                dbg_emit(&mut st, listing.trim_end().to_string());
            }
            "p" | "print" => {
                if arg.is_empty() {
                    dbg_emit(&mut st, "Usage: p <var>");
                } else if let Some(frame) = st.frames.last() {
                    if let Some((_, tag, raw)) = frame.locals.iter().rev().find(|(n, _, _)| n == arg)
                    {
                        let val_str = dbg_format_val(*tag, *raw);
                        dbg_emit(&mut st, format!("{} = {}", arg, val_str));
                    } else {
                        dbg_emit(&mut st, format!("variable '{}' not found in frame", arg));
                    }
                }
            }
            "locals" => {
                if let Some(frame) = st.frames.last() {
                    let mut out = String::new();
                    for (n, tag, raw) in &frame.locals {
                        out.push_str(&format!("{} = {}\n", n, dbg_format_val(*tag, *raw)));
                    }
                    dbg_emit(&mut st, out.trim_end().to_string());
                }
            }
            "bt" | "where" => {
                let bt: Vec<String> = st
                    .frames
                    .iter()
                    .rev()
                    .enumerate()
                    .map(|(i, f)| format!("#{} {} at line {}", i, f.fn_name, f.line))
                    .collect();
                dbg_emit(&mut st, bt.join("\n"));
            }
            "h" | "help" => {
                dbg_emit(
                    &mut st,
                    "Commands: b <line>, d <line>, n/s (step), c (continue), l (list), p <var>, locals, bt, q (quit)",
                );
            }
            "q" | "quit" => {
                st.enabled = false;
                st.step_mode = false;
                if st.script.is_empty() && st.output_log.is_empty() {
                    drop(st);
                    std::process::exit(0);
                }
                return;
            }
            other => {
                dbg_emit(&mut st, format!("unknown command '{}' (type 'h' for help)", other));
            }
        }
    }
}

#[no_mangle]
pub extern "C" fn __mayon_dbg_enter(fn_name: i64, line: i64) {
    let name = if fn_name == 0 {
        "<fn>".to_string()
    } else {
        unsafe { CStr::from_ptr(fn_name as *const c_char) }
            .to_string_lossy()
            .into_owned()
    };
    if let Ok(mut st) = dbg_state().lock() {
        if !st.enabled {
            return;
        }
        st.frames.push(DebugFrame {
            fn_name: name,
            line,
            locals: Vec::new(),
        });
    }
}

#[no_mangle]
pub extern "C" fn __mayon_dbg_exit() {
    if let Ok(mut st) = dbg_state().lock() {
        if st.enabled {
            st.frames.pop();
        }
    }
}

#[no_mangle]
pub extern "C" fn __mayon_dbg_set_local(name: i64, type_tag: i64, val: i64) {
    if name == 0 {
        return;
    }
    let var_name = unsafe { CStr::from_ptr(name as *const c_char) }
        .to_string_lossy()
        .into_owned();
    if let Ok(mut st) = dbg_state().lock() {
        if !st.enabled {
            return;
        }
        if let Some(frame) = st.frames.last_mut() {
            if let Some(existing) = frame.locals.iter_mut().find(|(n, _, _)| n == &var_name) {
                existing.1 = type_tag;
                existing.2 = val;
            } else {
                frame.locals.push((var_name, type_tag, val));
            }
        }
    }
}

#[no_mangle]
pub extern "C" fn __mayon_dbg_step(line: i64, col: i64) {
    let should_pause = if let Ok(mut st) = dbg_state().lock() {
        if !st.enabled {
            false
        } else {
            if let Some(frame) = st.frames.last_mut() {
                frame.line = line;
            }
            st.step_mode || st.breakpoints.contains(&line)
        }
    } else {
        false
    };
    if should_pause {
        dbg_pause_loop(line, col);
    }
}

#[no_mangle]
pub extern "C" fn breakpoint() {
    let cur_line = if let Ok(mut st) = dbg_state().lock() {
        st.enabled = true;
        st.step_mode = true;
        st.frames.last().map(|f| f.line).unwrap_or(1)
    } else {
        1
    };
    dbg_pause_loop(cur_line, 1);
}

#[no_mangle]
pub extern "C" fn mayon_abs(x: i64) -> i64 {
    x.wrapping_abs()
}

#[no_mangle]
pub extern "C" fn mayon_min(a: i64, b: i64) -> i64 {
    a.min(b)
}

#[no_mangle]
pub extern "C" fn mayon_max(a: i64, b: i64) -> i64 {
    a.max(b)
}

#[no_mangle]
pub extern "C" fn mayon_sum_list(list_handle: i64) -> i64 {
    if list_handle == 0 {
        return 0;
    }
    let list = unsafe { &*(list_handle as *const ListObj) };
    list.data.with_read(|v| v.iter().copied().sum())
}

struct RangeIterObj {
    current: i64,
    stop: i64,
    step: i64,
}

fn tracked_range_iters() -> &'static Mutex<HashSet<usize>> {
    static TRACKED: OnceLock<Mutex<HashSet<usize>>> = OnceLock::new();
    TRACKED.get_or_init(|| Mutex::new(HashSet::new()))
}

#[no_mangle]
pub extern "C" fn mayon_iter_range(start: i64, stop: i64, step: i64) -> i64 {
    let s = if step == 0 { 1 } else { step };
    let obj = Box::new(RangeIterObj {
        current: start,
        stop,
        step: s,
    });
    let ptr = Box::into_raw(obj) as usize;
    if let Ok(mut set) = tracked_range_iters().lock() {
        set.insert(ptr);
    }
    ptr as i64
}

#[no_mangle]
pub extern "C" fn mayon_iter_has_next(handle: i64) -> i8 {
    if handle == 0 {
        return 0;
    }
    let it = unsafe { &*(handle as *const RangeIterObj) };
    let has = if it.step > 0 {
        it.current < it.stop
    } else {
        it.current > it.stop
    };
    if has { 1 } else { 0 }
}

#[no_mangle]
pub extern "C" fn mayon_iter_next(handle: i64) -> i64 {
    if handle == 0 {
        return 0;
    }
    let it = unsafe { &mut *(handle as *mut RangeIterObj) };
    let has = if it.step > 0 {
        it.current < it.stop
    } else {
        it.current > it.stop
    };
    if !has {
        return 0;
    }
    let val = it.current;
    it.current = it.current.wrapping_add(it.step);
    val
}

#[no_mangle]
pub extern "C" fn mayon_float_to_int(x: f64) -> i64 {
    x as i64
}

#[no_mangle]
pub extern "C" fn mayon_bool_to_int(x: i8) -> i64 {
    if x != 0 { 1 } else { 0 }
}

#[no_mangle]
pub extern "C" fn mayon_str_to_int(s: i64) -> i64 {
    if s == 0 {
        set_last_error("null string in int()");
        return 0;
    }
    let text = unsafe { CStr::from_ptr(s as *const c_char) }.to_string_lossy();
    match text.trim().parse::<i64>() {
        Ok(v) => {
            clear_last_error();
            v
        }
        Err(e) => {
            set_last_error(format!("int() parse error: {}", e));
            0
        }
    }
}

#[no_mangle]
pub extern "C" fn mayon_int_to_float(x: i64) -> f64 {
    x as f64
}

#[no_mangle]
pub extern "C" fn mayon_bool_to_float(x: i8) -> f64 {
    if x != 0 { 1.0 } else { 0.0 }
}

#[no_mangle]
pub extern "C" fn mayon_str_to_float(s: i64) -> f64 {
    if s == 0 {
        set_last_error("null string in float()");
        return 0.0;
    }
    let text = unsafe { CStr::from_ptr(s as *const c_char) }.to_string_lossy();
    match text.trim().parse::<f64>() {
        Ok(v) => {
            clear_last_error();
            v
        }
        Err(e) => {
            set_last_error(format!("float() parse error: {}", e));
            0.0
        }
    }
}

#[no_mangle]
pub extern "C" fn mayon_int_to_str(x: i64) -> i64 {
    let cstr = CString::new(x.to_string()).unwrap_or_else(|_| CString::new("0").unwrap());
    alloc_tracked_cstring(cstr)
}

#[no_mangle]
pub extern "C" fn mayon_float_to_str(x: f64) -> i64 {
    let cstr = CString::new(x.to_string()).unwrap_or_else(|_| CString::new("0.0").unwrap());
    alloc_tracked_cstring(cstr)
}

#[no_mangle]
pub extern "C" fn mayon_bool_to_str(x: i8) -> i64 {
    let s = if x != 0 { "true" } else { "false" };
    let cstr = CString::new(s).unwrap();
    alloc_tracked_cstring(cstr)
}

#[no_mangle]
pub extern "C" fn mayon_int_to_bool(x: i64) -> i8 {
    if x != 0 { 1 } else { 0 }
}

#[no_mangle]
pub extern "C" fn mayon_float_to_bool(x: f64) -> i8 {
    if x != 0.0 && !x.is_nan() { 1 } else { 0 }
}

#[no_mangle]
pub extern "C" fn mayon_str_to_bool(s: i64) -> i8 {
    if s == 0 {
        return 0;
    }
    let bytes = unsafe { CStr::from_ptr(s as *const c_char) }.to_bytes();
    if !bytes.is_empty() { 1 } else { 0 }
}

// ---------------------------------------------------------------------------
// Tier 1 Production Stdlib: math, re, datetime, logging
// ---------------------------------------------------------------------------

#[no_mangle]
pub extern "C" fn math_sin(x: f64) -> f64 { x.sin() }
#[no_mangle]
pub extern "C" fn math_cos(x: f64) -> f64 { x.cos() }
#[no_mangle]
pub extern "C" fn math_tan(x: f64) -> f64 { x.tan() }
#[no_mangle]
pub extern "C" fn math_sqrt(x: f64) -> f64 { x.sqrt() }
#[no_mangle]
pub extern "C" fn math_pow(base: f64, exp: f64) -> f64 { base.powf(exp) }
#[no_mangle]
pub extern "C" fn math_log(x: f64) -> f64 { x.ln() }
#[no_mangle]
pub extern "C" fn math_log10(x: f64) -> f64 { x.log10() }
#[no_mangle]
pub extern "C" fn math_exp(x: f64) -> f64 { x.exp() }
#[no_mangle]
pub extern "C" fn math_floor(x: f64) -> f64 { x.floor() }
#[no_mangle]
pub extern "C" fn math_ceil(x: f64) -> f64 { x.ceil() }
#[no_mangle]
pub extern "C" fn math_round(x: f64) -> f64 { x.round() }
#[no_mangle]
pub extern "C" fn math_fabs(x: f64) -> f64 { x.abs() }
#[no_mangle]
pub extern "C" fn math_pi() -> f64 { std::f64::consts::PI }
#[no_mangle]
pub extern "C" fn math_e() -> f64 { std::f64::consts::E }

#[no_mangle]
pub extern "C" fn re_is_match(pat: i64, text: i64) -> i8 {
    if pat == 0 || text == 0 {
        return 0;
    }
    let p = unsafe { CStr::from_ptr(pat as *const c_char) }.to_string_lossy();
    let t = unsafe { CStr::from_ptr(text as *const c_char) }.to_string_lossy();
    match regex::Regex::new(p.as_ref()) {
        Ok(re) => {
            clear_last_error();
            if re.is_match(t.as_ref()) { 1 } else { 0 }
        }
        Err(e) => {
            set_last_error(e.to_string());
            0
        }
    }
}

#[no_mangle]
pub extern "C" fn re_find(pat: i64, text: i64) -> i64 {
    if pat == 0 || text == 0 {
        return alloc_tracked_cstring(CString::new("").unwrap());
    }
    let p = unsafe { CStr::from_ptr(pat as *const c_char) }.to_string_lossy();
    let t = unsafe { CStr::from_ptr(text as *const c_char) }.to_string_lossy();
    match regex::Regex::new(p.as_ref()) {
        Ok(re) => {
            clear_last_error();
            let found = re.find(t.as_ref()).map(|m| m.as_str()).unwrap_or("");
            let cstr = CString::new(found).unwrap_or_else(|_| CString::new("").unwrap());
            alloc_tracked_cstring(cstr)
        }
        Err(e) => {
            set_last_error(e.to_string());
            alloc_tracked_cstring(CString::new("").unwrap())
        }
    }
}

#[no_mangle]
pub extern "C" fn re_replace(pat: i64, text: i64, repl: i64) -> i64 {
    if pat == 0 || text == 0 || repl == 0 {
        return alloc_tracked_cstring(CString::new("").unwrap());
    }
    let p = unsafe { CStr::from_ptr(pat as *const c_char) }.to_string_lossy();
    let t = unsafe { CStr::from_ptr(text as *const c_char) }.to_string_lossy();
    let r = unsafe { CStr::from_ptr(repl as *const c_char) }.to_string_lossy();
    match regex::Regex::new(p.as_ref()) {
        Ok(re) => {
            clear_last_error();
            let out = re.replace_all(t.as_ref(), r.as_ref()).into_owned();
            let cstr = CString::new(out).unwrap_or_else(|_| CString::new("").unwrap());
            alloc_tracked_cstring(cstr)
        }
        Err(e) => {
            set_last_error(e.to_string());
            alloc_tracked_cstring(CString::new("").unwrap())
        }
    }
}

#[no_mangle]
pub extern "C" fn re_split(pat: i64, text: i64) -> i64 {
    let list = __mayon_list_new();
    if pat == 0 || text == 0 {
        return list;
    }
    let p = unsafe { CStr::from_ptr(pat as *const c_char) }.to_string_lossy();
    let t = unsafe { CStr::from_ptr(text as *const c_char) }.to_string_lossy();
    match regex::Regex::new(p.as_ref()) {
        Ok(re) => {
            clear_last_error();
            for part in re.split(t.as_ref()) {
                let cstr = CString::new(part).unwrap_or_else(|_| CString::new("").unwrap());
                __mayon_list_push(list, alloc_tracked_cstring(cstr));
            }
        }
        Err(e) => set_last_error(e.to_string()),
    }
    list
}

fn format_unix_utc_iso(secs: i64) -> String {
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let hour = rem / 3600;
    let min = (rem % 3600) / 60;
    let sec = rem % 60;
    // Howard Hinnant civil-from-days algorithm
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z", y, m, d, hour, min, sec)
}

fn current_unix_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[no_mangle]
pub extern "C" fn dt_timestamp() -> i64 {
    current_unix_secs()
}

#[no_mangle]
pub extern "C" fn dt_from_timestamp(ts: i64) -> i64 {
    let s = format_unix_utc_iso(ts);
    alloc_tracked_cstring(CString::new(s).unwrap())
}

#[no_mangle]
pub extern "C" fn dt_now_utc() -> i64 {
    let s = format_unix_utc_iso(current_unix_secs());
    alloc_tracked_cstring(CString::new(s).unwrap())
}

#[no_mangle]
pub extern "C" fn dt_today() -> i64 {
    let iso = format_unix_utc_iso(current_unix_secs());
    let date_only = &iso[..10];
    alloc_tracked_cstring(CString::new(date_only).unwrap())
}

static LOG_LEVEL: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(1); // 0=DEBUG, 1=INFO, 2=WARN, 3=ERROR

#[no_mangle]
pub extern "C" fn log_set_level(level: i64) {
    LOG_LEVEL.store(level, Ordering::Relaxed);
}

fn emit_log(min_level: i64, label: &str, msg_ptr: i64) {
    if LOG_LEVEL.load(Ordering::Relaxed) > min_level {
        return;
    }
    let msg = if msg_ptr == 0 {
        std::borrow::Cow::Borrowed("")
    } else {
        unsafe { CStr::from_ptr(msg_ptr as *const c_char) }.to_string_lossy()
    };
    let ts = format_unix_utc_iso(current_unix_secs());
    println!("[{}] [{}] {}", ts, label, msg);
}

#[no_mangle]
pub extern "C" fn log_debug(msg: i64) { emit_log(0, "DEBUG", msg); }
#[no_mangle]
pub extern "C" fn log_info(msg: i64) { emit_log(1, "INFO", msg); }
#[no_mangle]
pub extern "C" fn log_warn(msg: i64) { emit_log(2, "WARN", msg); }
#[no_mangle]
pub extern "C" fn log_error(msg: i64) { emit_log(3, "ERROR", msg); }

// ---------------------------------------------------------------------------
// Tier 2 Production Stdlib: hashlib, secrets, base64, urllib, csv, zlib
// ---------------------------------------------------------------------------

fn bytes_to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

#[no_mangle]
pub extern "C" fn hash_sha256(data: i64) -> i64 {
    use sha2::Digest;
    let bytes = if data == 0 {
        &b""[..]
    } else {
        unsafe { CStr::from_ptr(data as *const c_char) }.to_bytes()
    };
    let digest = sha2::Sha256::digest(bytes);
    alloc_tracked_cstring(CString::new(bytes_to_hex(&digest)).unwrap())
}

#[no_mangle]
pub extern "C" fn hash_sha512(data: i64) -> i64 {
    use sha2::Digest;
    let bytes = if data == 0 {
        &b""[..]
    } else {
        unsafe { CStr::from_ptr(data as *const c_char) }.to_bytes()
    };
    let digest = sha2::Sha512::digest(bytes);
    alloc_tracked_cstring(CString::new(bytes_to_hex(&digest)).unwrap())
}

#[no_mangle]
pub extern "C" fn hash_hmac_sha256(key: i64, msg: i64) -> i64 {
    use hmac::Mac;
    let k = if key == 0 {
        &b""[..]
    } else {
        unsafe { CStr::from_ptr(key as *const c_char) }.to_bytes()
    };
    let m = if msg == 0 {
        &b""[..]
    } else {
        unsafe { CStr::from_ptr(msg as *const c_char) }.to_bytes()
    };
    let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(k).expect("HMAC accepts any key size");
    mac.update(m);
    let result = mac.finalize().into_bytes();
    alloc_tracked_cstring(CString::new(bytes_to_hex(&result)).unwrap())
}

#[no_mangle]
pub extern "C" fn secrets_token_hex(nbytes: i64) -> i64 {
    let n = nbytes.clamp(1, 4096) as usize;
    let mut buf = vec![0u8; n];
    if let Err(e) = getrandom::getrandom(&mut buf) {
        set_last_error(e.to_string());
        return alloc_tracked_cstring(CString::new("").unwrap());
    }
    clear_last_error();
    alloc_tracked_cstring(CString::new(bytes_to_hex(&buf)).unwrap())
}

#[no_mangle]
pub extern "C" fn secrets_randbelow(n: i64) -> i64 {
    if n <= 1 {
        return 0;
    }
    let mut buf = [0u8; 8];
    if let Err(e) = getrandom::getrandom(&mut buf) {
        set_last_error(e.to_string());
        return 0;
    }
    clear_last_error();
    (u64::from_le_bytes(buf) % (n as u64)) as i64
}

#[no_mangle]
pub extern "C" fn b64_encode(data: i64) -> i64 {
    use base64::Engine;
    let bytes = if data == 0 {
        &b""[..]
    } else {
        unsafe { CStr::from_ptr(data as *const c_char) }.to_bytes()
    };
    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    alloc_tracked_cstring(CString::new(encoded).unwrap())
}

#[no_mangle]
pub extern "C" fn b64_decode(b64: i64) -> i64 {
    use base64::Engine;
    if b64 == 0 {
        return alloc_tracked_cstring(CString::new("").unwrap());
    }
    let s = unsafe { CStr::from_ptr(b64 as *const c_char) }.to_string_lossy();
    match base64::engine::general_purpose::STANDARD.decode(s.trim().as_bytes()) {
        Ok(bytes) => {
            clear_last_error();
            let text = String::from_utf8_lossy(&bytes).into_owned();
            alloc_tracked_cstring(CString::new(text).unwrap_or_else(|_| CString::new("").unwrap()))
        }
        Err(e) => {
            set_last_error(e.to_string());
            alloc_tracked_cstring(CString::new("").unwrap())
        }
    }
}

#[no_mangle]
pub extern "C" fn b64_urlsafe_encode(data: i64) -> i64 {
    use base64::Engine;
    let bytes = if data == 0 {
        &b""[..]
    } else {
        unsafe { CStr::from_ptr(data as *const c_char) }.to_bytes()
    };
    let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
    alloc_tracked_cstring(CString::new(encoded).unwrap())
}

#[no_mangle]
pub extern "C" fn b64_urlsafe_decode(b64: i64) -> i64 {
    use base64::Engine;
    if b64 == 0 {
        return alloc_tracked_cstring(CString::new("").unwrap());
    }
    let s = unsafe { CStr::from_ptr(b64 as *const c_char) }.to_string_lossy();
    match base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(s.trim().as_bytes()) {
        Ok(bytes) => {
            clear_last_error();
            let text = String::from_utf8_lossy(&bytes).into_owned();
            alloc_tracked_cstring(CString::new(text).unwrap_or_else(|_| CString::new("").unwrap()))
        }
        Err(e) => {
            set_last_error(e.to_string());
            alloc_tracked_cstring(CString::new("").unwrap())
        }
    }
}

#[no_mangle]
pub extern "C" fn url_quote(s: i64) -> i64 {
    if s == 0 {
        return alloc_tracked_cstring(CString::new("").unwrap());
    }
    let bytes = unsafe { CStr::from_ptr(s as *const c_char) }.to_bytes();
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(bytes.len());
    for &b in bytes {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0f) as usize] as char);
        }
    }
    alloc_tracked_cstring(CString::new(out).unwrap())
}

#[no_mangle]
pub extern "C" fn url_unquote(s: i64) -> i64 {
    if s == 0 {
        return alloc_tracked_cstring(CString::new("").unwrap());
    }
    let bytes = unsafe { CStr::from_ptr(s as *const c_char) }.to_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            ) {
                out.push(((hi << 4) | lo) as u8);
                i += 3;
                continue;
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    let text = String::from_utf8_lossy(&out).into_owned();
    alloc_tracked_cstring(CString::new(text).unwrap_or_else(|_| CString::new("").unwrap()))
}

#[no_mangle]
pub extern "C" fn csv_parse_row(line: i64) -> i64 {
    let list = __mayon_list_new();
    if line == 0 {
        return list;
    }
    let text = unsafe { CStr::from_ptr(line as *const c_char) }.to_string_lossy();
    let mut fields = Vec::new();
    let mut cur = String::new();
    let mut chars = text.chars().peekable();
    let mut in_quotes = false;
    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    cur.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                cur.push(c);
            }
        } else if c == '"' {
            in_quotes = true;
        } else if c == ',' {
            fields.push(std::mem::take(&mut cur));
        } else if c != '\r' && c != '\n' {
            cur.push(c);
        }
    }
    fields.push(cur);
    for f in fields {
        let cstr = CString::new(f).unwrap_or_else(|_| CString::new("").unwrap());
        __mayon_list_push(list, alloc_tracked_cstring(cstr));
    }
    list
}

#[no_mangle]
pub extern "C" fn csv_format_row(list_handle: i64) -> i64 {
    if list_handle == 0 {
        return alloc_tracked_cstring(CString::new("").unwrap());
    }
    let list = unsafe { &*(list_handle as *const ListObj) };
    let formatted = list.data.with_read(|items| {
        let mut out = Vec::with_capacity(items.len());
        for &ptr in items.iter() {
            let s = if ptr == 0 {
                String::new()
            } else {
                unsafe { CStr::from_ptr(ptr as *const c_char) }
                    .to_string_lossy()
                    .into_owned()
            };
            if s.contains(',') || s.contains('"') || s.contains('\n') {
                out.push(format!("\"{}\"", s.replace('"', "\"\"")));
            } else {
                out.push(s);
            }
        }
        out.join(",")
    });
    alloc_tracked_cstring(CString::new(formatted).unwrap_or_else(|_| CString::new("").unwrap()))
}

#[no_mangle]
pub extern "C" fn zlib_compress_b64(data: i64) -> i64 {
    use base64::Engine;
    use std::io::Write;
    let bytes = if data == 0 {
        &b""[..]
    } else {
        unsafe { CStr::from_ptr(data as *const c_char) }.to_bytes()
    };
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    if encoder.write_all(bytes).is_err() {
        set_last_error("zlib compression failed");
        return alloc_tracked_cstring(CString::new("").unwrap());
    }
    match encoder.finish() {
        Ok(compressed) => {
            clear_last_error();
            let b64 = base64::engine::general_purpose::STANDARD.encode(&compressed);
            alloc_tracked_cstring(CString::new(b64).unwrap())
        }
        Err(e) => {
            set_last_error(e.to_string());
            alloc_tracked_cstring(CString::new("").unwrap())
        }
    }
}

#[no_mangle]
pub extern "C" fn zlib_decompress_b64(b64: i64) -> i64 {
    use base64::Engine;
    use std::io::Write;
    if b64 == 0 {
        return alloc_tracked_cstring(CString::new("").unwrap());
    }
    let s = unsafe { CStr::from_ptr(b64 as *const c_char) }.to_string_lossy();
    let compressed = match base64::engine::general_purpose::STANDARD.decode(s.trim().as_bytes()) {
        Ok(b) => b,
        Err(e) => {
            set_last_error(e.to_string());
            return alloc_tracked_cstring(CString::new("").unwrap());
        }
    };
    let mut decoder = flate2::write::ZlibDecoder::new(Vec::new());
    if decoder.write_all(&compressed).is_err() {
        set_last_error("zlib decompression failed");
        return alloc_tracked_cstring(CString::new("").unwrap());
    }
    match decoder.finish() {
        Ok(plain) => {
            clear_last_error();
            let text = String::from_utf8_lossy(&plain).into_owned();
            alloc_tracked_cstring(CString::new(text).unwrap_or_else(|_| CString::new("").unwrap()))
        }
        Err(e) => {
            set_last_error(e.to_string());
            alloc_tracked_cstring(CString::new("").unwrap())
        }
    }
}

// ---------------------------------------------------------------------------
// Tier 3 Production Stdlib: uuid, subprocess, unittest, sqlite3
// ---------------------------------------------------------------------------

fn format_uuid_bytes(b: &[u8; 16]) -> String {
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    )
}

#[no_mangle]
pub extern "C" fn uuid_v4() -> i64 {
    let mut b = [0u8; 16];
    if let Err(e) = getrandom::getrandom(&mut b) {
        set_last_error(e.to_string());
        return alloc_tracked_cstring(CString::new("").unwrap());
    }
    b[6] = (b[6] & 0x0f) | 0x40; // version 4
    b[8] = (b[8] & 0x3f) | 0x80; // variant 10xx
    clear_last_error();
    alloc_tracked_cstring(CString::new(format_uuid_bytes(&b)).unwrap())
}

#[no_mangle]
pub extern "C" fn uuid_v7() -> i64 {
    let mut b = [0u8; 16];
    if let Err(e) = getrandom::getrandom(&mut b) {
        set_last_error(e.to_string());
        return alloc_tracked_cstring(CString::new("").unwrap());
    }
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let ts_bytes = ms.to_be_bytes(); // 8 bytes; low 6 bytes are 48-bit ms timestamp
    b[0..6].copy_from_slice(&ts_bytes[2..8]);
    b[6] = (b[6] & 0x0f) | 0x70; // version 7
    b[8] = (b[8] & 0x3f) | 0x80; // variant 10xx
    clear_last_error();
    alloc_tracked_cstring(CString::new(format_uuid_bytes(&b)).unwrap())
}

fn run_shell_command(cmd: &str) -> std::io::Result<std::process::Output> {
    if cfg!(windows) {
        std::process::Command::new("cmd").args(["/C", cmd]).output()
    } else {
        std::process::Command::new("sh").args(["-c", cmd]).output()
    }
}

#[no_mangle]
pub extern "C" fn subproc_run_stdout(cmd: i64) -> i64 {
    if cmd == 0 {
        set_last_error("null command in subproc_run_stdout");
        return alloc_tracked_cstring(CString::new("").unwrap());
    }
    let c = unsafe { CStr::from_ptr(cmd as *const c_char) }.to_string_lossy();
    match run_shell_command(c.as_ref()) {
        Ok(out) => {
            clear_last_error();
            let s = String::from_utf8_lossy(&out.stdout).trim_end().to_string();
            alloc_tracked_cstring(CString::new(s).unwrap_or_else(|_| CString::new("").unwrap()))
        }
        Err(e) => {
            set_last_error(e.to_string());
            alloc_tracked_cstring(CString::new("").unwrap())
        }
    }
}

#[no_mangle]
pub extern "C" fn subproc_run_status(cmd: i64) -> i64 {
    if cmd == 0 {
        set_last_error("null command in subproc_run_status");
        return -1;
    }
    let c = unsafe { CStr::from_ptr(cmd as *const c_char) }.to_string_lossy();
    match run_shell_command(c.as_ref()) {
        Ok(out) => {
            clear_last_error();
            out.status.code().unwrap_or(-1) as i64
        }
        Err(e) => {
            set_last_error(e.to_string());
            -1
        }
    }
}

static TEST_PASSED: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
static TEST_FAILED: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

#[no_mangle]
pub extern "C" fn test_assert_true(cond: i8, msg: i64) {
    if cond != 0 {
        TEST_PASSED.fetch_add(1, Ordering::Relaxed);
    } else {
        TEST_FAILED.fetch_add(1, Ordering::Relaxed);
        let m = if msg == 0 {
            std::borrow::Cow::Borrowed("assertion failed")
        } else {
            unsafe { CStr::from_ptr(msg as *const c_char) }.to_string_lossy()
        };
        eprintln!("FAIL: {}", m);
    }
}

#[no_mangle]
pub extern "C" fn test_assert_eq_int(actual: i64, expected: i64, msg: i64) {
    if actual == expected {
        TEST_PASSED.fetch_add(1, Ordering::Relaxed);
    } else {
        TEST_FAILED.fetch_add(1, Ordering::Relaxed);
        let m = if msg == 0 {
            std::borrow::Cow::Borrowed("int mismatch")
        } else {
            unsafe { CStr::from_ptr(msg as *const c_char) }.to_string_lossy()
        };
        eprintln!("FAIL: {} (expected {}, got {})", m, expected, actual);
    }
}

#[no_mangle]
pub extern "C" fn test_assert_eq_str(actual: i64, expected: i64, msg: i64) {
    let a = if actual == 0 {
        ""
    } else {
        unsafe { CStr::from_ptr(actual as *const c_char) }
            .to_str()
            .unwrap_or("")
    };
    let e = if expected == 0 {
        ""
    } else {
        unsafe { CStr::from_ptr(expected as *const c_char) }
            .to_str()
            .unwrap_or("")
    };
    if a == e {
        TEST_PASSED.fetch_add(1, Ordering::Relaxed);
    } else {
        TEST_FAILED.fetch_add(1, Ordering::Relaxed);
        let m = if msg == 0 {
            std::borrow::Cow::Borrowed("str mismatch")
        } else {
            unsafe { CStr::from_ptr(msg as *const c_char) }.to_string_lossy()
        };
        eprintln!("FAIL: {} (expected {:?}, got {:?})", m, e, a);
    }
}

#[no_mangle]
pub extern "C" fn test_summary() -> i64 {
    let passed = TEST_PASSED.swap(0, Ordering::Relaxed);
    let failed = TEST_FAILED.swap(0, Ordering::Relaxed);
    println!("unittest: {} passed, {} failed", passed, failed);
    failed
}

#[no_mangle]
pub extern "C" fn sqlite_open(path: i64) -> i64 {
    if path == 0 {
        set_last_error("null path in sqlite_open");
        return 0;
    }
    let p = unsafe { CStr::from_ptr(path as *const c_char) }.to_string_lossy();
    let res = if p.as_ref() == ":memory:" {
        rusqlite::Connection::open_in_memory()
    } else {
        rusqlite::Connection::open(p.as_ref())
    };
    match res {
        Ok(conn) => {
            clear_last_error();
            Box::into_raw(Box::new(Mutex::new(conn))) as i64
        }
        Err(e) => {
            set_last_error(e.to_string());
            0
        }
    }
}

#[no_mangle]
pub extern "C" fn sqlite_execute(db: i64, sql: i64) -> i8 {
    if db == 0 || sql == 0 {
        set_last_error("null handle or sql in sqlite_execute");
        return 0;
    }
    let conn = unsafe { &*(db as *const Mutex<rusqlite::Connection>) };
    let s = unsafe { CStr::from_ptr(sql as *const c_char) }.to_string_lossy();
    let guard = conn.lock().unwrap_or_else(|e| e.into_inner());
    match guard.execute_batch(s.as_ref()) {
        Ok(()) => {
            clear_last_error();
            1
        }
        Err(e) => {
            set_last_error(e.to_string());
            0
        }
    }
}

#[no_mangle]
pub extern "C" fn sqlite_query_int(db: i64, sql: i64) -> i64 {
    if db == 0 || sql == 0 {
        set_last_error("null handle or sql in sqlite_query_int");
        return 0;
    }
    let conn = unsafe { &*(db as *const Mutex<rusqlite::Connection>) };
    let s = unsafe { CStr::from_ptr(sql as *const c_char) }.to_string_lossy();
    let guard = conn.lock().unwrap_or_else(|e| e.into_inner());
    match guard.query_row(s.as_ref(), [], |row| row.get::<_, i64>(0)) {
        Ok(v) => {
            clear_last_error();
            v
        }
        Err(e) => {
            set_last_error(e.to_string());
            0
        }
    }
}

#[no_mangle]
pub extern "C" fn sqlite_query_str(db: i64, sql: i64) -> i64 {
    if db == 0 || sql == 0 {
        set_last_error("null handle or sql in sqlite_query_str");
        return alloc_tracked_cstring(CString::new("").unwrap());
    }
    let conn = unsafe { &*(db as *const Mutex<rusqlite::Connection>) };
    let s = unsafe { CStr::from_ptr(sql as *const c_char) }.to_string_lossy();
    let guard = conn.lock().unwrap_or_else(|e| e.into_inner());
    match guard.query_row(s.as_ref(), [], |row| row.get::<_, String>(0)) {
        Ok(v) => {
            clear_last_error();
            alloc_tracked_cstring(CString::new(v).unwrap_or_else(|_| CString::new("").unwrap()))
        }
        Err(e) => {
            set_last_error(e.to_string());
            alloc_tracked_cstring(CString::new("").unwrap())
        }
    }
}

#[no_mangle]
pub extern "C" fn sqlite_close(db: i64) {
    if db != 0 {
        unsafe {
            drop(Box::from_raw(db as *mut Mutex<rusqlite::Connection>));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicI64;

    static DROP_COUNT: AtomicI64 = AtomicI64::new(0);
    static RT_TEST_LOCK: Mutex<()> = Mutex::new(());

    extern "C" fn count_and_free_list(handle: i64) {
        DROP_COUNT.fetch_add(1, Ordering::SeqCst);
        __mayon_list_free(handle);
    }

    #[test]
    fn test_list_ops_and_refcount() {
        let list = __mayon_list_new();
        assert_ne!(list, 0);
        assert_eq!(__mayon_list_len(list), 0);

        __mayon_list_push(list, 10);
        __mayon_list_push(list, 20);
        assert_eq!(__mayon_list_len(list), 2);
        assert_eq!(__mayon_list_get(list, 0), 10);
        assert_eq!(__mayon_list_get_unchecked(list, 1), 20);

        __mayon_list_set(list, 1, 99);
        assert_eq!(__mayon_list_get(list, 1), 99);

        __mayon_list_retain(list);
        __mayon_list_free(list);
        assert_eq!(__mayon_list_len(list), 2);
        __mayon_list_free(list);

        assert_eq!(__mayon_list_len(0), 0);
        __mayon_list_retain(0);
        __mayon_list_free(0);
    }

    #[test]
    fn test_struct_ops_and_refcount() {
        let st = __mayon_struct_new(2);
        assert_ne!(st, 0);
        __mayon_struct_set(st, 0, 42);
        __mayon_struct_set(st, 1, -7);
        assert_eq!(__mayon_struct_get(st, 0), 42);
        assert_eq!(__mayon_struct_get(st, 1), -7);

        __mayon_struct_retain(st);
        __mayon_struct_free(st);
        assert_eq!(__mayon_struct_get(st, 0), 42);
        __mayon_struct_free(st);

        __mayon_struct_retain(0);
        __mayon_struct_free(0);
    }

    #[test]
    fn test_dict_ops_and_refcount() {
        let dict = dict_new();
        assert_ne!(dict, 0);
        assert_eq!(__mayon_dict_len(dict), 0);

        let key = CString::new("alpha").unwrap();
        let key_ptr = key.as_ptr() as i64;
        assert_eq!(__mayon_dict_has(dict, key_ptr), 0);
        __mayon_dict_set(dict, key_ptr, 123);
        assert_eq!(__mayon_dict_has(dict, key_ptr), 1);
        assert_eq!(__mayon_dict_get(dict, key_ptr), 123);
        assert_eq!(__mayon_dict_len(dict), 1);

        __mayon_dict_retain(dict);
        __mayon_dict_free(dict);
        assert_eq!(__mayon_dict_get(dict, key_ptr), 123);
        __mayon_dict_free(dict);

        assert_eq!(__mayon_dict_len(0), 0);
        assert_eq!(__mayon_dict_has(0, key_ptr), 0);
        assert_eq!(__mayon_dict_has(dict, 0), 0);
    }

    #[test]
    fn test_nested_container_drops() {
        DROP_COUNT.store(0, Ordering::SeqCst);
        let drop_ptr = count_and_free_list as *const () as usize as i64;

        // 1. List[List[int]]
        let outer = __mayon_list_new();
        __mayon_list_set_elem_drop(outer, drop_ptr);
        let inner1 = __mayon_list_new();
        let inner2 = __mayon_list_new();
        __mayon_list_push(outer, inner1);
        __mayon_list_push(outer, inner2);
        __mayon_list_free(outer);
        assert_eq!(DROP_COUNT.load(Ordering::SeqCst), 2);

        // 2. Struct containing a List
        let st = __mayon_struct_new(2);
        __mayon_struct_set_field_drop(st, 1, drop_ptr);
        let field_list = __mayon_list_new();
        __mayon_struct_set(st, 0, 123);
        __mayon_struct_set(st, 1, field_list);
        __mayon_struct_free(st);
        assert_eq!(DROP_COUNT.load(Ordering::SeqCst), 3);

        // 3. Dict[str, List]
        let dict = dict_new();
        __mayon_dict_set_val_drop(dict, drop_ptr);
        let k = CString::new("items").unwrap();
        let val_list = __mayon_list_new();
        __mayon_dict_set(dict, k.as_ptr() as i64, val_list);
        __mayon_dict_free(dict);
        assert_eq!(DROP_COUNT.load(Ordering::SeqCst), 4);
    }

    #[test]
    fn test_last_error_and_clear_error() {
        clear_error();
        let empty = last_error();
        assert_eq!(__mayon_str_len(empty), 0);
        __mayon_str_free(empty);

        let dict = dict_new();
        let missing = CString::new("missing_key").unwrap();
        assert_eq!(__mayon_dict_get(dict, missing.as_ptr() as i64), 0);
        let err1 = last_error();
        assert!(__mayon_str_len(err1) > 0);
        __mayon_str_free(err1);
        __mayon_dict_free(dict);

        clear_error();
        let err2 = last_error();
        assert_eq!(__mayon_str_len(err2), 0);
        __mayon_str_free(err2);

        let missing_env = CString::new("MAYON_NONEXISTENT_TEST_VAR_999").unwrap();
        let env_val = env_get(missing_env.as_ptr() as i64);
        assert_eq!(__mayon_str_len(env_val), 0);
        __mayon_str_free(env_val);
        let err3 = last_error();
        assert!(__mayon_str_len(err3) > 0);
        __mayon_str_free(err3);
        clear_error();
    }

    #[test]
    fn test_string_ops_tracking_and_free() {
        let a = CString::new("hello ").unwrap();
        let b = CString::new("mayon").unwrap();
        let expected = CString::new("hello mayon").unwrap();

        let concat = __mayon_str_concat(a.as_ptr() as i64, b.as_ptr() as i64);
        assert_eq!(__mayon_str_len(concat), 11);
        assert_eq!(__mayon_str_eq(concat, expected.as_ptr() as i64), 1);
        assert_eq!(__mayon_str_eq(concat, a.as_ptr() as i64), 0);

        __mayon_str_free(concat);
        __mayon_str_free(concat);
        __mayon_str_free(a.as_ptr() as i64);
        __mayon_str_free(0);

        assert_eq!(__mayon_str_len(0), 0);
        assert_eq!(__mayon_str_eq(0, 0), 1);
        assert_eq!(__mayon_str_eq(0, a.as_ptr() as i64), 0);
    }

    #[test]
    fn test_time_now_ms() {
        assert!(time_now_ms() > 0);
    }

    #[test]
    fn test_os_fs_env_path_proc() {
        let _g = RT_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let base = std::env::temp_dir().join("mayon_rt_os_pkg_test");
        let _ = std::fs::remove_dir_all(&base);
        let c_base = CString::new(base.to_str().unwrap()).unwrap();
        assert_eq!(fs_mkdir(c_base.as_ptr() as i64), 1);
        assert_eq!(fs_is_dir(c_base.as_ptr() as i64), 1);
        assert_eq!(fs_is_file(c_base.as_ptr() as i64), 0);

        let file1 = base.join("a.txt");
        let file2 = base.join("b.txt");
        let file3 = base.join("c.txt");
        let c_f1 = CString::new(file1.to_str().unwrap()).unwrap();
        let c_f2 = CString::new(file2.to_str().unwrap()).unwrap();
        let c_f3 = CString::new(file3.to_str().unwrap()).unwrap();
        let c_hello = CString::new("hello").unwrap();
        let c_world = CString::new(" world").unwrap();

        assert_eq!(fs_write(c_f1.as_ptr() as i64, c_hello.as_ptr() as i64), 1);
        assert_eq!(fs_append(c_f1.as_ptr() as i64, c_world.as_ptr() as i64), 1);
        assert_eq!(fs_is_file(c_f1.as_ptr() as i64), 1);
        assert_eq!(fs_size(c_f1.as_ptr() as i64), 11);

        assert_eq!(fs_copy(c_f1.as_ptr() as i64, c_f2.as_ptr() as i64), 1);
        assert_eq!(fs_rename(c_f2.as_ptr() as i64, c_f3.as_ptr() as i64), 1);
        assert_eq!(fs_exists(c_f3.as_ptr() as i64), 1);

        let list = fs_list_dir(c_base.as_ptr() as i64);
        assert_eq!(__mayon_list_len(list), 2);
        __mayon_list_free(list);

        assert_eq!(fs_rmdir(c_base.as_ptr() as i64), 1);
        assert_eq!(fs_exists(c_base.as_ptr() as i64), 0);

        let k = CString::new("MAYON_TEST_OS_ENV").unwrap();
        let v = CString::new("42").unwrap();
        assert_eq!(env_set(k.as_ptr() as i64, v.as_ptr() as i64), 1);
        assert_eq!(env_has(k.as_ptr() as i64), 1);
        assert_eq!(env_remove(k.as_ptr() as i64), 1);
        assert_eq!(env_has(k.as_ptr() as i64), 0);

        let cwd = os_cwd();
        assert!(__mayon_str_len(cwd) > 0);
        let name = os_name();
        assert!(__mayon_str_len(name) > 0);
        let arch = os_arch();
        assert!(__mayon_str_len(arch) > 0);
        assert!(os_pid() > 0);

        let pa = CString::new("dir").unwrap();
        let pb = CString::new("file.myn").unwrap();
        let joined = path_join(pa.as_ptr() as i64, pb.as_ptr() as i64);
        let bn = path_basename(joined);
        let dn = path_dirname(joined);
        let ext = path_ext(joined);
        let exp_bn = CString::new("file.myn").unwrap();
        let exp_dn = CString::new("dir").unwrap();
        let exp_ext = CString::new("myn").unwrap();
        assert_eq!(__mayon_str_eq(bn, exp_bn.as_ptr() as i64), 1);
        assert_eq!(__mayon_str_eq(dn, exp_dn.as_ptr() as i64), 1);
        assert_eq!(__mayon_str_eq(ext, exp_ext.as_ptr() as i64), 1);

        time_sleep_ms(1);
        let cmd = CString::new("echo mayon_proc_ok").unwrap();
        assert_eq!(proc_run(cmd.as_ptr() as i64), 0);
        let out = proc_output(cmd.as_ptr() as i64);
        assert!(__mayon_str_len(out) > 0);
        __mayon_rt_cleanup();
    }

    extern "C" fn thread_worker_double(x: i64) -> i64 {
        x * 2
    }

    extern "C" fn thread_worker_atomic_inc(atom: i64) -> i64 {
        for _ in 0..1000 {
            atomic_add(atom, 1);
        }
        thread_id()
    }

    #[test]
    fn test_threads_atomics_mutex_channel() {
        assert!(cpu_count() >= 1);
        assert!(thread_id() >= 1);

        let f_ptr = thread_worker_double as *const () as usize as i64;
        let t1 = thread_spawn(f_ptr, 21);
        assert_ne!(t1, 0);
        assert_eq!(thread_join(t1), 42);

        let atom = atomic_new(0);
        let f_inc = thread_worker_atomic_inc as *const () as usize as i64;
        let mut handles = Vec::new();
        for _ in 0..4 {
            handles.push(thread_spawn(f_inc, atom));
        }
        for h in handles {
            let tid = thread_join(h);
            assert!(tid >= 1);
        }
        assert_eq!(atomic_load(atom), 4000);
        assert_eq!(atomic_cas(atom, 4000, 99), 1);
        assert_eq!(atomic_cas(atom, 4000, 123), 0);
        assert_eq!(atomic_load(atom), 99);
        atomic_store(atom, 7);
        assert_eq!(atomic_load(atom), 7);
        atomic_free(atom);

        let m = mutex_new();
        mutex_lock(m);
        mutex_unlock(m);
        mutex_free(m);

        let ch = chan_new();
        assert_eq!(chan_send(ch, 10), 1);
        assert_eq!(chan_send(ch, 20), 1);
        assert_eq!(chan_len(ch), 2);
        assert_eq!(chan_recv(ch), 10);
        assert_eq!(chan_try_recv(ch), 20);
        chan_close(ch);
        assert_eq!(chan_send(ch, 30), 0);
        chan_free(ch);
    }

    #[test]
    fn test_multiprocessing_spawn_and_wait() {
        let cmd = CString::new("echo mayon_mp_test").unwrap();
        let h = proc_spawn(cmd.as_ptr() as i64);
        assert_ne!(h, 0);
        assert!(proc_pid(h) > 0);
        let code = proc_wait(h);
        assert_eq!(code, 0);
    }

    #[test]
    fn test_tracked_string_refcounting_and_zero_leak() {
        let _g = RT_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        __mayon_rt_cleanup();
        assert_eq!(__mayon_rt_tracked_string_count(), 0);

        let a = CString::new("hello ").unwrap();
        let b = CString::new("world").unwrap();
        let s = __mayon_str_concat(a.as_ptr() as i64, b.as_ptr() as i64);
        assert_eq!(__mayon_rt_tracked_string_count(), 1);

        __mayon_str_retain(s);
        assert_eq!(__mayon_rt_tracked_string_count(), 1);

        // First free decrements refcount from 2 -> 1; string stays live
        __mayon_str_free(s);
        assert_eq!(__mayon_rt_tracked_string_count(), 1);

        // Second free drops refcount to 0 and frees the CString
        __mayon_str_free(s);
        assert_eq!(__mayon_rt_tracked_string_count(), 0);
    }

    #[test]
    fn test_json_parse_stringify_and_mutations() {
        let obj = json_obj_new();
        assert_ne!(obj, 0);
        let k_name = CString::new("name").unwrap();
        let v_name = CString::new("mayon").unwrap();
        let k_port = CString::new("port").unwrap();
        let k_tls = CString::new("tls").unwrap();
        json_obj_set_str(obj, k_name.as_ptr() as i64, v_name.as_ptr() as i64);
        json_obj_set_int(obj, k_port.as_ptr() as i64, 8080);
        json_obj_set_bool(obj, k_tls.as_ptr() as i64, 1);

        let dumped = json_stringify(obj);
        assert_eq!(json_is_valid(dumped), 1);
        json_free(obj);

        let parsed = json_parse(dumped);
        assert_ne!(parsed, 0);
        assert_eq!(json_has(parsed, k_name.as_ptr() as i64), 1);
        assert_eq!(json_get_int(parsed, k_port.as_ptr() as i64), 8080);
        assert_eq!(json_get_bool(parsed, k_tls.as_ptr() as i64), 1);
        let got_name = json_get_str(parsed, k_name.as_ptr() as i64);
        assert_eq!(__mayon_str_eq(got_name, v_name.as_ptr() as i64), 1);
        json_free(parsed);
        __mayon_str_free(dumped);
        __mayon_str_free(got_name);
    }

    #[test]
    fn test_net_tcp_and_http_loopback() {
        let bind_addr = CString::new("127.0.0.1:0").unwrap();
        let listener = net_tcp_listen(bind_addr.as_ptr() as i64);
        assert_ne!(listener, 0);
        let port = net_tcp_local_port(listener);
        assert!(port > 0);

        let server_handle = std::thread::spawn(move || {
            let client = net_tcp_accept(listener);
            assert_ne!(client, 0);
            let req = net_tcp_read(client, 4096);
            assert!(__mayon_str_len(req) > 0);
            __mayon_str_free(req);

            let ct = CString::new("application/json").unwrap();
            let body = CString::new("{\"status\":\"ok\",\"code\":200}").unwrap();
            let written = http_respond(client, 200, ct.as_ptr() as i64, body.as_ptr() as i64);
            assert!(written > 0);
            net_tcp_close(client);
            net_tcp_listener_close(listener);
        });

        let url = CString::new(format!("http://127.0.0.1:{}/health", port)).unwrap();
        let body = http_get(url.as_ptr() as i64);
        let parsed = json_parse(body);
        assert_ne!(parsed, 0);
        let k_code = CString::new("code").unwrap();
        assert_eq!(json_get_int(parsed, k_code.as_ptr() as i64), 200);
        json_free(parsed);
        __mayon_str_free(body);
        server_handle.join().unwrap();
    }

    #[test]
    fn test_io_streaming_file_and_fs_recursive() {
        let dir = std::env::temp_dir().join(format!("mayon_io_test_{}", std::process::id()));
        let nested = dir.join("sub").join("deep");
        let nested_c = CString::new(nested.to_string_lossy().as_ref()).unwrap();
        assert_eq!(fs_mkdir_all(nested_c.as_ptr() as i64), 1);

        let file_path = nested.join("lines.txt");
        let fp_c = CString::new(file_path.to_string_lossy().as_ref()).unwrap();
        let mode_w = CString::new("w").unwrap();
        let fw = io_open(fp_c.as_ptr() as i64, mode_w.as_ptr() as i64);
        assert_ne!(fw, 0);

        let payload = CString::new("alpha\nbeta\ngamma\n").unwrap();
        assert_eq!(io_write(fw, payload.as_ptr() as i64), 17);
        assert_eq!(io_flush(fw), 1);
        assert_eq!(io_tell(fw), 17);
        io_close(fw);

        let mode_r = CString::new("r").unwrap();
        let fr = io_open(fp_c.as_ptr() as i64, mode_r.as_ptr() as i64);
        assert_ne!(fr, 0);
        let l1 = io_readline(fr);
        let exp1 = CString::new("alpha").unwrap();
        assert_eq!(__mayon_str_eq(l1, exp1.as_ptr() as i64), 1);
        __mayon_str_free(l1);

        assert_eq!(io_seek(fr, 0), 0);
        let lines = io_readlines(fr);
        assert_eq!(__mayon_list_len(lines), 3);
        __mayon_list_free(lines);
        io_close(fr);

        let all_lines = fs_read_lines(fp_c.as_ptr() as i64);
        assert_eq!(__mayon_list_len(all_lines), 3);
        __mayon_list_free(all_lines);

        let dir_c = CString::new(dir.to_string_lossy().as_ref()).unwrap();
        assert_eq!(fs_remove_all(dir_c.as_ptr() as i64), 1);
    }

    #[test]
    fn test_os_time_and_tempfile() {
        let _g = RT_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        assert!(os_argc() >= 1);
        let args = os_args();
        assert!(__mayon_list_len(args) >= 1);
        __mayon_list_free(args);

        let fmt = CString::new("%Y-%m-%d %H:%M:%S").unwrap();
        let epoch = time_format_utc(0, fmt.as_ptr() as i64);
        let exp = CString::new("1970-01-01 00:00:00").unwrap();
        assert_eq!(__mayon_str_eq(epoch, exp.as_ptr() as i64), 1);
        __mayon_str_free(epoch);

        let iso = time_utc_iso();
        assert_eq!(__mayon_str_len(iso), 20);
        __mayon_str_free(iso);
        assert!(time_perf_counter() >= 0.0);

        let pre = CString::new("mayon_p2_").unwrap();
        let suf = CString::new(".txt").unwrap();
        let content = CString::new("temp-ok").unwrap();
        let tf = tempfile_write_temp(
            pre.as_ptr() as i64,
            suf.as_ptr() as i64,
            content.as_ptr() as i64,
        );
        assert!(__mayon_str_len(tf) > 0);
        assert_eq!(path_is_abs(tf), 1);
        assert_eq!(tempfile_cleanup(tf), 1);
        __mayon_str_free(tf);

        let td = tempfile_mkdtemp(pre.as_ptr() as i64);
        assert!(__mayon_str_len(td) > 0);
        assert_eq!(tempfile_cleanup(td), 1);
        __mayon_str_free(td);
    }

    #[test]
    fn test_net_udp_dns_and_http_post() {
        let _g = RT_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let host = CString::new("localhost").unwrap();
        let ip = net_dns_lookup(host.as_ptr() as i64);
        assert!(__mayon_str_len(ip) > 0);
        __mayon_str_free(ip);

        let bind_addr = CString::new("127.0.0.1:0").unwrap();
        let rx = net_udp_bind(bind_addr.as_ptr() as i64);
        let tx = net_udp_bind(bind_addr.as_ptr() as i64);
        assert_ne!(rx, 0);
        assert_ne!(tx, 0);
        let rx_port = net_udp_local_port(rx);
        let dest = CString::new(format!("127.0.0.1:{}", rx_port)).unwrap();
        let msg = CString::new("ping-udp").unwrap();
        assert_eq!(net_udp_send_to(tx, dest.as_ptr() as i64, msg.as_ptr() as i64), 8);
        let got = net_udp_recv_from(rx, 1024);
        assert_eq!(__mayon_str_eq(got, msg.as_ptr() as i64), 1);
        __mayon_str_free(got);
        net_udp_close(rx);
        net_udp_close(tx);

        let listener = net_tcp_listen(bind_addr.as_ptr() as i64);
        let http_port = net_tcp_local_port(listener);
        let srv = std::thread::spawn(move || {
            let client = net_tcp_accept(listener);
            assert_eq!(net_tcp_set_timeout_ms(client, 5000), 1);
            let req = net_tcp_read(client, 4096);
            assert!(__mayon_str_len(req) > 0);
            __mayon_str_free(req);
            let ct = CString::new("text/plain").unwrap();
            let resp = CString::new("posted-ok").unwrap();
            http_respond(client, 200, ct.as_ptr() as i64, resp.as_ptr() as i64);
            net_tcp_close(client);
            net_tcp_listener_close(listener);
        });
        let url = CString::new(format!("http://127.0.0.1:{}/items", http_port)).unwrap();
        let ct = CString::new("application/json").unwrap();
        let body = CString::new("{\"x\":1}").unwrap();
        let res = http_post(url.as_ptr() as i64, ct.as_ptr() as i64, body.as_ptr() as i64);
        let exp = CString::new("posted-ok").unwrap();
        assert_eq!(__mayon_str_eq(res, exp.as_ptr() as i64), 1);
        __mayon_str_free(res);
        srv.join().unwrap();
    }
}
