//! Text subtitles through libass: FFmpeg turns every text format (SRT,
//! WebVTT, mov_text, ASS) into ASS events, and libass lays them out and
//! draws them, styled ASS included, with the file's own fonts.

#![allow(unsafe_code, reason = "libass's C API")]

use {
    super::blend::Target,
    ffmpeg_next as ffmpeg,
    std::{
        ffi::{CString, c_char, c_int, c_longlong, c_uchar, c_void},
        ptr,
    },
};

#[repr(C)]
struct AssImage {
    w: c_int,
    h: c_int,
    stride: c_int,
    bitmap: *const c_uchar,
    color: u32,
    dst_x: c_int,
    dst_y: c_int,
    next: *const AssImage,
    kind: c_int,
}

// Linked by build.rs, which finds libass with pkg-config.
unsafe extern "C" {
    fn ass_library_init() -> *mut c_void;
    fn ass_library_done(library: *mut c_void);
    fn ass_set_message_cb(
        library: *mut c_void,
        callback: Option<unsafe extern "C" fn(c_int, *const c_char, *mut c_void, *mut c_void)>,
        data: *mut c_void,
    );
    fn ass_set_extract_fonts(library: *mut c_void, extract: c_int);
    fn ass_add_font(library: *mut c_void, name: *const c_char, data: *const c_char, size: c_int);
    fn ass_renderer_init(library: *mut c_void) -> *mut c_void;
    fn ass_renderer_done(renderer: *mut c_void);
    fn ass_set_frame_size(renderer: *mut c_void, width: c_int, height: c_int);
    fn ass_set_storage_size(renderer: *mut c_void, width: c_int, height: c_int);
    fn ass_set_fonts(
        renderer: *mut c_void,
        font: *const c_char,
        family: *const c_char,
        provider: c_int,
        config: *const c_char,
        update: c_int,
    );
    fn ass_new_track(library: *mut c_void) -> *mut c_void;
    fn ass_free_track(track: *mut c_void);
    fn ass_process_codec_private(track: *mut c_void, data: *const c_char, size: c_int);
    fn ass_process_chunk(
        track: *mut c_void,
        data: *const c_char,
        size: c_int,
        start: c_longlong,
        duration: c_longlong,
    );
    fn ass_render_frame(
        renderer: *mut c_void,
        track: *mut c_void,
        now: c_longlong,
        changed: *mut c_int,
    ) -> *const AssImage;
}

const FONT_PROVIDER_AUTODETECT: c_int = 1;

/// libass's chatter goes nowhere: it names every font it picks.
unsafe extern "C" fn quiet(_: c_int, _: *const c_char, _: *mut c_void, _: *mut c_void) {}

pub struct Ass {
    library: *mut c_void,
    renderer: *mut c_void,
    track: *mut c_void,
    size: (u32, u32),
}

impl Drop for Ass {
    fn drop(&mut self) {
        unsafe {
            ass_free_track(self.track);
            ass_renderer_done(self.renderer);
            ass_library_done(self.library);
        }
    }
}

impl Ass {
    /// A track with `header` (the ASS header FFmpeg made for a text
    /// format, or the file's own), and the fonts `input` carries as
    /// Matroska attachments.
    pub fn new(input: &ffmpeg::format::context::Input, header: &[u8]) -> Result<Self, String> {
        unsafe {
            let library = ass_library_init();
            if library.is_null() {
                return Err("libass did not start".into());
            }
            ass_set_message_cb(library, Some(quiet), ptr::null_mut());
            ass_set_extract_fonts(library, 1);
            for attachment in input.streams() {
                if attachment.parameters().medium() != ffmpeg::media::Type::Attachment {
                    continue;
                }
                let raw = &*attachment.parameters().as_ptr();
                if raw.extradata.is_null() || raw.extradata_size <= 0 {
                    continue;
                }
                let name = attachment
                    .metadata()
                    .get("filename")
                    .unwrap_or("font")
                    .to_owned();
                let name = CString::new(name).unwrap_or_default();
                ass_add_font(
                    library,
                    name.as_ptr(),
                    raw.extradata.cast(),
                    raw.extradata_size,
                );
            }
            let renderer = ass_renderer_init(library);
            let track = ass_new_track(library);
            if renderer.is_null() || track.is_null() {
                ass_library_done(library);
                return Err("libass did not start".into());
            }
            ass_set_fonts(
                renderer,
                ptr::null(),
                c"sans-serif".as_ptr(),
                FONT_PROVIDER_AUTODETECT,
                ptr::null(),
                1,
            );
            if !header.is_empty() {
                ass_process_codec_private(track, header.as_ptr().cast(), header.len() as c_int);
            }
            Ok(Self {
                library,
                renderer,
                track,
                size: (0, 0),
            })
        }
    }

    /// One event line, as FFmpeg gives them, shown from `start` for
    /// `duration` milliseconds. libass drops one it has already.
    pub fn event(&mut self, line: &str, start: i64, duration: i64) {
        unsafe {
            ass_process_chunk(
                self.track,
                line.as_ptr().cast(),
                line.len() as c_int,
                start,
                duration,
            );
        }
    }

    /// Draws what shows at `seconds`.
    pub fn draw(&mut self, target: &mut Target<'_>, seconds: f64) {
        let size = (target.info.width, target.info.height);
        if self.size != size {
            self.size = size;
            let (width, height) = (size.0 as c_int, size.1 as c_int);
            unsafe {
                ass_set_frame_size(self.renderer, width, height);
                ass_set_storage_size(self.renderer, width, height);
            }
        }
        let mut changed = 0;
        let now = (seconds * 1000.) as c_longlong;
        let mut image = unsafe { ass_render_frame(self.renderer, self.track, now, &mut changed) };
        while let Some(piece) = unsafe { image.as_ref() } {
            let [red, green, blue, transparency] = piece.color.to_be_bytes();
            let opacity = f32::from(255 - transparency) / 255.;
            let samples = target.samples([red, green, blue]);
            let stride = piece.stride as usize;
            target.blend(
                (i64::from(piece.dst_x), i64::from(piece.dst_y)),
                (i64::from(piece.w), i64::from(piece.h)),
                |x, y| {
                    let at = y as usize * stride + x as usize;
                    let alpha = unsafe { *piece.bitmap.add(at) };
                    (f32::from(alpha) / 255. * opacity, samples)
                },
            );
            image = piece.next;
        }
    }
}
