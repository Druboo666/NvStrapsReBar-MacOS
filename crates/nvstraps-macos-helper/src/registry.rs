//! Read access to the IORegistry, plus the property writes `IODeviceTree:/options` takes.

use std::ffi::{CStr, CString, c_char};

use core_foundation::{
    array::CFArray,
    base::{CFType, TCFType},
    data::CFData,
    dictionary::CFDictionary,
    number::CFNumber,
    string::CFString,
};
use core_foundation_sys::{
    base::{CFAllocatorRef, CFTypeRef, kCFAllocatorDefault},
    dictionary::{CFDictionaryRef, CFMutableDictionaryRef},
    string::CFStringRef,
};

type KernReturn = libc::c_int;
type IoObject = libc::mach_port_t;
const KERN_SUCCESS: KernReturn = 0;
/// `kIOMainPortDefault`.
const MAIN_PORT: libc::mach_port_t = 0;
const SERVICE_PLANE: &CStr = c"IOService";

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOObjectRelease(object: IoObject) -> KernReturn;
    fn IOObjectConformsTo(object: IoObject, class: *const c_char) -> u32;
    fn IOServiceMatching(name: *const c_char) -> CFMutableDictionaryRef;
    /// Consumes one reference to `matching`.
    fn IOServiceGetMatchingServices(
        main_port: libc::mach_port_t,
        matching: CFDictionaryRef,
        existing: *mut IoObject,
    ) -> KernReturn;
    fn IOIteratorNext(iterator: IoObject) -> IoObject;
    fn IOIteratorIsValid(iterator: IoObject) -> u32;
    fn IORegistryEntryFromPath(main_port: libc::mach_port_t, path: *const c_char) -> IoObject;
    fn IORegistryEntryGetParentEntry(
        entry: IoObject,
        plane: *const c_char,
        parent: *mut IoObject,
    ) -> KernReturn;
    fn IORegistryEntryCreateCFProperty(
        entry: IoObject,
        key: CFStringRef,
        allocator: CFAllocatorRef,
        options: u32,
    ) -> CFTypeRef;
    fn IORegistryEntrySetCFProperty(
        entry: IoObject,
        name: CFStringRef,
        property: CFTypeRef,
    ) -> KernReturn;
}

unsafe extern "C" {
    fn mach_error_string(error: KernReturn) -> *mut c_char;
}

/// One IORegistry entry; the kernel reference is released on drop.
pub struct Entry(IoObject);

impl Drop for Entry {
    fn drop(&mut self) {
        // SAFETY: this value owns one reference to a live object.
        unsafe { IOObjectRelease(self.0) };
    }
}

impl Entry {
    pub fn from_path(path: &str) -> Option<Self> {
        let path = CString::new(path).ok()?;
        // The parameter is an io_string_t, which IOKit copies with a 512-byte bound.
        // SAFETY: path is a live NUL-terminated string.
        let entry = unsafe { IORegistryEntryFromPath(MAIN_PORT, path.as_ptr()) };
        (entry != 0).then_some(Self(entry))
    }

    /// Every registered service of `class` or a subclass.
    pub fn matching(class: &str) -> Result<Vec<Self>, String> {
        let name = CString::new(class).map_err(|error| error.to_string())?;
        // SAFETY: name is a live NUL-terminated string.
        let matching = unsafe { IOServiceMatching(name.as_ptr()) };
        if matching.is_null() {
            return Err(format!("could not describe the IOKit class {class}"));
        }
        let mut iterator = 0;
        // SAFETY: matching is a dictionary this call consumes; iterator is writable.
        let result = unsafe {
            IOServiceGetMatchingServices(MAIN_PORT, matching.cast_const(), &mut iterator)
        };
        if result != KERN_SUCCESS {
            return Err(format!("listing {class}: {}", describe(result)));
        }
        let iterator = Self(iterator);
        let mut entries = Vec::new();
        loop {
            // SAFETY: iterator is a live iterator; each result is owned by the new Entry.
            let next = unsafe { IOIteratorNext(iterator.0) };
            if next == 0 {
                break;
            }
            entries.push(Self(next));
        }
        // SAFETY: iterator is a live iterator.
        if unsafe { IOIteratorIsValid(iterator.0) } == 0 {
            return Err(format!("{class} entries changed while they were listed"));
        }
        Ok(entries)
    }

