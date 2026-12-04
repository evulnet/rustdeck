//! `gif check` / `gif trim`.

use sd_render::gif::{analyze, suggest_loop, trim, GifInfo, LoopSuggestion, MAX_FRAMES};

pub fn describe(i: &GifInfo) -> String {
    format!(
        "{} frames, {}x{}, {:.1}s, {:.2} MB",
        i.frames,
        i.width,
        i.height,
        i.duration.as_secs_f64(),
        i.bytes as f64 / (1024.0 * 1024.0)
    )
}

pub fn check(bytes: &[u8]) -> Result<(GifInfo, Option<LoopSuggestion>), String> {
    let info = analyze(bytes).map_err(|e| e.to_string())?;
    if info.within_limits() {
        return Ok((info, None));
    }
    let s = suggest_loop(bytes, MAX_FRAMES).map_err(|e| e.to_string())?;
    Ok((info, Some(s)))
}

/// Trim to `range`, or to the suggested loop if `None`.
pub fn trim_to(
    bytes: &[u8],
    range: Option<(usize, usize)>,
) -> Result<(Vec<u8>, usize, usize), String> {
    let (start, end) = match range {
        Some(r) => r,
        None => {
            let s = suggest_loop(bytes, MAX_FRAMES).map_err(|e| e.to_string())?;
            (s.start, s.end)
        }
    };
    let out = trim(bytes, start, end).map_err(|e| e.to_string())?;
    Ok((out, start, end))
}
