//! macOS system calls (CoreGraphics / CoreFoundation) used by the window-capture source and the
//! output settings: list of windows, one window's picture, list of displays.
//! Only `std` + `libc` here, so the file can be type-checked on its own for the mac target.

#![allow(non_upper_case_globals, non_snake_case, clippy::upper_case_acronyms)]

/// one window that can be captured
#[derive(Clone, Debug, PartialEq)]
pub struct WindowInfo {
    pub id: u32,
    pub owner: String,
    pub title: String,
    pub width: u32,
    pub height: u32,
}

impl WindowInfo {
    pub fn label(&self) -> String {
        if self.title.is_empty() {
            self.owner.clone()
        } else {
            format!("{} — {}", self.owner, self.title)
        }
    }
}

/// one connected display, in global points (top-left origin, like the window system)
#[derive(Clone, Debug, PartialEq)]
pub struct DisplayInfo {
    pub id: u32,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub pixels_wide: u32,
    pub pixels_high: u32,
    pub main: bool,
}

#[cfg(target_os = "macos")]
mod sys {
    pub use std::ffi::{c_char, c_void, CStr};

    pub type CFTypeRef = *const c_void;
    pub type CFIndex = isize;

    #[repr(C)]
    #[derive(Clone, Copy, Debug)]
    pub struct CGPoint {
        pub x: f64,
        pub y: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy, Debug)]
    pub struct CGSize {
        pub width: f64,
        pub height: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy, Debug)]
    pub struct CGRect {
        pub origin: CGPoint,
        pub size: CGSize,
    }

    pub const kCFStringEncodingUTF8: u32 = 0x0800_0100;
    pub const kCFNumberSInt64Type: CFIndex = 4;
    pub const kCGWindowListOptionOnScreenOnly: u32 = 1 << 0;
    pub const kCGWindowListOptionIncludingWindow: u32 = 1 << 3;
    pub const kCGWindowListExcludeDesktopElements: u32 = 1 << 4;
    pub const kCGWindowImageBoundsIgnoreFraming: u32 = 1 << 0;
    pub const kCGWindowImageNominalResolution: u32 = 1 << 4;

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        pub fn CFArrayGetCount(a: CFTypeRef) -> CFIndex;
        pub fn CFArrayGetValueAtIndex(a: CFTypeRef, i: CFIndex) -> CFTypeRef;
        pub fn CFDictionaryGetValue(d: CFTypeRef, key: CFTypeRef) -> CFTypeRef;
        pub fn CFStringCreateWithCString(alloc: CFTypeRef, s: *const c_char, encoding: u32) -> CFTypeRef;
        pub fn CFStringGetCString(s: CFTypeRef, buf: *mut c_char, size: CFIndex, encoding: u32) -> u8;
        pub fn CFNumberGetValue(n: CFTypeRef, kind: CFIndex, out: *mut c_void) -> u8;
        pub fn CFDataGetBytePtr(d: CFTypeRef) -> *const u8;
        pub fn CFDataGetLength(d: CFTypeRef) -> CFIndex;
        pub fn CFRelease(cf: CFTypeRef);
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        pub fn CGWindowListCopyWindowInfo(option: u32, relative_to: u32) -> CFTypeRef;
        pub fn CGRectMakeWithDictionaryRepresentation(dict: CFTypeRef, rect: *mut CGRect) -> u8;
        pub fn CGImageGetWidth(image: CFTypeRef) -> usize;
        pub fn CGImageGetHeight(image: CFTypeRef) -> usize;
        pub fn CGImageGetBytesPerRow(image: CFTypeRef) -> usize;
        pub fn CGImageGetBitsPerPixel(image: CFTypeRef) -> usize;
        pub fn CGImageGetBitmapInfo(image: CFTypeRef) -> u32;
        pub fn CGImageGetDataProvider(image: CFTypeRef) -> CFTypeRef;
        pub fn CGDataProviderCopyData(provider: CFTypeRef) -> CFTypeRef;
        pub fn CGImageRelease(image: CFTypeRef);
        pub fn CGGetActiveDisplayList(max: u32, displays: *mut u32, count: *mut u32) -> i32;
        pub fn CGDisplayBounds(display: u32) -> CGRect;
        pub fn CGMainDisplayID() -> u32;
        pub fn CGDisplayPixelsWide(display: u32) -> usize;
        pub fn CGDisplayPixelsHigh(display: u32) -> usize;
        pub fn CGPreflightScreenCaptureAccess() -> bool;
        pub fn CGRequestScreenCaptureAccess() -> bool;
    }

    /// CFString made from a Rust string (released on drop)
    pub struct CfStr(pub CFTypeRef);
    impl CfStr {
        pub fn new(s: &str) -> Self {
            let c = std::ffi::CString::new(s).unwrap_or_default();
            // SAFETY: valid NUL-terminated UTF-8 string
            Self(unsafe { CFStringCreateWithCString(std::ptr::null(), c.as_ptr(), kCFStringEncodingUTF8) })
        }
    }
    impl Drop for CfStr {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: created by CFStringCreateWithCString
                unsafe { CFRelease(self.0) }
            }
        }
    }

    pub fn get(dict: CFTypeRef, key: &str) -> CFTypeRef {
        let k = CfStr::new(key);
        // SAFETY: dict is a CFDictionary from the window list, k a valid CFString
        unsafe { CFDictionaryGetValue(dict, k.0) }
    }

    pub fn string(v: CFTypeRef) -> String {
        if v.is_null() {
            return String::new();
        }
        let mut buf = vec![0 as c_char; 1024];
        // SAFETY: v is a CFString (window list values for name keys), buffer is large enough or the call fails
        let ok = unsafe { CFStringGetCString(v, buf.as_mut_ptr(), buf.len() as CFIndex, kCFStringEncodingUTF8) };
        if ok == 0 {
            return String::new();
        }
        // SAFETY: CFStringGetCString wrote a NUL-terminated string
        unsafe { CStr::from_ptr(buf.as_ptr()) }.to_string_lossy().into_owned()
    }

    pub fn number(v: CFTypeRef) -> i64 {
        let mut out: i64 = 0;
        if !v.is_null() {
            // SAFETY: v is a CFNumber
            unsafe { CFNumberGetValue(v, kCFNumberSInt64Type, &mut out as *mut i64 as *mut c_void) };
        }
        out
    }

    type CreateImage = unsafe extern "C" fn(CGRect, u32, u32, u32) -> CFTypeRef;

    /// CGWindowListCreateImage, looked up at run time (Apple marks it obsolete in new SDKs)
    pub fn create_image_fn() -> Option<CreateImage> {
        static F: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
        let p = *F.get_or_init(|| {
            // SAFETY: plain symbol lookup in the already loaded CoreGraphics
            unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"CGWindowListCreateImage".as_ptr()) as usize }
        });
        // SAFETY: the symbol has this C signature
        (p != 0).then(|| unsafe { std::mem::transmute::<usize, CreateImage>(p) })
    }
}

