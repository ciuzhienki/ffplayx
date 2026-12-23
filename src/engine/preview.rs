//! On-demand key frame video thumbnail decoder for timeline scrubbing previews, completely independent of the main playback decoder so scrubbing never disturbs live playback.

use std::sync::{Mutex, mpsc};
use std::thread::{self, JoinHandle};

use ffmpeg::format::Pixel;
use ffmpeg::software::scaling::Flags;
use ffmpeg::{Packet, frame};
use ffmpeg_next as ffmpeg;

use super::media::{read_only, seek_input, start_of};
use super::payload::append_pixels;
use super::scale::VideoScaler;
use super::shape::{Colors, Shape, picture_stream, turned};
use crate::noted::OrNote;

/// The largest width and height of a preview, in CSS pixels.
const BOUNDS: (u32, u32) = (224, 126);

struct Session {
    source: String,
    input: ffmpeg::format::context::Input,
    start: f64,
    stream_index: usize,
    shape: Shape,
    decoder: ffmpeg::decoder::Video,
    scaler: VideoScaler,
}

enum PreviewCmd {
    Render {
        source: String,
        seconds: f64,
        reply: mpsc::SyncSender<Option<Vec<u8>>>,
    },
    Clear,
    Shutdown,
}

pub(crate) struct Previewer {
    tx: Mutex<mpsc::Sender<PreviewCmd>>,
    worker: Option<JoinHandle<()>>,
}

impl Previewer {
    pub(crate) fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("ffplayx-preview".into())
            .spawn(move || run_worker(rx))
            .ok();
        Self {
            tx: Mutex::new(tx),
            worker,
        }
    }

    pub(crate) fn clear(&self) {
        if let Ok(tx) = self.tx.lock() {
            tx.send(PreviewCmd::Clear).or_note("clear the previews");
        }
    }

    pub(crate) fn render_bmp(&self, source: &str, seconds: f64) -> Option<Vec<u8>> {
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        {
            let tx = self.tx.lock().ok()?;
            tx.send(PreviewCmd::Render {
                source: source.to_string(),
                seconds: seconds.max(0.0),
                reply: reply_tx,
            })
            .ok()?;
        }
        reply_rx.recv().ok().flatten()
    }
}

impl Drop for Previewer {
    fn drop(&mut self) {
        if let Ok(tx) = self.tx.lock() {
            tx.send(PreviewCmd::Shutdown).or_note("stop the previews");
        }
        if let Some(handle) = self.worker.take() {
            handle
                .join()
                .or_note("join the preview thread, which panicked");
        }
    }
}

fn run_worker(rx: mpsc::Receiver<PreviewCmd>) {
    let mut session: Option<Session> = None;
    while let Ok(mut cmd) = rx.recv() {
        // Coalesce burst scrub requests so fast dragging always decodes the latest timestamp.
        while let Ok(next) = rx.try_recv() {
            if let PreviewCmd::Render { reply, .. } = cmd {
                reply.send(None).or_note("pass over a preview");
            }
            cmd = next;
        }
        match cmd {
            PreviewCmd::Clear => session = None,
            PreviewCmd::Shutdown => break,
            PreviewCmd::Render {
                source,
                seconds,
                reply,
            } => {
                let reopen = session.as_ref().is_none_or(|s| s.source != source);
                if reopen {
                    session = open_session(&source);
                }
                let bytes = session.as_mut().and_then(|s| decode_at(s, seconds));
                reply.send(bytes).or_note("hand over a preview");
            }
        }
    }
}

fn open_session(source: &str) -> Option<Session> {
    // A preview is a nicety: when it cannot open, scrubbing goes on without pictures.
    let mut input = match super::problems::open_input_alone(source) {
        Ok(input) => input,
        Err(err) => {
            eprintln!("W engine: no previews of {source}: {err:?}");
            return None;
        }
    };
    let stream = picture_stream(&input)?;
    let (stream_index, shape) = (stream.index(), Shape::of(&stream));
    let ctx = ffmpeg::codec::context::Context::from_parameters(stream.parameters()).ok()?;
    let decoder = ctx.decoder().video().ok()?;
    if decoder.width() == 0 || decoder.height() == 0 {
        return None;
    }
    read_only(&mut input, |index| index == stream_index);
    Some(Session {
        source: source.to_string(),
        start: start_of(&input),
        input,
        stream_index,
        shape,
        decoder,
        scaler: VideoScaler::new(Flags::BILINEAR),
    })
}

fn decode_at(session: &mut Session, seconds: f64) -> Option<Vec<u8>> {
    seek_input(&mut session.input, session.start, seconds).ok()?;
    session.decoder.flush();

    let mut packet = Packet::empty();
    let mut decoded = frame::Video::empty();
    for _ in 0..256 {
        if packet.read(&mut session.input).is_err() {
            break;
        }
        if packet.stream() != session.stream_index {
            continue;
        }
        if session.decoder.send_packet(&packet).is_err() {
            continue;
        }
        if session.decoder.receive_frame(&mut decoded).is_ok() {
            return scale_to_bmp(session, &decoded);
        }
    }
    session.decoder.send_eof().ok()?;
    if session.decoder.receive_frame(&mut decoded).is_ok() {
        return scale_to_bmp(session, &decoded);
    }
    None
}

fn scale_to_bmp(session: &mut Session, src: &frame::Video) -> Option<Vec<u8>> {
    let shape = session.shape;
    let size = shape.scaled(src.width(), src.height(), BOUNDS);
    let format = (Pixel::BGRA, size.0, size.1);
    let bgra = session.scaler.convert(src, format, Colors::of(src))?;
    let mut bmp = bmp_header(turned(size, shape.turns));
    append_pixels(&mut bmp, bgra, size, shape.turns);
    Some(bmp)
}

/// Starts a BMP file of `width` by `height` pixels, 4 bytes each, with room for them.
fn bmp_header((width, height): (u32, u32)) -> Vec<u8> {
    let pixel_bytes = 4 * width as usize * height as usize;
    let file_size = 54 + pixel_bytes;
    let mut out = Vec::with_capacity(file_size);
    // BITMAPFILEHEADER (14 bytes)
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&(file_size as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&54u32.to_le_bytes());
    // BITMAPINFOHEADER (40 bytes); negative height stores rows top-down.
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(width as i32).to_le_bytes());
    out.extend_from_slice(&(-(height as i32)).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(pixel_bytes as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bmp_header_encodes_dimensions_and_size() {
        let bmp = bmp_header((4, 2));
        assert_eq!(&bmp[0..2], b"BM");
        assert_eq!(bmp.len(), 54);
        assert_eq!(u32::from_le_bytes(bmp[2..6].try_into().unwrap()), 54 + 32);
        assert_eq!(i32::from_le_bytes(bmp[18..22].try_into().unwrap()), 4);
        assert_eq!(i32::from_le_bytes(bmp[22..26].try_into().unwrap()), -2);
    }
}
