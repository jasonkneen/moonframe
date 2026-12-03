//! Opening a file or a server's stream with FFmpeg, with an interrupt that
//! a stop answers: a stalled network read gives up as soon as the player
//! is dropped, instead of holding Stop or the next title until the server
//! speaks again.

#![allow(unsafe_code, reason = "FFmpeg's C API: the interrupt callback")]

use {
    crate::player::Shared,
    ffmpeg_next::{self as ffmpeg, Dictionary, ffi, format::context::Input},
    std::{
        ffi::{CString, c_int, c_void},
        ptr,
        sync::{Arc, atomic::Ordering},
    },
};

/// The input, and what its interrupt callback reads: kept together, the
/// input dropped first.
pub struct Opened {
    pub input: Input,
    _callback: Callback,
}

/// The `Shared` the callback reads, held for as long as FFmpeg may call it.
struct Callback(*const Shared);

// SAFETY: it only ever reads atomics of the `Shared`, which is `Sync`.
unsafe impl Send for Callback {}

impl Drop for Callback {
    fn drop(&mut self) {
        // SAFETY: made by `Arc::into_raw` in `open`, and dropped once.
        unsafe { drop(Arc::from_raw(self.0)) };
    }
}

/// Whether FFmpeg should give up what it waits on: the player stopped.
unsafe extern "C" fn interrupted(opaque: *mut c_void) -> c_int {
    // SAFETY: `opaque` is the `Shared` the `Callback` keeps alive.
    let shared = unsafe { &*opaque.cast::<Shared>() };
    c_int::from(shared.stop.load(Ordering::Acquire))
}

/// Opens `path` with `options`, interruptible through `shared.stop`.
pub fn open(
    path: &str,
    options: Dictionary,
    shared: &Arc<Shared>,
) -> Result<Opened, ffmpeg::Error> {
    let path = CString::new(path).map_err(|_| ffmpeg::Error::InvalidData)?;
    let callback = Callback(Arc::into_raw(shared.clone()));
    unsafe {
        let mut context = ffi::avformat_alloc_context();
        if context.is_null() {
            return Err(ffmpeg::Error::Other {
                errno: libc_enomem(),
            });
        }
        (*context).interrupt_callback = ffi::AVIOInterruptCB {
            callback: Some(interrupted),
            opaque: callback.0.cast_mut().cast(),
        };
        let mut options = options.disown();
        let opened =
            ffi::avformat_open_input(&mut context, path.as_ptr(), ptr::null_mut(), &mut options);
        Dictionary::own(options);
        if opened != 0 {
            // FFmpeg freed the context on failure.
            return Err(ffmpeg::Error::from(opened));
        }
        let found = ffi::avformat_find_stream_info(context, ptr::null_mut());
        if found < 0 {
            ffi::avformat_close_input(&mut context);
            return Err(ffmpeg::Error::from(found));
        }
        Ok(Opened {
            input: Input::wrap(context),
            _callback: callback,
        })
    }
}

fn libc_enomem() -> c_int {
    12
}
