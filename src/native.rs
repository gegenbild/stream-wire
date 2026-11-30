//! Fallible handle allocation for the native transport adapters.
use std::{
    alloc::{Layout, alloc},
    ffi::c_void,
};
pub(crate) fn owned<T>(value: T) -> *mut c_void {
    let raw = unsafe { alloc(Layout::new::<T>()) }.cast::<T>();
    if !raw.is_null() {
        unsafe { raw.write(value) };
    }
    raw.cast()
}
