//! Writes made-up music that is mastered too loud, to look at the visuals with by eye: 30 seconds of 44.1 kHz stereo f32le on stdout, the same sound that the tests use.
//!
//! Usage: `cargo run --release --example clipped | ffmpeg -f f32le -ar 44100 -ac 2 -i - target/clipped.flac`

use std::io::{self, BufWriter, Write};

#[path = "../src/viz/clipped.rs"]
mod clipped;

fn main() -> io::Result<()> {
    let [left, right] = clipped::clipped_master(44_100.0, 30.0);
    let mut out = BufWriter::new(io::stdout().lock());
    for (l, r) in left.iter().zip(&right) {
        out.write_all(&l.to_le_bytes())?;
        out.write_all(&r.to_le_bytes())?;
    }
    out.flush()
}
