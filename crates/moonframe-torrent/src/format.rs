//! Numbers as a torrent client shows them: binary sizes, speeds, times
//! left, ages, and tracker addresses with their passkeys hidden.

/// Bytes as `3.9 GiB`, `214 GiB`, `640 KiB`, `0 B`.
pub(crate) fn size(bytes: i64) -> String {
    const UNITS: [&str; 6] = ["B", "KiB", "MiB", "GiB", "TiB", "PiB"];
    if bytes <= 0 {
        return "0 B".to_owned();
    }
    #[allow(clippy::cast_precision_loss)]
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else if value >= 100.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// Bytes a second as `11.8 MiB/s`; nothing when still.
pub(crate) fn speed(bytes: i64) -> String {
    if bytes <= 0 {
        String::new()
    } else {
        format!("{}/s", size(bytes))
    }
}

/// Bytes a second, `0 B/s` when still: for totals in a status bar.
pub(crate) fn rate(bytes: i64) -> String {
    format!("{}/s", size(bytes.max(0)))
}

/// Seconds left as `9m`, `1h 4m`, `3d 2h`; `∞` for qBittorrent's
/// "never" (8640000) and more.
pub(crate) fn eta(seconds: i64) -> String {
    if !(0..8_640_000).contains(&seconds) {
        return "∞".to_owned();
    }
    duration(seconds)
}

/// Seconds as `42s`, `9m`, `1h 4m`, `41d 6h`.
pub(crate) fn duration(seconds: i64) -> String {
    let seconds = seconds.max(0);
    let (days, hours, minutes) = (seconds / 86_400, seconds / 3_600 % 24, seconds / 60 % 60);
    if days > 0 {
        format!("{days}d {hours}h")
    } else if seconds >= 3_600 {
        format!("{}h {minutes}m", seconds / 3_600)
    } else if seconds >= 60 {
        format!("{minutes}m")
    } else {
        format!("{seconds}s")
    }
}

/// A share ratio to two places; `∞` for qBittorrent's 9999 or more.
pub(crate) fn ratio(value: f64) -> String {
    if value >= 9999.0 {
        "∞".to_owned()
    } else {
        format!("{:.2}", value.max(0.0))
    }
}

/// A tracker's name for a sidebar: its host, without `tracker.` or
/// `announce.` in front or a port behind. Not a URL: DHT and the like.
pub(crate) fn tracker_name(url: &str) -> String {
    let Some(rest) = url.split_once("://").map(|(_, rest)| rest) else {
        return url.to_owned();
    };
    let authority = rest.split(['/', '?']).next().unwrap_or(rest);
    let host = authority.rsplit('@').next().unwrap_or(authority);
    let host = match host.split_once(']') {
        // [::1]:6969 keeps its brackets and drops the port.
        Some((address, _)) if host.starts_with('[') => &host[..=address.len()],
        _ => host.split(':').next().unwrap_or(host),
    };
    let host = host.to_ascii_lowercase();
    for prefix in ["tracker.", "announce.", "www."] {
        if let Some(stripped) = host.strip_prefix(prefix)
            && stripped.contains('.')
        {
            return stripped.to_owned();
        }
    }
    host
}

/// A tracker address safe to show: the scheme, host and path, with any
/// passkey (a long run of letters and digits in the path, or a key's
/// value in the query) replaced by dots. Private trackers put the user's
/// secret in the announce URL, and screenshots get shared.
pub(crate) fn mask_tracker(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_owned();
    };
    let (path, query) = match rest.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (rest, None),
    };
    let path: Vec<String> = path
        .split('/')
        .enumerate()
        .map(|(index, part)| {
            if index > 0 && secret(part) {
                "••••••".to_owned()
            } else {
                part.to_owned()
            }
        })
        .collect();
    let mut out = format!("{scheme}://{}", path.join("/"));
    if let Some(query) = query {
        let pairs: Vec<String> = query
            .split('&')
            .map(|pair| match pair.split_once('=') {
                Some((key, _)) => format!("{key}=••••••"),
                None => pair.to_owned(),
            })
            .collect();
        out.push('?');
        out.push_str(&pairs.join("&"));
    }
    out
}

/// A path part that may be a key: 12 or more letters, digits, `-` or `_`,
/// digits or not (base32 keys, hex keys of a–f only). `announce`,
/// `announce.php` and the like are shorter, or have a dot.
fn secret(part: &str) -> bool {
    part.len() >= 12
        && part
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// How long ago `then` was, from `now` (both Unix seconds): `just now`,
/// `5m ago`, `3d ago`; nothing for qBittorrent's "never" (-1 or 0).
pub(crate) fn ago(then: i64, now: i64) -> String {
    if then <= 0 {
        return String::new();
    }
    let elapsed = now - then;
    if elapsed < 60 {
        "just now".to_owned()
    } else {
        format!("{} ago", duration(elapsed))
    }
}

#[cfg(test)]
mod tests {
    use super::mask_tracker;

    #[test]
    fn every_key_in_a_path_is_masked() {
        for url in [
            "https://t.example/announce/ABCDEFGHIJKLMNOPQRSTUVWX",
            "https://t.example/abcdefabcdefabcd/announce",
            "https://t.example/rss/0123456789ab",
        ] {
            assert!(mask_tracker(url).contains("••••••"), "{url}");
        }
        assert_eq!(
            mask_tracker("udp://tracker.opentrackr.org:1337/announce"),
            "udp://tracker.opentrackr.org:1337/announce"
        );
        assert_eq!(
            mask_tracker("https://t.example/announce.php?passkey=abc"),
            "https://t.example/announce.php?passkey=••••••"
        );
    }
}
