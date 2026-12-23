//! Explicit channel mapping around the renderer.
//!
//! - Input: the source's channels keep the order Windows gives them (the order of the set
//!   bits in the channel mask); `SpeakerLayout::from_mask` places each one, marks the
//!   subwoofer (LFE) channel and puts channels the mask does not describe in front.
//! - `StereoFold` turns any layout into plain stereo for the unprocessed comparison
//!   ("direct compare"), with fixed, documented gains.
//! - `OutputMap` puts the stereo result on the output device's front-left and
//!   front-right channels, silences every other channel, and folds to mono for a
//!   one-channel device.

use crate::dsp::SpeakerLayout;

/// -3 dB, the usual weight for a centre or surround channel folded into two speakers.
const MINUS_3DB: f32 = std::f32::consts::FRAC_1_SQRT_2;

/// Fold gains (left, right) for one speaker of a layout.
fn fold_gain(name: &str, azimuth: f64, is_lfe: bool) -> (f32, f32) {
    if is_lfe {
        // The subwoofer channel carries effects bass that the main channels already
        // imply; plain stereo playback drops it, as Windows' own downmix does.
        return (0.0, 0.0);
    }
    match name {
        "FL" => (1.0, 0.0),
        "FR" => (0.0, 1.0),
        "FC" => (MINUS_3DB, MINUS_3DB),
        "BL" | "SL" => (MINUS_3DB, 0.0),
        "BR" | "SR" => (0.0, MINUS_3DB),
        "BC" | "TC" | "TFC" | "TBC" => (0.5, 0.5),
        _ => {
            // Anything else (front-of-centre, height, undescribed channels): pan by
            // azimuth with constant power, at -3 dB like the other extra channels.
            let az = azimuth.clamp(-90.0, 90.0);
            let theta = (az + 90.0) / 180.0 * std::f64::consts::FRAC_PI_2;
            (
                (theta.cos() as f32) * MINUS_3DB,
                (theta.sin() as f32) * MINUS_3DB,
            )
        }
    }
}

/// Plain stereo from any speaker layout, for comparing with the spatial mix.
pub struct StereoFold {
    gains: Vec<(f32, f32)>,
}

impl StereoFold {
    pub fn new(layout: &SpeakerLayout) -> StereoFold {
        let gains = if layout.count() == 1 {
            // A single channel (mono source or test noise) plays at full level in both ears.
            vec![(1.0, 1.0)]
        } else {
            (0..layout.count())
                .map(|i| fold_gain(&layout.names[i], layout.azimuth[i], layout.is_lfe[i]))
                .collect()
        };
        StereoFold { gains }
    }

    #[allow(dead_code)]
    pub fn gain(&self, channel: usize) -> (f32, f32) {
        self.gains[channel]
    }

    /// Folds `frames` interleaved frames of `channels()` channels into interleaved stereo.
    pub fn process(&self, input: &[f32], frames: usize, output: &mut [f32]) {
        let ch = self.gains.len().max(1);
        let frames = frames.min(input.len() / ch).min(output.len() / 2);
        for f in 0..frames {
            let (mut l, mut r) = (0f32, 0f32);
            for (c, &(gl, gr)) in self.gains.iter().enumerate() {
                let v = input[f * ch + c];
                l += v * gl;
                r += v * gr;
            }
            output[f * 2] = l;
            output[f * 2 + 1] = r;
        }
    }
}

/// Where a stereo frame goes in the output device's channels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutputMap {
    pub channels: usize,
    /// Channel index for left and right; equal for a one-channel device (mono fold).
    pub left: usize,
    pub right: usize,
}

/// Index of a speaker bit among the mask's set bits (its channel number), if present.
fn position(mask: u32, bit: u32) -> Option<usize> {
    if mask & bit == 0 {
        None
    } else {
        Some((mask & (bit - 1)).count_ones() as usize)
    }
}

impl OutputMap {
    pub fn new(channels: usize, mask: u32) -> OutputMap {
        let channels = channels.max(1);
        if channels == 1 {
            return OutputMap {
                channels,
                left: 0,
                right: 0,
            };
        }
        match (position(mask, 0x1), position(mask, 0x2)) {
            (Some(l), Some(r)) if l < channels && r < channels => OutputMap {
                channels,
                left: l,
                right: r,
            },
            // No front pair described: the first two channels, as Windows plays stereo.
            _ => OutputMap {
                channels,
                left: 0,
                right: 1,
            },
        }
    }

    pub fn is_mono(&self) -> bool {
        self.left == self.right
    }

    /// Writes one stereo frame into `frame` (exactly `channels` samples).
    #[inline]
    pub fn write(&self, frame: &mut [f32], l: f32, r: f32) {
        for v in frame.iter_mut() {
            *v = 0.0;
        }
        if self.is_mono() {
            frame[self.left] = 0.5 * (l + r);
        } else {
            frame[self.left] = l;
            frame[self.right] = r;
        }
    }