/// windows that can be captured (normal app windows on screen, largest first)
#[cfg(target_os = "macos")]
pub fn list_windows() -> Vec<WindowInfo> {
    use sys::*;
    let own_pid = std::process::id() as i64;
    let mut out = vec![];
    // SAFETY: returns a new CFArray of CFDictionary (or null)
    let list = unsafe { CGWindowListCopyWindowInfo(kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements, 0) };
    if list.is_null() {
        return out;
    }
    // SAFETY: list is a valid CFArray until released below
    let n = unsafe { CFArrayGetCount(list) };
    for i in 0..n {
        // SAFETY: index in range
        let d = unsafe { CFArrayGetValueAtIndex(list, i) };
        if number(get(d, "kCGWindowLayer")) != 0 || number(get(d, "kCGWindowOwnerPID")) == own_pid {
            continue;
        }
        let mut r = CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: 0.0, height: 0.0 } };
        let b = get(d, "kCGWindowBounds");
        // SAFETY: b is the bounds dictionary of the window
        if b.is_null() || unsafe { CGRectMakeWithDictionaryRepresentation(b, &mut r) } == 0 {
            continue;
        }
        if r.size.width < 80.0 || r.size.height < 60.0 {
            continue;
        }
        out.push(WindowInfo {
            id: number(get(d, "kCGWindowNumber")) as u32,
            owner: string(get(d, "kCGWindowOwnerName")),
            title: string(get(d, "kCGWindowName")),
            width: r.size.width as u32,
            height: r.size.height as u32,
        });
    }
    // SAFETY: created by a Copy function
    unsafe { CFRelease(list) };
    out
}

