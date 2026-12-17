//! Person segmentation with Apple Vision (`VNGeneratePersonSegmentationRequest`, macOS 12+):
//! an RGBA picture in, an 8-bit "how much of this pixel is a person" mask out.
//! Only `std` here, so the file can be type-checked on its own for the mac target.

#![allow(non_upper_case_globals, non_snake_case, clippy::upper_case_acronyms)]

/// mask of a picture: one byte per pixel, 255 = person
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mask {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

/// speed against edge quality (Vision's quality levels)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quality {
    Fast,
    Balanced,
    Accurate,
}

#[cfg(target_os = "macos")]
mod sys {
    pub use std::ffi::{c_char, c_void};
    pub type Id = *mut c_void;

    #[link(name = "objc")]
    extern "C" {
        pub fn objc_getClass(name: *const c_char) -> Id;
        pub fn sel_registerName(name: *const c_char) -> Id;
        pub fn objc_msgSend();
        pub fn objc_autoreleasePoolPush() -> *mut c_void;
        pub fn objc_autoreleasePoolPop(pool: *mut c_void);
    }

    #[link(name = "Foundation", kind = "framework")]
    extern "C" {}

    #[link(name = "Vision", kind = "framework")]
    extern "C" {}

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        pub static kCFTypeDictionaryKeyCallBacks: u8;
        pub static kCFTypeDictionaryValueCallBacks: u8;
        pub fn CFDictionaryCreate(alloc: *const c_void, keys: *const *const c_void, values: *const *const c_void, n: isize, kcb: *const u8, vcb: *const u8) -> *const c_void;
        pub fn CFRelease(cf: *const c_void);
    }

    #[link(name = "CoreVideo", kind = "framework")]
    extern "C" {
        pub static kCVPixelBufferIOSurfacePropertiesKey: *const c_void;
        pub fn CVPixelBufferCreate(alloc: *const c_void, w: usize, h: usize, format: u32, attrs: *const c_void, out: *mut Id) -> i32;
        pub fn CVPixelBufferLockBaseAddress(pb: Id, flags: u64) -> i32;
        pub fn CVPixelBufferUnlockBaseAddress(pb: Id, flags: u64) -> i32;
        pub fn CVPixelBufferGetBaseAddress(pb: Id) -> *mut u8;
        pub fn CVPixelBufferGetBytesPerRow(pb: Id) -> usize;
        pub fn CVPixelBufferGetWidth(pb: Id) -> usize;
        pub fn CVPixelBufferGetHeight(pb: Id) -> usize;
        pub fn CVPixelBufferRelease(pb: Id);
    }

    pub const BGRA: u32 = u32::from_be_bytes(*b"BGRA");
    pub const ONE_COMPONENT_8: u32 = u32::from_be_bytes(*b"L008");
    pub const LOCK_READ_ONLY: u64 = 1;

    pub fn sel(name: &std::ffi::CStr) -> Id {
        // SAFETY: registering a selector name is always valid
        unsafe { sel_registerName(name.as_ptr()) }
    }
    pub fn class(name: &std::ffi::CStr) -> Id {
        // SAFETY: looking a class up by name is always valid (null when missing)
        unsafe { objc_getClass(name.as_ptr()) }
    }

    // objc_msgSend must be called through a pointer of the method's exact type (arm64)
    macro_rules! send {
        ($recv:expr, $sel:expr $(, $arg:expr => $t:ty)* ; -> $ret:ty) => {{
            let f: extern "C" fn(Id, Id $(, $t)*) -> $ret = std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
            f($recv, $sel $(, $arg)*)
        }};
    }
    pub(crate) use send;
}

/// a segmentation request kept between frames (Vision smooths the mask over time)
#[cfg(target_os = "macos")]
pub struct Segmenter {
    request: sys::Id,
    attrs: *const std::ffi::c_void,
}

