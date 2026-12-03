//! Saves the newest frame in the `matinee` ring as a PPM picture, made
//! from its luma and chroma by the sums `ui.video`'s shader uses: what the
//! window shows, for tests and screenshots where a capture can't reach the
//! native video layer.
//!
//! `grab OUT.ppm`

#![allow(unsafe_code, reason = "reading the ring's slot, as `ui.video` does")]

use {moonframe_frames::Reader, std::io::Write};

fn main() -> Result<(), String> {
    let out = std::env::args().nth(1).ok_or("usage: grab OUT.ppm")?;
    let reader = Reader::open("matinee").map_err(|error| format!("no ring: {error}"))?;
    let picture = reader
        .read(reader.latest(), |info, pixels, bytes| {
            let bytes = unsafe { std::slice::from_raw_parts(pixels, bytes) }.to_vec();
            (*info, bytes)
        })
        .ok_or("the frame was overwritten; try again")?;
    let (info, bytes) = picture;
    if !info.format.planar() {
        return Err(format!("a {} frame, not video", info.format.name()));
    }
    let (width, height) = (info.width as usize, info.height as usize);
    let (stride, size) = (info.stride as usize, info.format.bytes_per_pixel());
    let sample = |at: usize| match size {
        1 => f32::from(bytes[at]) / 255.,
        _ => f32::from(u16::from_le_bytes([bytes[at], bytes[at + 1]])) / 65535.,
    };
    let transform = info.yuv.transform(info.format);
    let mut file = std::fs::File::create(&out).map_err(|error| error.to_string())?;
    write!(file, "P6\n{width} {height}\n255\n").map_err(|error| error.to_string())?;
    let mut rgb = Vec::with_capacity(width * height * 3);
    for y in 0..height {
        let chroma = (height + y / 2) * stride;
        for x in 0..width {
            let pair = chroma + x / 2 * 2 * size;
            let color = transform.rgb(
                sample(y * stride + x * size),
                sample(pair),
                sample(pair + size),
            );
            rgb.extend(color.map(|value| (value.clamp(0., 1.) * 255.).round() as u8));
        }
    }
    file.write_all(&rgb).map_err(|error| error.to_string())?;
    eprintln!(
        "frame {} {}x{} {} {:?} full range {}",
        info.number,
        width,
        height,
        info.format.name(),
        info.yuv.matrix,
        info.yuv.full_range
    );
    Ok(())
}