/// one picture of a window: (width, height, RGBA). None when the window is gone, minimised,
/// or the app has no Screen Recording permission.
#[cfg(target_os = "macos")]
pub fn capture_window(id: u32) -> Option<(u32, u32, Vec<u8>)> {
    use sys::*;
    let create = create_image_fn()?;
    let null = CGRect { origin: CGPoint { x: f64::INFINITY, y: f64::INFINITY }, size: CGSize { width: 0.0, height: 0.0 } };
    // SAFETY: CGRectNull + one window id; returns a new CGImage or null
    let image = unsafe { create(null, kCGWindowListOptionIncludingWindow, id, kCGWindowImageBoundsIgnoreFraming | kCGWindowImageNominalResolution) };
    if image.is_null() {
        return None;
    }
    // SAFETY: image is a valid CGImage until released
    let (w, h, stride, bpp, info) = unsafe { (CGImageGetWidth(image), CGImageGetHeight(image), CGImageGetBytesPerRow(image), CGImageGetBitsPerPixel(image), CGImageGetBitmapInfo(image)) };
    let mut out = None;
    if bpp == 32 && w > 1 && h > 1 {
        // SAFETY: provider belongs to the image; the copied data is released below
        let data = unsafe { CGDataProviderCopyData(CGImageGetDataProvider(image)) };
        if !data.is_null() {
            // SAFETY: data is a CFData of at least stride*h bytes
            let bytes = unsafe { std::slice::from_raw_parts(CFDataGetBytePtr(data), CFDataGetLength(data) as usize) };
            if bytes.len() >= stride * h {
                // kCGBitmapByteOrder32Little (2 << 12) = BGRA in memory, otherwise ARGB/RGBA big-endian
                let little = (info & 0x7000) == (2 << 12);
                let alpha_first = matches!(info & 0x1f, 2 | 4 | 6); // premultiplied first, first, none-skip-first
                let mut rgba = vec![0u8; w * h * 4];
                for y in 0..h {
                    let src = &bytes[y * stride..y * stride + w * 4];
                    let dst = &mut rgba[y * w * 4..(y + 1) * w * 4];
                    for (s, d) in src.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
                        let (r, g, b) = match (little, alpha_first) {
                            (true, true) => (s[2], s[1], s[0]),  // BGRA
                            (true, false) => (s[3], s[2], s[1]), // ABGR
                            (false, true) => (s[1], s[2], s[3]), // ARGB
                            (false, false) => (s[0], s[1], s[2]), // RGBA
                        };
                        d.copy_from_slice(&[r, g, b, 255]);
                    }
                }
                out = Some((w as u32, h as u32, rgba));
            }
            // SAFETY: created by a Copy function
            unsafe { CFRelease(data) };
        }
    }
    // SAFETY: created by CGWindowListCreateImage
    unsafe { CGImageRelease(image) };
    out
}

/// true when the app may record the screen (asks the user once when `ask`)
#[cfg(target_os = "macos")]
pub fn screen_capture_allowed(ask: bool) -> bool {
    // SAFETY: plain queries (macOS 10.15+)
    unsafe {
        if sys::CGPreflightScreenCaptureAccess() {
            return true;
        }
        if ask {
            return sys::CGRequestScreenCaptureAccess();
        }
    }
    false
}

/// connected displays, main display first
#[cfg(target_os = "macos")]
pub fn displays() -> Vec<DisplayInfo> {
    use sys::*;
    let mut ids = [0u32; 16];
    let mut count = 0u32;
    // SAFETY: buffer of 16 ids
    if unsafe { CGGetActiveDisplayList(16, ids.as_mut_ptr(), &mut count) } != 0 {
        return vec![];
    }
    // SAFETY: plain query
    let main = unsafe { CGMainDisplayID() };
    let mut out: Vec<DisplayInfo> = ids[..count as usize]
        .iter()
        .map(|&id| {
            // SAFETY: id from the active display list
            let (r, pw, ph) = unsafe { (CGDisplayBounds(id), CGDisplayPixelsWide(id), CGDisplayPixelsHigh(id)) };
            DisplayInfo { id, x: r.origin.x as f32, y: r.origin.y as f32, width: r.size.width as f32, height: r.size.height as f32, pixels_wide: pw as u32, pixels_high: ph as u32, main: id == main }
        })
        .collect();
    out.sort_by_key(|d| (!d.main, d.x as i32, d.y as i32));
    out
}

/// camera permission of the app (AVFoundation authorization status)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CameraAccess {
    /// never asked: the first use shows the system prompt
    NotAsked,
    /// blocked by a profile / parental controls
    Restricted,
    Denied,
    Allowed,
}

#[cfg(target_os = "macos")]
mod av {
    use std::ffi::{c_char, c_void};

    #[link(name = "objc")]
    extern "C" {
        pub fn objc_getClass(name: *const c_char) -> *mut c_void;
        pub fn sel_registerName(name: *const c_char) -> *mut c_void;
        pub fn objc_msgSend();
        pub static _NSConcreteGlobalBlock: [*const c_void; 32];
    }

