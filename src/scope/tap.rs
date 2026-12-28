use wasm_bindgen::JsValue;

use crate::noted::OrNote;
use web_sys::{
    AnalyserNode, AudioContext, AudioContextState, ChannelCountMode, ChannelInterpretation,
    HtmlMediaElement, MediaElementAudioSourceNode,
};

/// Web Audio caps `AnalyserNode.fftSize` to this range.
const MIN_WINDOW: usize = 32;
pub(super) const MAX_WINDOW: usize = 32768;

/// Routes a media element through Web Audio and exposes its recent stereo samples.
pub(crate) struct Tap {
    context: AudioContext,
    analysers: [AnalyserNode; 2],
    // The browser allows one source node per element for the element's whole lifetime.
    _source: MediaElementAudioSourceNode,
}

impl Tap {
    pub(crate) fn new(media: &HtmlMediaElement) -> Result<Self, JsValue> {
        // Keep the device rate. Visualizers adapt to any rate, so this does not depend on each browser converting a media element into a context at another rate.
        let context = AudioContext::new()?;
        let source = context.create_media_element_source(media)?;
        source.connect_with_audio_node(&context.destination())?;

        // A splitter puts mono on channel 0 only. Expanding to stereo first gives L = R, which is how FFplay shows a mono stream, and mixes surround down to stereo.
        let stereo = context.create_gain()?;
        stereo.set_channel_count(2);
        stereo.set_channel_count_mode(ChannelCountMode::Explicit);
        stereo.set_channel_interpretation(ChannelInterpretation::Speakers);
        source.connect_with_audio_node(&stereo)?;

        let splitter = context.create_channel_splitter_with_number_of_outputs(2)?;
        stereo.connect_with_audio_node(&splitter)?;
        let analysers = [context.create_analyser()?, context.create_analyser()?];
        for (output, analyser) in analysers.iter().enumerate() {
            splitter.connect_with_audio_node_and_output(analyser, output as u32)?;
        }

        Ok(Self {
            context,
            analysers,
            _source: source,
        })
    }

    /// Resumes audio processing; browsers only allow this during a user gesture.
    pub(crate) fn resume(&self) {
        // The promise only rejects for a closed context, which this type never creates.
        self.context.resume().or_note("resume the audio context");
    }

    /// Returns whether the context processes audio; while it is suspended, the media element is silent.
    pub(crate) fn running(&self) -> bool {
        self.context.state() == AudioContextState::Running
    }

    pub(crate) fn sample_rate(&self) -> f32 {
        self.context.sample_rate()
    }

    /// The frame that the context processes now.
    pub(crate) fn frame(&self) -> u64 {
        (self.context.current_time() * f64::from(self.sample_rate())).round() as u64
    }

    /// Reads the whole analyser window. The stage takes the newest samples of each channel.
    pub(crate) fn read(&self, len: usize, left: &mut Vec<f32>, right: &mut Vec<f32>) {
        let window = len.clamp(MIN_WINDOW, MAX_WINDOW).next_power_of_two();
        for (analyser, out) in self.analysers.iter().zip([left, right]) {
            if analyser.fft_size() as usize != window {
                analyser.set_fft_size(window as u32);
            }
            out.resize(window, 0.0);
            analyser.get_float_time_domain_data(out);
        }
    }
}

impl Drop for Tap {
    fn drop(&mut self) {
        self.context.close().or_note("close the audio context");
    }
}
