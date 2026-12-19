//! Video conversion for playback and scrubbing. Each decoder owns its context and output frame.

use ffmpeg::format::Pixel;
use ffmpeg::frame::Video;
use ffmpeg::software::scaling::{Context, Flags};
use ffmpeg_next as ffmpeg;

type Format = (Pixel, u32, u32);

struct Conversion {
    input: Format,
    output: Format,
    context: Context,
    frame: Video,
}

pub(super) struct VideoScaler {
    flags: Flags,
    conversion: Option<Conversion>,
}

impl VideoScaler {
    pub fn new(flags: Flags) -> Self {
        Self {
            flags,
            conversion: None,
        }
    }

    /// The caller packs the converted pixels before the next frame reuses their storage.
    pub fn convert(&mut self, src: &Video, output: Format) -> Option<&Video> {
        let input = (src.format(), src.width(), src.height());
        if self
            .conversion
            .as_ref()
            .is_none_or(|c| c.input != input || c.output != output)
        {
            let context = Context::get(
                input.0, input.1, input.2, output.0, output.1, output.2, self.flags,
            )
            .ok()?;
            self.conversion = Some(Conversion {
                input,
                output,
                context,
                frame: Video::empty(),
            });
        }
        let c = self.conversion.as_mut()?;
        c.context.run(src, &mut c.frame).ok()?;
        Some(&c.frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversion_reuses_pixels_until_the_source_or_target_changes() {
        let mut scaler = VideoScaler::new(Flags::BILINEAR);
        let mut src = Video::new(Pixel::RGBA, 32, 32);
        let target = (Pixel::BGRA, 16, 16);
        src.data_mut(0).fill(10);
        let first = scaler.convert(&src, target).unwrap();
        assert_eq!(first.data(0)[0], 10);
        let pixels = first.data(0).as_ptr();
        src.data_mut(0).fill(50);
        let next = scaler.convert(&src, target).unwrap();
        assert_eq!(next.data(0).as_ptr(), pixels);
        assert_eq!(next.data(0)[0], 50);

        for (format, width) in [(Pixel::RGB24, 32), (Pixel::RGB24, 64)] {
            let mut changed = Video::new(format, width, 32);
            changed.data_mut(0).fill(100);
            assert_eq!(scaler.convert(&changed, target).unwrap().data(0)[0], 100);
        }
        let yuv = scaler.convert(&src, (Pixel::YUV420P, 24, 16)).unwrap();
        assert_eq!(
            (yuv.format(), yuv.width(), yuv.height()),
            (Pixel::YUV420P, 24, 16)
        );
    }
}