#[cfg(target_os = "macos")]
impl Segmenter {
    /// None before macOS 12 (no person segmentation)
    pub fn new(quality: Quality) -> Option<Self> {
        use sys::*;
        let cls = class(c"VNGeneratePersonSegmentationRequest");
        if cls.is_null() {
            return None;
        }
        // SAFETY: alloc/init of an NSObject subclass; the setters take an NSUInteger and an OSType
        unsafe {
            let obj: Id = send!(cls, sel(c"alloc"); -> Id);
            let request: Id = send!(obj, sel(c"init"); -> Id);
            if request.is_null() {
                return None;
            }
            let level: usize = match quality {
                Quality::Accurate => 0,
                Quality::Balanced => 1,
                Quality::Fast => 2,
            };
            send!(request, sel(c"setQualityLevel:"), level => usize; -> ());
            send!(request, sel(c"setOutputPixelFormat:"), ONE_COMPONENT_8 => u32; -> ());
            // IOSurface-backed input buffers (what Vision works on without copying)
            let empty = CFDictionaryCreate(std::ptr::null(), std::ptr::null(), std::ptr::null(), 0, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
            let keys = [kCVPixelBufferIOSurfacePropertiesKey];
            let values = [empty];
            let attrs = CFDictionaryCreate(std::ptr::null(), keys.as_ptr(), values.as_ptr(), 1, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
            CFRelease(empty);
            Some(Self { request, attrs })
        }
    }

    /// mask of an RGBA picture (None when Vision found nothing or failed)
    pub fn segment(&mut self, rgba: &[u8], w: u32, h: u32) -> Option<Mask> {
        use sys::*;
        if rgba.len() < (w * h * 4) as usize || w == 0 || h == 0 {
            return None;
        }
        // SAFETY: every object made here is released here; the mask buffer is read while locked
        unsafe {
            let pool = objc_autoreleasePoolPush();
            let mut pb: Id = std::ptr::null_mut();
            let out = 'run: {
                if CVPixelBufferCreate(std::ptr::null(), w as usize, h as usize, BGRA, self.attrs, &mut pb) != 0 || pb.is_null() {
                    break 'run None;
                }
                CVPixelBufferLockBaseAddress(pb, 0);
                let base = CVPixelBufferGetBaseAddress(pb);
                let stride = CVPixelBufferGetBytesPerRow(pb);
                for y in 0..h as usize {
                    let src = &rgba[y * w as usize * 4..(y + 1) * w as usize * 4];
                    let dst = std::slice::from_raw_parts_mut(base.add(y * stride), w as usize * 4);
                    for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
                        d[0] = s[2];
                        d[1] = s[1];
                        d[2] = s[0];
                        d[3] = 255;
                    }
                }
                CVPixelBufferUnlockBaseAddress(pb, 0);

                let options: Id = send!(class(c"NSDictionary"), sel(c"dictionary"); -> Id);
                let handler: Id = send!(class(c"VNImageRequestHandler"), sel(c"alloc"); -> Id);
                let handler: Id = send!(handler, sel(c"initWithCVPixelBuffer:options:"), pb => Id, options => Id; -> Id);
                if handler.is_null() {
                    break 'run None;
                }
                let requests: Id = send!(class(c"NSArray"), sel(c"arrayWithObject:"), self.request => Id; -> Id);
                let mut err: Id = std::ptr::null_mut();
                let ok: bool = send!(handler, sel(c"performRequests:error:"), requests => Id, &mut err as *mut Id => *mut Id; -> bool);
                let mask = if ok { read_mask(self.request) } else { None };
                send!(handler, sel(c"release"); -> ());
                mask
            };
            if !pb.is_null() {
                CVPixelBufferRelease(pb);
            }
            objc_autoreleasePoolPop(pool);
            out
        }
    }
}

/// the first observation's pixel buffer, copied out
#[cfg(target_os = "macos")]
unsafe fn read_mask(request: sys::Id) -> Option<Mask> {
    use sys::*;
    let results: Id = send!(request, sel(c"results"); -> Id);
    if results.is_null() {
        return None;
    }
    let obs: Id = send!(results, sel(c"firstObject"); -> Id);
    if obs.is_null() {
        return None;
    }
    let pb: Id = send!(obs, sel(c"pixelBuffer"); -> Id);
    if pb.is_null() {
        return None;
    }
    CVPixelBufferLockBaseAddress(pb, LOCK_READ_ONLY);
    let (mw, mh, stride) = (CVPixelBufferGetWidth(pb), CVPixelBufferGetHeight(pb), CVPixelBufferGetBytesPerRow(pb));
    let base = CVPixelBufferGetBaseAddress(pb);
    let mut data = Vec::with_capacity(mw * mh);
    if !base.is_null() {
        for y in 0..mh {
            data.extend_from_slice(std::slice::from_raw_parts(base.add(y * stride), mw));
        }
    }
    CVPixelBufferUnlockBaseAddress(pb, LOCK_READ_ONLY);
    (data.len() == mw * mh && mw > 0).then_some(Mask { width: mw as u32, height: mh as u32, data })
}

#[cfg(target_os = "macos")]
impl Drop for Segmenter {
    fn drop(&mut self) {
        use sys::*;
        // SAFETY: both were created (owned) in new()
        unsafe {
            send!(self.request, sel(c"release"); -> ());
            if !self.attrs.is_null() {
                CFRelease(self.attrs);
            }
        }
    }
}

/// no Vision off macOS
#[cfg(not(target_os = "macos"))]
pub struct Segmenter;

#[cfg(not(target_os = "macos"))]
impl Segmenter {
    pub fn new(_quality: Quality) -> Option<Self> {
        None
    }
    pub fn segment(&mut self, _rgba: &[u8], _w: u32, _h: u32) -> Option<Mask> {
        None
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    /// runs Vision for real on the mac build machine: the FFI must hold and give a mask
    #[test]
    fn vision_segments_a_picture() {
        let Some(mut seg) = Segmenter::new(Quality::Fast) else {
            eprintln!("no person segmentation on this macOS");
            return;
        };
        let (w, h) = (320u32, 240u32);
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for (i, p) in rgba.chunks_exact_mut(4).enumerate() {
            let (x, y) = (i as u32 % w, i as u32 / w);
            p.copy_from_slice(&[(x * 255 / w) as u8, (y * 255 / h) as u8, 128, 255]);
        }
        for _ in 0..3 {
            let m = seg.segment(&rgba, w, h).expect("Vision gave no mask");
            assert!(m.width > 0 && m.height > 0);
            assert_eq!(m.data.len(), (m.width * m.height) as usize);
            eprintln!("mask {}x{}", m.width, m.height);
        }
    }
}