    pub fn conforms_to(&self, class: &str) -> bool {
        CString::new(class).is_ok_and(|class| {
            // SAFETY: self is a live object and class a live NUL-terminated string.
            unsafe { IOObjectConformsTo(self.0, class.as_ptr()) != 0 }
        })
    }

    /// The parent in the service plane.
    pub fn parent(&self) -> Option<Self> {
        let mut parent = 0;
        // SAFETY: self is live, the plane is a NUL-terminated literal and parent is writable.
        let result =
            unsafe { IORegistryEntryGetParentEntry(self.0, SERVICE_PLANE.as_ptr(), &mut parent) };
        (result == KERN_SUCCESS && parent != 0).then(|| Self(parent))
    }

    pub fn property(&self, name: &str) -> Option<CFType> {
        let key = CFString::new(name);
        // SAFETY: self and key are live; the result is null or a reference this call owns.
        unsafe {
            let value = IORegistryEntryCreateCFProperty(
                self.0,
                key.as_concrete_TypeRef(),
                kCFAllocatorDefault,
                0,
            );
            (!value.is_null()).then(|| CFType::wrap_under_create_rule(value))
        }
    }

    pub fn data(&self, name: &str) -> Result<Option<Vec<u8>>, String> {
        self.property(name)
            .map(|value| {
                value
                    .downcast::<CFData>()
                    .map(|data| data.bytes().to_vec())
                    .ok_or_else(|| format!("{name} is not binary data"))
            })
            .transpose()
    }

    /// A string property, whether the driver published it as a string or as bytes.
    pub fn text(&self, name: &str) -> Option<String> {
        let value = self.property(name)?;
        let text = match value.downcast::<CFString>() {
            Some(text) => text.to_string(),
            None => {
                let data = value.downcast::<CFData>()?;
                let bytes = data.bytes();
                let end = bytes.iter().position(|byte| *byte == 0);
                String::from_utf8_lossy(&bytes[..end.unwrap_or(bytes.len())]).into_owned()
            }
        };
        let text = text.trim();
        (!text.is_empty()).then(|| text.to_owned())
    }

    /// `(address, length)` of every range in an `IODeviceMemory` property.
    pub fn memory_ranges(&self) -> Vec<(u64, u64)> {
        let mut ranges = Vec::new();
        if let Some(value) = self.property("IODeviceMemory") {
            collect_ranges(&value, &mut ranges, 0);
        }
        ranges
    }

    pub fn set_property(&self, name: &str, value: &CFType) -> Result<(), String> {
        let key = CFString::new(name);
        // SAFETY: self, key and value are live for the duration of the call.
        let result = unsafe {
            IORegistryEntrySetCFProperty(self.0, key.as_concrete_TypeRef(), value.as_CFTypeRef())
        };
        if result == KERN_SUCCESS {
            Ok(())
        } else {
            Err(describe(result))
        }
    }
}

fn collect_ranges(value: &CFType, ranges: &mut Vec<(u64, u64)>, depth: u8) {
    if depth > 8 {
        return;
    }
    if let Some(array) = value.downcast::<CFArray>() {
        for item in array.get_all_values() {
            if !item.is_null() {
                // SAFETY: the array holds a live CF object at this index; wrapping retains it.
                let item = unsafe { CFType::wrap_under_get_rule(item) };
                collect_ranges(&item, ranges, depth + 1);
            }
        }
    } else if let Some(dictionary) = value.downcast::<CFDictionary>() {
        let number = |name: &str| {
            let key = CFString::new(name);
            let item = dictionary.find(key.as_CFTypeRef())?;
            // SAFETY: the dictionary holds a live CF object for this key; wrapping retains it.
            let item = unsafe { CFType::wrap_under_get_rule(*item) };
            // Physical addresses are published as 64-bit numbers and read back bit for bit.
            item.downcast::<CFNumber>()?
                .to_i64()
                .map(|value| value as u64)
        };
        if let (Some(address), Some(length)) = (number("address"), number("length"))
            && length > 0
        {
            ranges.push((address, length));
        }
    }
}

fn describe(result: KernReturn) -> String {
    // SAFETY: mach_error_string returns a static string for every code.
    let text = unsafe {
        let text = mach_error_string(result);
        if text.is_null() {
            "unknown error".into()
        } else {
            CStr::from_ptr(text).to_string_lossy()
        }
    };
    format!("{text} (0x{:08x})", result as u32)
}
