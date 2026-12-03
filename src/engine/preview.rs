//! On-demand key frame video thumbnail decoder for timeline scrubbing previews, completely
//! independent of the main playback decoder so scrubbing never disturbs live playback.

use std::sync::{Mutex, mpsc};
use std::thread::{self, JoinHandle};

use ffmpeg::format::Pixel;
use ffmpeg::format::stream::Disposition;
use ffmpeg::media::Type;
use ffmpeg::software::scaling::{Context as Scaler, Flags};
use ffmpeg::{Packet, frame};
use ffmpeg_next as ffmpeg;

use super::payload::fit_size;
use crate::noted::OrNote;

/// Maximum preview thumbnail dimensions in CSS pixels.
const MAX_W: u32 = 224;
const MAX_H: u32 = 126;

struct Session {
    source: String,
    input: ffmpeg::format::context::Input,
    stream_index: usize,
    decoder: ffmpeg::decoder::Video,
    scaler: Option<(u32, u32, Scaler)>,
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

/// Decodes single video frames at arbitrary timestamps on a dedicated worker thread.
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

    /// Decodes a thumbnail frame for `source` near `seconds` and returns a 32-bit BMP image.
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
    let input = match super::problems::open_input_alone(source) {
        Ok(input) => input,
        Err(err) => {
            eprintln!("W engine: no previews of {source}: {err:?}");
            return None;
        }
    };
    let stream = input.streams().find(|s| {
        s.parameters().medium() == Type::Video
            && !s.disposition().contains(Disposition::ATTACHED_PIC)
    })?;
    let stream_index = stream.index();
    let ctx = ffmpeg::codec::context::Context::from_parameters(stream.parameters()).ok()?;
    let decoder = ctx.decoder().video().ok()?;
    if decoder.width() == 0 || decoder.height() == 0 {
        return None;
    }
    Some(Session {
        source: source.to_string(),
        input,
        stream_index,
        decoder,
        scaler: None,
    })
}

fn decode_at(session: &mut Session, seconds: f64) -> Option<Vec<u8>> {
    let ts = (seconds * f64::from(ffmpeg::ffi::AV_TIME_BASE)) as i64;
    if session.input.seek(ts, ..ts).is_err() {
        session.input.seek(ts, ts..).ok()?;
    }
    session.decoder.flush();

    let mut packet = Packet::empty();
    let mut decoded = frame::Video::empty();
    // Read up to 256 packets to reach a decoded frame after the key frame seek.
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
    let (dst_w, dst_h) = fit_size(src.width(), src.height(), MAX_W, MAX_H);
    let need_scaler = session
        .scaler
        .as_ref()
        .is_none_or(|(w, h, _)| *w != dst_w || *h != dst_h);
    if need_scaler {
        let scaler = Scaler::get(
            src.format(),
            src.width(),
            src.height(),
            Pixel::BGRA,
            dst_w,
            dst_h,
            Flags::BILINEAR,
        )
        .ok()?;
        session.scaler = Some((dst_w, dst_h, scaler));
    }
    let (_, _, scaler) = session.scaler.as_mut()?;
    let mut bgra = frame::Video::empty();
    scaler.run(src, &mut bgra).ok()?;
    let stride = bgra.stride(0);
    let row_bytes = (dst_w as usize) * 4;
    let data = bgra.data(0);
    Some(encode_bmp_bgra(dst_w, dst_h, stride, data, row_bytes))
}

/// Encodes packed BGRA rows into a top-down 32-bit BMP image with a 54-byte header.
fn encode_bmp_bgra(
    width: u32,
    height: u32,
    stride: usize,
    data: &[u8],
    row_bytes: usize,
) -> Vec<u8> {
    let pixel_bytes = row_bytes * (height as usize);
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
    for y in 0..(height as usize) {
        let start = y * stride;
        match data.get(start..start + row_bytes) {
            Some(row) => out.extend_from_slice(row),
            None => out.resize(out.len() + row_bytes, 0),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bmp_header_encodes_dimensions_and_size() {
        let pixels = vec![0u8; 4 * 2 * 4];
        let bmp = encode_bmp_bgra(4, 2, 16, &pixels, 16);
        assert_eq!(&bmp[0..2], b"BM");
        assert_eq!(bmp.len(), 54 + 32);
        assert_eq!(i32::from_le_bytes(bmp[18..22].try_into().unwrap()), 4);
        assert_eq!(i32::from_le_bytes(bmp[22..26].try_into().unwrap()), -2);
    }
}
