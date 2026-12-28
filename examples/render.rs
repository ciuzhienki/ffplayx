//! Renders what a visual draws for a PCM file, as a binary PPM on stdout: by default what `ffplay -showmode rdft` draws.
//!
//! Usage: `render <pcm> <width> <height> [start-seconds] [visual]`, where `<pcm>` is 44.1 kHz stereo s16le, for example from `ffmpeg -i in.m4a -af aformat=sample_rates=44100:channel_layouts=stereo -f s16le out.pcm`, and `<visual>` is `spectrogram`, `reassigned`, `stereo`, `chroma`, `envelope`, `bars`, `persistence`, `vectorscope`, or `waves`. The picture is what shows after as many columns as the width, one every 20 ms, and a picture that a visual draws smaller is as it draws it.

use std::io::{self, Write};
use std::process::ExitCode;

use ffplayx::viz::{
    Bars, Chroma, Envelope, Frame, Persistence, Rdft, Reassigned, Samples, Stereo, Vectorscope,
    Visualizer, Waves,
};

const SAMPLE_RATE: f32 = 44100.0;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("E render: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [path, width, height, rest @ ..] = args.as_slice() else {
        return Err("usage: render <pcm> <width> <height> [start-seconds] [visual]".into());
    };
    let width: u32 = width
        .parse()
        .map_err(|_| format!("invalid width '{width}'"))?;
    let height: u32 = height
        .parse()
        .map_err(|_| format!("invalid height '{height}'"))?;
    let start: f64 = match rest.first() {
        Some(s) => s.parse().map_err(|_| format!("invalid start '{s}'"))?,
        None => 0.0,
    };
    let mut visual: Box<dyn Visualizer> = match rest.get(1).map(String::as_str) {
        None | Some("spectrogram") => Box::new(Rdft::new()),
        Some("reassigned") => Box::new(Reassigned::new()),
        Some("stereo") => Box::new(Stereo::new()),
        Some("chroma") => Box::new(Chroma::new()),
        Some("envelope") => Box::new(Envelope::new()),
        Some("bars") => Box::new(Bars::new()),
        Some("persistence") => Box::new(Persistence::new()),
        Some("vectorscope") => Box::new(Vectorscope::new()),
        Some("waves") => Box::new(Waves::new()),
        Some(other) => return Err(format!("unknown visual '{other}'")),
    };
    // As in a full screen of this size, where the player sizes the analysis by the screen.
    visual.set_reference_height(Some(height));
    let (width, height) = visual.frame_size(width, height);

    let bytes = std::fs::read(path).map_err(|err| format!("read `{path}`: {err}"))?;
    let (left, right): (Vec<f32>, Vec<f32>) = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|f| {
            let l = i16::from_le_bytes([f[0], f[1]]);
            let r = i16::from_le_bytes([f[2], f[3]]);
            (f32::from(l) / 32768.0, f32::from(r) / 32768.0)
        })
        .unzip();

    let mut frame = Frame::new(width, height);
    let window = visual.window_len(width, height, SAMPLE_RATE);
    for column in 0..width {
        let t = start + f64::from(column) * Rdft::DEFAULT_PERIOD;
        let end = ((t * f64::from(SAMPLE_RATE)) as usize).min(left.len());
        let begin = end.saturating_sub(window);
        let (Some(left), Some(right)) = (left.get(begin..end), right.get(begin..end)) else {
            continue;
        };
        let samples = Samples {
            left,
            right,
            sample_rate: SAMPLE_RATE,
        };
        visual.draw(samples, Rdft::DEFAULT_PERIOD, &mut frame);
    }

    let mut out = io::BufWriter::new(io::stdout().lock());
    let write = |out: &mut io::BufWriter<_>| -> io::Result<()> {
        write!(out, "P6\n{width} {height}\n255\n")?;
        for rgba in frame.pixels().as_chunks::<4>().0 {
            out.write_all(&rgba[..3])?;
        }
        out.flush()
    };
    write(&mut out).map_err(|err| format!("write image: {err}"))
}
