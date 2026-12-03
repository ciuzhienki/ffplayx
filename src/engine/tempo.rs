//! FFmpeg audio filter graph for sample-rate conversion, channel mixing, and pitch-preserving
//! playback speed (`atempo`).

use ffmpeg::format::Sample;
use ffmpeg::{ChannelLayout, filter, frame};
use ffmpeg_next as ffmpeg;

/// Converts decoded audio frames into interleaved stereo `f32` samples at `out_rate` and
/// `speed`.
pub(crate) struct AudioFilter {
    graph: filter::Graph,
    in_rate: u32,
    in_format: Sample,
    in_layout: ChannelLayout,
    in_channels: u16,
    out_rate: u32,
    speed: f64,
}

impl AudioFilter {
    /// Builds a filter graph from the input stream parameters to stereo `f32` at `out_rate`.
    pub(crate) fn new(
        in_rate: u32,
        in_format: Sample,
        in_layout: ChannelLayout,
        in_channels: u16,
        out_rate: u32,
        speed: f64,
    ) -> Result<Self, String> {
        let mut graph = filter::Graph::new();
        let layout_str = if in_layout.is_empty() || in_layout.bits() == 0 {
            let default = ChannelLayout::default(i32::from(in_channels.max(1)));
            if default.bits() != 0 {
                format!("0x{:x}", default.bits())
            } else {
                format!("{}c", in_channels.max(1))
            }
        } else {
            format!("0x{:x}", in_layout.bits())
        };
        let args = format!(
            "time_base=1/{in_rate}:sample_rate={in_rate}:sample_fmt={}:channel_layout={layout_str}",
            in_format.name(),
        );
        let abuffer = filter::find("abuffer").ok_or("missing ffmpeg abuffer filter")?;
        let abuffersink = filter::find("abuffersink").ok_or("missing ffmpeg abuffersink filter")?;
        graph
            .add(&abuffer, "in", &args)
            .map_err(|err| format!("abuffer({args}): {err}"))?;
        graph
            .add(&abuffersink, "out", "")
            .map_err(|err| format!("abuffersink: {err}"))?;

        let spec = filter_spec(out_rate, speed);
        graph
            .output("in", 0)
            .and_then(|p| p.input("out", 0))
            .and_then(|p| p.parse(&spec))
            .map_err(|err| format!("filter graph({spec}): {err}"))?;
        graph
            .validate()
            .map_err(|err| format!("validate filter graph: {err}"))?;

        Ok(Self {
            graph,
            in_rate,
            in_format,
            in_layout,
            in_channels,
            out_rate,
            speed,
        })
    }

    pub(crate) fn matches(
        &self,
        rate: u32,
        format: Sample,
        layout: ChannelLayout,
        channels: u16,
        speed: f64,
    ) -> bool {
        self.in_rate == rate
            && self.in_format == format
            && self.in_layout == layout
            && self.in_channels == channels
            && (self.speed - speed).abs() < 1e-4
    }

    pub(crate) fn out_rate(&self) -> u32 {
        self.out_rate
    }

    /// Feeds `input` into the graph and appends any ready interleaved stereo `f32` samples to `out`.
    pub(crate) fn process(
        &mut self,
        input: &frame::Audio,
        out: &mut Vec<f32>,
    ) -> Result<(), String> {
        self.graph
            .get("in")
            .ok_or("missing filter input")?
            .source()
            .add(input)
            .map_err(|err| format!("filter push: {err}"))?;
        self.drain(out)
    }

    /// Flushes remaining buffered samples at EOF.
    pub(crate) fn flush(&mut self, out: &mut Vec<f32>) -> Result<(), String> {
        self.graph
            .get("in")
            .ok_or("missing filter input")?
            .source()
            .flush()
            .map_err(|err| format!("filter flush: {err}"))?;
        self.drain(out)
    }

    fn drain(&mut self, out: &mut Vec<f32>) -> Result<(), String> {
        let mut sink = self.graph.get("out").ok_or("missing filter sink")?;
        let mut sink = sink.sink();
        let mut filtered = frame::Audio::empty();
        loop {
            match sink.frame(&mut filtered) {
                Ok(()) => {
                    let frames = filtered.samples();
                    if frames == 0 {
                        continue;
                    }
                    // `aformat=sample_fmts=flt:channel_layouts=stereo` yields packed f32 stereo.
                    let bytes = filtered.data(0);
                    let floats = frames * 2;
                    let byte_len = (floats * 4).min(bytes.len());
                    for &chunk in bytes.get(..byte_len).unwrap_or_default().as_chunks::<4>().0 {
                        out.push(f32::from_le_bytes(chunk));
                    }
                }
                Err(ffmpeg::Error::Eof) => break,
                Err(ffmpeg::Error::Other { errno }) if errno == ffmpeg::error::EAGAIN => break,
                Err(err) => return Err(format!("filter pull: {err}")),
            }
        }
        Ok(())
    }
}

/// Builds the `atempo` chain and `aformat` specification for `out_rate` and `speed`.
fn filter_spec(out_rate: u32, speed: f64) -> String {
    let mut parts = Vec::new();
    let mut remaining = speed.clamp(0.1, 16.0);
    if (remaining - 1.0).abs() >= 1e-4 {
        while remaining < 0.5 {
            parts.push("atempo=0.5".to_string());
            remaining *= 2.0;
        }
        parts.push(format!("atempo={remaining:.6}"));
    }
    parts.push(format!(
        "aformat=sample_fmts=flt:channel_layouts=stereo:sample_rates={out_rate}"
    ));
    parts.join(",")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atempo_chain_stays_within_ffmpeg_bounds() {
        assert_eq!(
            filter_spec(48_000, 1.0),
            "aformat=sample_fmts=flt:channel_layouts=stereo:sample_rates=48000"
        );
        let slow = filter_spec(44_100, 0.1);
        assert!(slow.starts_with("atempo=0.5,atempo=0.5,atempo=0.5,atempo=0.800000,"));
        let fast = filter_spec(44_100, 16.0);
        assert!(fast.starts_with("atempo=16.000000,"));
    }
}