    #[link(name = "AVFoundation", kind = "framework")]
    extern "C" {
        pub static AVMediaTypeVideo: *mut c_void;
    }

    /// a global Objective-C block (no captures) that ignores its BOOL argument
    #[repr(C)]
    pub struct Block {
        pub isa: *const c_void,
        pub flags: i32,
        pub reserved: i32,
        pub invoke: extern "C" fn(*mut Block, bool),
        pub descriptor: *const Descriptor,
    }
    #[repr(C)]
    pub struct Descriptor {
        pub reserved: usize,
        pub size: usize,
    }
    // SAFETY: the block is immutable and global
    unsafe impl Sync for Block {}

    pub extern "C" fn ignore(_b: *mut Block, _granted: bool) {}
    pub static DESCRIPTOR: Descriptor = Descriptor { reserved: 0, size: std::mem::size_of::<Block>() };
}

#[cfg(target_os = "macos")]
pub fn camera_access() -> CameraAccess {
    use std::ffi::c_void;
    // SAFETY: AVCaptureDevice +authorizationStatusForMediaType: takes an NSString and returns an NSInteger
    let status = unsafe {
        let class = av::objc_getClass(c"AVCaptureDevice".as_ptr());
        if class.is_null() {
            return CameraAccess::Allowed;
        }
        let sel = av::sel_registerName(c"authorizationStatusForMediaType:".as_ptr());
        let f: extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> isize = std::mem::transmute(av::objc_msgSend as unsafe extern "C" fn());
        f(class, sel, av::AVMediaTypeVideo)
    };
    match status {
        0 => CameraAccess::NotAsked,
        1 => CameraAccess::Restricted,
        2 => CameraAccess::Denied,
        _ => CameraAccess::Allowed,
    }
}

/// show the system "allow camera" prompt (only does something while not asked yet)
#[cfg(target_os = "macos")]
pub fn ask_camera_access() {
    use std::ffi::c_void;
    static BLOCK: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    // SAFETY: a global block (flags BLOCK_IS_GLOBAL) living for the whole program is a valid completion handler
    unsafe {
        let block = *BLOCK.get_or_init(|| {
            let b = Box::new(av::Block { isa: std::ptr::addr_of!(av::_NSConcreteGlobalBlock) as *const c_void, flags: 1 << 28, reserved: 0, invoke: av::ignore, descriptor: &av::DESCRIPTOR });
            Box::into_raw(b) as usize
        });
        let class = av::objc_getClass(c"AVCaptureDevice".as_ptr());
        if class.is_null() {
            return;
        }
        let sel = av::sel_registerName(c"requestAccessForMediaType:completionHandler:".as_ptr());
        let f: extern "C" fn(*mut c_void, *mut c_void, *mut c_void, *mut c_void) = std::mem::transmute(av::objc_msgSend as unsafe extern "C" fn());
        f(class, sel, av::AVMediaTypeVideo, block as *mut c_void);
    }
}

/// open System Settings → Privacy & Security → Camera
pub fn open_camera_privacy() {
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Camera").spawn();
}

#[cfg(not(target_os = "macos"))]
pub fn camera_access() -> CameraAccess {
    CameraAccess::Allowed
}

#[cfg(not(target_os = "macos"))]
pub fn ask_camera_access() {}

#[cfg(not(target_os = "macos"))]
pub fn list_windows() -> Vec<WindowInfo> {
    vec![]
}

#[cfg(not(target_os = "macos"))]
pub fn capture_window(_id: u32) -> Option<(u32, u32, Vec<u8>)> {
    None
}

#[cfg(not(target_os = "macos"))]
pub fn screen_capture_allowed(_ask: bool) -> bool {
    true
}

#[cfg(not(target_os = "macos"))]
/// no display list off macOS; HAIDANGSHOW_TEST_DISPLAYS="x,y,w,h,pw,ph,main;…" fakes one (UI tests)
pub fn displays() -> Vec<DisplayInfo> {
    let Ok(spec) = std::env::var("HAIDANGSHOW_TEST_DISPLAYS") else { return vec![] };
    spec.split(';')
        .enumerate()
        .filter_map(|(n, d)| {
            let v: Vec<f32> = d.split(',').filter_map(|x| x.trim().parse().ok()).collect();
            (v.len() == 7).then(|| DisplayInfo { id: n as u32, x: v[0], y: v[1], width: v[2], height: v[3], pixels_wide: v[4] as u32, pixels_high: v[5] as u32, main: v[6] != 0.0 })
        })
        .collect()
}
