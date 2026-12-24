//! Native C-ABI runtime library for Mayon (`List`, `Dict`, `Struct`, I/O, and traps).

use std::cell::{RefCell, UnsafeCell};
use std::collections::{HashMap, HashSet};
use std::ffi::{c_char, CStr, CString};
use std::sync::atomic::{fence, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

struct ListObj {
    refcount: AtomicUsize,
    data: UnsafeCell<Vec<i64>>,
    elem_drop: UnsafeCell<Option<extern "C" fn(i64)>>,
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

struct StructObj {
    refcount: AtomicUsize,
    data: UnsafeCell<Box<[i64]>>,
    field_drops: UnsafeCell<Box<[Option<extern "C" fn(i64)>]>>,
}

impl Drop for StructObj {
    fn drop(&mut self) {
        let data = self.data.get_mut();
        let drops = self.field_drops.get_mut();
        for (val, drop_opt) in data.iter().zip(drops.iter()) {
            if let Some(drop_fn) = drop_opt {
                if *val != 0 {
                    drop_fn(*val);
                }
            }
        }
    }
}

struct DictObj {
    refcount: AtomicUsize,
    data: UnsafeCell<HashMap<String, i64>>,
    val_drop: UnsafeCell<Option<extern "C" fn(i64)>>,
}

impl Drop for DictObj {
    fn drop(&mut self) {
        if let Some(drop_fn) = *self.val_drop.get_mut() {
            for &val in self.data.get_mut().values() {
                if val != 0 {
                    drop_fn(val);
                }
            }
        }
    }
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

fn tracked_strings() -> &'static Mutex<HashSet<usize>> {
    static STRINGS: OnceLock<Mutex<HashSet<usize>>> = OnceLock::new();
    STRINGS.get_or_init(|| Mutex::new(HashSet::new()))
}

fn alloc_tracked_cstring(s: CString) -> i64 {
    let ptr = s.into_raw();
    if let Ok(mut set) = tracked_strings().lock() {
        set.insert(ptr as usize);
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
    let obj = Box::new(ListObj {
        refcount: AtomicUsize::new(1),
        data: UnsafeCell::new(Vec::new()),
        elem_drop: UnsafeCell::new(None),
    });
    Box::into_raw(obj) as i64
}

#[no_mangle]
pub extern "C" fn __mayon_list_set_elem_drop(handle: i64, drop_fn: i64) {
    if handle == 0 {
        return;
    }
    let obj = unsafe { &*(handle as *const ListObj) };
    unsafe {
        *obj.elem_drop.get() = decode_drop_fn(drop_fn);
    }
}

#[no_mangle]
pub extern "C" fn __mayon_list_push(handle: i64, val: i64) {
    if handle == 0 {
        null_handle_trap("list", "__mayon_list_push");
    }
    let obj = unsafe { &*(handle as *const ListObj) };
    let v = unsafe { &mut *obj.data.get() };
    v.push(val);
}

#[no_mangle]
pub extern "C" fn __mayon_list_len(handle: i64) -> i64 {
    if handle == 0 {
        return 0;
    }
    let obj = unsafe { &*(handle as *const ListObj) };
    let v = unsafe { &*obj.data.get() };
    v.len() as i64
}

#[no_mangle]
pub extern "C" fn __mayon_list_get(handle: i64, idx: i64) -> i64 {
    if handle == 0 {
        null_handle_trap("list", "__mayon_list_get");
    }
    let obj = unsafe { &*(handle as *const ListObj) };
    let v = unsafe { &*obj.data.get() };
    if idx < 0 || (idx as usize) >= v.len() {
        eprintln!(
            "runtime error: list index out of bounds: {} (len {})",
            idx,
            v.len()
        );
        std::process::exit(103);
    }
    v[idx as usize]
}

#[no_mangle]
pub extern "C" fn __mayon_list_get_unchecked(handle: i64, idx: i64) -> i64 {
    if handle == 0 {
        null_handle_trap("list", "__mayon_list_get_unchecked");
    }
    let obj = unsafe { &*(handle as *const ListObj) };
    let v = unsafe { &*obj.data.get() };
    unsafe { *v.get_unchecked(idx as usize) }
}

#[no_mangle]
pub extern "C" fn __mayon_list_set(handle: i64, idx: i64, val: i64) {
    if handle == 0 {
        null_handle_trap("list", "__mayon_list_set");
    }
    let obj = unsafe { &*(handle as *const ListObj) };
    let v = unsafe { &mut *obj.data.get() };
    if idx < 0 || (idx as usize) >= v.len() {
        eprintln!(
            "runtime error: list index out of bounds: {} (len {})",
            idx,
            v.len()
        );
        std::process::exit(103);
    }
    v[idx as usize] = val;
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
    let obj = Box::new(StructObj {
        refcount: AtomicUsize::new(1),
        data: UnsafeCell::new(vec![0i64; count].into_boxed_slice()),
        field_drops: UnsafeCell::new(vec![None; count].into_boxed_slice()),
    });
    Box::into_raw(obj) as i64
}

#[no_mangle]
pub extern "C" fn __mayon_struct_set_field_drop(handle: i64, idx: i64, drop_fn: i64) {
    if handle == 0 {
        return;
    }
    let obj = unsafe { &*(handle as *const StructObj) };
    let drops = unsafe { &mut *obj.field_drops.get() };
    if idx >= 0 && (idx as usize) < drops.len() {
        drops[idx as usize] = decode_drop_fn(drop_fn);
    }
}

#[no_mangle]
pub extern "C" fn __mayon_struct_set(handle: i64, idx: i64, val: i64) {
    if handle == 0 {
        null_handle_trap("struct", "__mayon_struct_set");
    }
    let obj = unsafe { &*(handle as *const StructObj) };
    let fields = unsafe { &mut *obj.data.get() };
    if idx < 0 || (idx as usize) >= fields.len() {
        eprintln!(
            "runtime error: struct field index out of bounds: {} (len {})",
            idx,
            fields.len()
        );
        std::process::exit(103);
    }
    fields[idx as usize] = val;
}

#[no_mangle]
pub extern "C" fn __mayon_struct_get(handle: i64, idx: i64) -> i64 {
    if handle == 0 {
        null_handle_trap("struct", "__mayon_struct_get");
    }
    let obj = unsafe { &*(handle as *const StructObj) };
    let fields = unsafe { &*obj.data.get() };
    if idx < 0 || (idx as usize) >= fields.len() {
        eprintln!(
            "runtime error: struct field index out of bounds: {} (len {})",
            idx,
            fields.len()
        );
        std::process::exit(103);
    }
    fields[idx as usize]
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
        data: UnsafeCell::new(HashMap::new()),
        val_drop: UnsafeCell::new(None),
    });
    Box::into_raw(obj) as i64
}

#[no_mangle]
pub extern "C" fn __mayon_dict_set_val_drop(handle: i64, drop_fn: i64) {
    if handle == 0 {
        return;
    }
    let obj = unsafe { &*(handle as *const DictObj) };
    unsafe {
        *obj.val_drop.get() = decode_drop_fn(drop_fn);
    }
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
    let map = unsafe { &mut *obj.data.get() };
    let key = unsafe { CStr::from_ptr(key_handle as *const c_char) }
        .to_string_lossy()
        .into_owned();
    map.insert(key, val);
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
    let map = unsafe { &*obj.data.get() };
    let key = unsafe { CStr::from_ptr(key_handle as *const c_char) }.to_string_lossy();
    match map.get(key.as_ref()) {
        Some(&v) => {
            clear_last_error();
            v
        }
        None => {
            set_last_error(format!("key not found: {}", key));
            0
        }
    }
}

#[no_mangle]
pub extern "C" fn __mayon_dict_has(handle: i64, key_handle: i64) -> i8 {
    if handle == 0 || key_handle == 0 {
        return 0;
    }
    let obj = unsafe { &*(handle as *const DictObj) };
    let map = unsafe { &*obj.data.get() };
    let key = unsafe { CStr::from_ptr(key_handle as *const c_char) }.to_string_lossy();
    if map.contains_key(key.as_ref()) {
        1
    } else {
        0
    }
}

#[no_mangle]
pub extern "C" fn __mayon_dict_len(handle: i64) -> i64 {
    if handle == 0 {
        return 0;
    }
    let obj = unsafe { &*(handle as *const DictObj) };
    let map = unsafe { &*obj.data.get() };
    map.len() as i64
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
pub extern "C" fn __mayon_panic_contract(kind: i64) -> ! {
    if kind == 0 {
        eprintln!("runtime error: requires pre-condition violated");
    } else {
        eprintln!("runtime error: ensures post-condition violated");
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
pub extern "C" fn __mayon_str_free(handle: i64) {
    if handle == 0 {
        return;
    }
    let addr = handle as usize;
    let was_tracked = if let Ok(mut set) = tracked_strings().lock() {
        set.remove(&addr)
    } else {
        false
    };
    if was_tracked {
        unsafe {
            drop(CString::from_raw(handle as *mut c_char));
        }
    }
}

#[no_mangle]
pub extern "C" fn __mayon_rt_cleanup() {
    let ptrs: Vec<usize> = if let Ok(mut set) = tracked_strings().lock() {
        set.drain().collect()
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicI64;

    static DROP_COUNT: AtomicI64 = AtomicI64::new(0);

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
}