    pub fn describe(&self) -> String {
        if self.is_mono() {
            "mono (left and right folded)".into()
        } else if self.channels == 2 {
            "stereo".into()
        } else {
            format!(
                "left to channel {}, right to channel {}, {} others silent",
                self.left,
                self.right,
                self.channels - 2
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(ch: usize, mask: u32) -> SpeakerLayout {
        SpeakerLayout::from_mask(ch, mask)
    }

    #[test]
    fn layouts_keep_windows_channel_order_and_mark_lfe() {
        let mono = layout(1, 0);
        assert_eq!(mono.names, ["FC"]);
        let st = layout(2, 0x3);
        assert_eq!(st.names, ["FL", "FR"]);
        let back51 = layout(6, 0x3F);
        assert_eq!(back51.names, ["FL", "FR", "FC", "LFE", "BL", "BR"]);
        assert_eq!(back51.is_lfe, [false, false, false, true, false, false]);
        assert_eq!(back51.azimuth[4], -110.0); // rear pair of a 5.1 sits at the sides
        let side51 = layout(6, 0x60F);
        assert_eq!(side51.names, ["FL", "FR", "FC", "LFE", "SL", "SR"]);
        assert_eq!(side51.azimuth[4], -110.0);
        assert!(side51.is_lfe[3]);
        let s71 = layout(8, 0x63F);
        assert_eq!(s71.names, ["FL", "FR", "FC", "LFE", "BL", "BR", "SL", "SR"]);
        assert_eq!((s71.azimuth[4], s71.azimuth[6]), (-150.0, -90.0));
        // No mask: the usual one for the channel count.
        assert_eq!(layout(6, 0).names, back51.names);
        assert_eq!(layout(8, 0).names, s71.names);
        // More channels than the mask describes: the rest play from the front.
        let extra = layout(4, 0x3);
        assert_eq!(extra.names, ["FL", "FR", "CH2", "CH3"]);
        assert_eq!(extra.azimuth[3], 0.0);
    }

    #[test]
    fn fold_gains_are_explicit() {
        let f = StereoFold::new(&layout(6, 0x3F));
        assert_eq!(f.gain(0), (1.0, 0.0));
        assert_eq!(f.gain(1), (0.0, 1.0));
        assert_eq!(f.gain(2), (MINUS_3DB, MINUS_3DB));
        assert_eq!(f.gain(3), (0.0, 0.0)); // LFE dropped
        assert_eq!(f.gain(4), (MINUS_3DB, 0.0));
        assert_eq!(f.gain(5), (0.0, MINUS_3DB));
        let side = StereoFold::new(&layout(8, 0x63F));
        assert_eq!(side.gain(6), (MINUS_3DB, 0.0));
        assert_eq!(side.gain(7), (0.0, MINUS_3DB));
        // A single channel plays in both ears at full level.
        assert_eq!(StereoFold::new(&layout(1, 0)).gain(0), (1.0, 1.0));
        assert_eq!(
            StereoFold::new(&SpeakerLayout::single(40.0)).gain(0),
            (1.0, 1.0)
        );
    }

    #[test]
    fn fold_mixes_frames() {
        let f = StereoFold::new(&layout(6, 0x3F));
        // One frame: FL 0.2, FR 0.4, FC 0.5, LFE 1.0, BL 0.1, BR 0.3
        let input = [0.2, 0.4, 0.5, 1.0, 0.1, 0.3];
        let mut out = [0f32; 2];
        f.process(&input, 1, &mut out);
        assert!((out[0] - (0.2 + 0.5 * MINUS_3DB + 0.1 * MINUS_3DB)).abs() < 1e-6);
        assert!((out[1] - (0.4 + 0.5 * MINUS_3DB + 0.3 * MINUS_3DB)).abs() < 1e-6);
        let st = StereoFold::new(&layout(2, 0x3));
        let mut out = [0f32; 4];
        st.process(&[0.1, 0.2, 0.3, 0.4], 2, &mut out);
        assert_eq!(out, [0.1, 0.2, 0.3, 0.4]);
    }

    #[test]
    fn unknown_channels_pan_by_azimuth() {
        let f = StereoFold::new(&layout(4, 0x3000 | 0x3)); // FL FR TFL TFC
        let (l, r) = f.gain(2); // TFL at -45
        assert!(l > r && (l * l + r * r - 0.5).abs() < 1e-5);
    }

    #[test]
    fn output_map_finds_front_pair_and_silences_the_rest() {
        assert_eq!(
            OutputMap::new(2, 0x3),
            OutputMap {
                channels: 2,
                left: 0,
                right: 1
            }
        );
        assert_eq!(
            OutputMap::new(2, 0),
            OutputMap {
                channels: 2,
                left: 0,
                right: 1
            }
        );
        assert_eq!(
            OutputMap::new(6, 0x3F),
            OutputMap {
                channels: 6,
                left: 0,
                right: 1
            }
        );
        assert_eq!(
            OutputMap::new(8, 0x63F),
            OutputMap {
                channels: 8,
                left: 0,
                right: 1
            }
        );
        // A mask whose front pair is not first.
        let odd = OutputMap::new(3, 0x4 | 0x100 | 0x3); // FL FR FC BC -> 4 bits, 3 channels
        assert_eq!((odd.left, odd.right), (0, 1));
        let shifted = OutputMap::new(4, 0x1 | 0x2 | 0x8 | 0x10);
        assert_eq!((shifted.left, shifted.right), (0, 1));
        let mut frame = [9f32; 6];
        OutputMap::new(6, 0x3F).write(&mut frame, 0.3, -0.2);
        assert_eq!(frame, [0.3, -0.2, 0.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn one_channel_output_folds_to_mono() {
        let m = OutputMap::new(1, 0x4);
        assert!(m.is_mono());
        let mut frame = [0f32; 1];
        m.write(&mut frame, 0.6, 0.2);
        assert!((frame[0] - 0.4).abs() < 1e-6);
    }

    #[test]
    fn missing_front_pair_falls_back_to_first_two() {
        let m = OutputMap::new(2, 0x600); // SL SR only
        assert_eq!((m.left, m.right), (0, 1));
    }
}
