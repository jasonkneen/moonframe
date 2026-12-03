//! What a file holds: its length, picture size and rate, and whether it has
//! picture and sound. The keys are `moonframe_edit::Media`'s, so an app
//! copies them into its document as they are.

use {
    ffmpeg_next::{self as ffmpeg, media::Type},
    serde_json::{Value, json},
};

pub fn probe(path: &str) -> Result<Value, String> {
    let input = ffmpeg::format::input(&path).map_err(|error| format!("{path}: {error}"))?;
    let duration = (input.duration() > 0)
        .then(|| input.duration() as f64 / f64::from(ffmpeg::ffi::AV_TIME_BASE));
    let mut found = json!({
        "duration": duration,
        "video": false,
        "audio": false,
    });
    if let Some(stream) = input.streams().best(Type::Video) {
        let rate = [stream.avg_frame_rate(), stream.rate()]
            .into_iter()
            .map(f64::from)
            .find(|rate| rate.is_finite() && *rate > 0.);
        if let Ok(decoder) = ffmpeg::codec::context::Context::from_parameters(stream.parameters())
            .and_then(|context| context.decoder().video())
        {
            found["video"] = json!(true);
            found["width"] = json!(decoder.width());
            found["height"] = json!(decoder.height());
            found["fps"] = json!(rate.map(|rate| (rate * 1000.).round() / 1000.));
            found["video_codec"] = json!(codec_name(decoder.id()));
        }
    }
    if let Some(stream) = input.streams().best(Type::Audio)
        && let Ok(decoder) = ffmpeg::codec::context::Context::from_parameters(stream.parameters())
            .and_then(|context| context.decoder().audio())
    {
        found["audio"] = json!(true);
        found["sample_rate"] = json!(decoder.rate());
        found["channels"] = json!(decoder.channels());
        found["audio_codec"] = json!(codec_name(decoder.id()));
    }
    if found["video"] == json!(false) && found["audio"] == json!(false) {
        return Err(format!("{path}: no picture or sound"));
    }
    Ok(found)
}

fn codec_name(id: ffmpeg::codec::Id) -> String {
    format!("{id:?}").to_lowercase()
}
