//! Video conversion for playback and scrubbing. Each decoder owns its context and output frame.

use ffmpeg::ffi;
use ffmpeg::format::Pixel;
use ffmpeg::frame::Video;
use ffmpeg::software::scaling::{Context, Flags};
use ffmpeg_next as ffmpeg;

use super::shape::{Colors, is_rgb};

type Format = (Pixel, u32, u32);

struct Conversion {
    input: Format,
    output: Format,
    colors: Colors,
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

    /// Converts `src`, whose numbers mean `colors`. The caller packs the converted pixels before the next frame reuses their storage.
    pub fn convert(&mut self, src: &Video, output: Format, colors: Colors) -> Option<&Video> {
        let input = (src.format(), src.width(), src.height());
        if self
            .conversion
            .as_ref()
            .is_none_or(|c| (c.input, c.output, c.colors) != (input, output, colors))
        {
            let mut context = Context::get(
                input.0, input.1, input.2, output.0, output.1, output.2, self.flags,
            )
            .ok()?;
            if is_rgb(output.0) && !colors.rgb {
                set_colors(&mut context, colors);
            }
            self.conversion = Some(Conversion {
                input,
                output,
                colors,
                context,
                frame: Video::empty(),
            });
        }
        let c = self.conversion.as_mut()?;
        c.context.run(src, &mut c.frame).ok()?;
        Some(&c.frame)
    }
}

/// Makes RGB of brightness and color by the matrix and the range of the source, for which FFmpeg assumes BT.601 and 16 to 235.
fn set_colors(context: &mut Context, colors: Colors) {
    let matrix = if colors.bt709 {
        ffi::SWS_CS_ITU709
    } else {
        ffi::SWS_CS_ITU601
    };
    let one = 1 << 16;
    // SAFETY: the context is open, and its tables are static. A context that takes no such details keeps its own.
    unsafe {
        let table = ffi::sws_getCoefficients(matrix);
        ffi::sws_setColorspaceDetails(
            context.as_mut_ptr(),
            table,
            i32::from(colors.full),
            table,
            0,
            0,
            one,
            one,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RGB: Colors = Colors {
        bt709: false,
        full: false,
        rgb: true,
    };

    #[test]
    fn conversion_reuses_pixels_until_the_source_or_target_changes() {
        let mut scaler = VideoScaler::new(Flags::BILINEAR);
        let mut src = Video::new(Pixel::RGBA, 32, 32);
        let target = (Pixel::BGRA, 16, 16);
        src.data_mut(0).fill(10);
        let first = scaler.convert(&src, target, RGB).unwrap();
        assert_eq!(first.data(0)[0], 10);
        let pixels = first.data(0).as_ptr();
        src.data_mut(0).fill(50);
        let next = scaler.convert(&src, target, RGB).unwrap();
        assert_eq!(next.data(0).as_ptr(), pixels);
        assert_eq!(next.data(0)[0], 50);

        for (format, width) in [(Pixel::RGB24, 32), (Pixel::RGB24, 64)] {
            let mut changed = Video::new(format, width, 32);
            changed.data_mut(0).fill(100);
            let changed = scaler.convert(&changed, target, RGB).unwrap();
            assert_eq!(changed.data(0)[0], 100);
        }
        let yuv = scaler.convert(&src, (Pixel::YUV420P, 24, 16), RGB).unwrap();
        assert_eq!(
            (yuv.format(), yuv.width(), yuv.height()),
            (Pixel::YUV420P, 24, 16)
        );
    }

    #[test]
    fn colors_follow_the_matrix_and_the_range_of_the_source() {
        let mut scaler = VideoScaler::new(Flags::BILINEAR);
        let mut convert = |yuv: [u8; 3], bt709, full| {
            let mut src = Video::new(Pixel::YUV420P, 32, 32);
            for (plane, value) in yuv.into_iter().enumerate() {
                src.data_mut(plane).fill(value);
            }
            let colors = Colors {
                bt709,
                full,
                rgb: false,
            };
            let rgba = scaler.convert(&src, (Pixel::RGBA, 32, 32), colors).unwrap();
            [rgba.data(0)[0], rgba.data(0)[1], rgba.data(0)[2]]
        };
        let near = |rgb: [u8; 3], wanted: [u8; 3]| {
            let far = |(a, b): (u8, u8)| a.abs_diff(b) > 4;
            assert!(!rgb.into_iter().zip(wanted).any(far), "{rgb:?} {wanted:?}");
        };
        // Pure red by each matrix and range.
        near(convert([81, 90, 240], false, false), [255, 0, 0]);
        near(convert([63, 102, 240], true, false), [255, 0, 0]);
        near(convert([76, 85, 255], false, true), [255, 0, 0]);
        near(convert([54, 99, 255], true, true), [255, 0, 0]);
        // The darkest and the brightest gray.
        near(convert([16, 128, 128], true, false), [0; 3]);
        near(convert([16, 128, 128], true, true), [16; 3]);
        near(convert([235, 128, 128], true, false), [255; 3]);
    }
}
