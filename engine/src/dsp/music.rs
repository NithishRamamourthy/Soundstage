//! The demo music for "Find your EQ" (docs/dsp-and-room.md): a four-bar loop made here, so
//! there is no recording to license. Drums, bass, chords, a voice-like lead and cymbals
//! cover the whole range, so a change to any EQ band can be heard.

use super::fx::biquad::{Coefs, FilterKind, State};
use super::Rng;
use std::f64::consts::TAU;

const BPM: f64 = 96.0;
const STEPS: usize = 64; // sixteenth notes: four bars
/// Per bar: the bass note and the chord, as MIDI notes (Am, F, C, G).
const CHORDS: [(f64, [f64; 3]); 4] = [
    (33.0, [57.0, 60.0, 64.0]),
    (29.0, [57.0, 60.0, 65.0]),
    (36.0, [55.0, 60.0, 64.0]),
    (31.0, [55.0, 59.0, 62.0]),
];
/// The lead: a note on each eighth, 0 holds the last one.
const LEAD: [f64; 32] = [
    64.0, 0.0, 0.0, 62.0, 60.0, 0.0, 62.0, 0.0, 60.0, 0.0, 0.0, 57.0, 57.0, 0.0, 0.0, 0.0, //
    64.0, 0.0, 0.0, 65.0, 67.0, 0.0, 64.0, 0.0, 62.0, 0.0, 0.0, 59.0, 62.0, 0.0, 0.0, 0.0,
];

fn hz(note: f64) -> f64 {
    440.0 * 2f64.powf((note - 69.0) / 12.0)
}

/// Advances a 0..1 phase and returns a sawtooth.
fn saw(phase: &mut f64, f: f64, sr: f64) -> f64 {
    *phase = (*phase + f / sr).fract();
    2.0 * *phase - 1.0
}

pub struct DemoMusic {
    sr: f64,
    t: u64,
    rng: Rng,
    kick: f64,
    bass: f64,
    pads: [f64; 6],
    lead: f64,
    lead_hz: f64,
    bass_lp: (Coefs, State),
    pad_lp: (Coefs, [State; 2]),
    formants: [(Coefs, State, f64); 4],
    hat_hp: (Coefs, [State; 2]),
    snare_bp: (Coefs, State),
}

impl DemoMusic {
    pub fn new(rate: u32) -> Self {
        let sr = rate as f64;
        let c = |kind, f, q| Coefs::design(kind, sr, f, q, 0.0);
        let formant = |f, q, g| (c(FilterKind::BandPass, f, q), State::default(), g);
        DemoMusic {
            sr,
            t: 0,
            rng: Rng::new(7),
            kick: 0.0,
            bass: 0.0,
            pads: [0.0, 0.3, 0.6, 0.15, 0.45, 0.8],
            lead: 0.0,
            lead_hz: hz(LEAD[0]),
            bass_lp: (c(FilterKind::LowPass, 700.0, 0.7), State::default()),
            pad_lp: (c(FilterKind::LowPass, 3200.0, 0.6), Default::default()),
            formants: [
                formant(650.0, 5.0, 1.0),
                formant(1150.0, 7.0, 0.7),
                formant(2700.0, 8.0, 0.5),
                formant(3600.0, 8.0, 0.3),
            ],
            hat_hp: (c(FilterKind::HighPass, 6500.0, 0.7), Default::default()),
            snare_bp: (c(FilterKind::BandPass, 1900.0, 0.5), State::default()),
        }
    }

    /// The next frame (left, right).
    pub fn next(&mut self) -> (f32, f32) {
        let sr = self.sr;
        let step_len = 60.0 / BPM / 4.0;
        let secs = self.t as f64 / sr;
        self.t += 1;
        let step = (secs / step_len) as usize % STEPS;
        let in_step = secs % step_len;
        // seconds since the last multiple of `n` steps, offset by `o`
        let since = |n: usize, o: usize| ((step + n - o) % n) as f64 * step_len + in_step;
        let attack = |s: f64, a: f64| (s / a).min(1.0);
        let (root, chord) = CHORDS[step / 16];

        // Kick on beats one and three, snare on two and four.
        let s = since(8, 0);
        self.kick += TAU * (48.0 + 110.0 * (-s * 38.0).exp()) / sr;
        let duck = 1.0 - 0.45 * (-s * 9.0).exp(); // the rest makes room for the kick
        if s < 1.5 / sr {
            self.kick = 0.0;
        }
        let kick = self.kick.sin() * (-s * 7.5).exp() * attack(s, 0.002);
        let s = since(8, 4);
        let noise = self.rng.signed();
        let snare = (self.snare_bp.1.tick(&self.snare_bp.0, noise) * 1.6
            + (TAU * 190.0 * s).sin() * 0.5)
            * (-s * 17.0).exp()
            * attack(s, 0.001);

        // Bass on eighths.
        let s = since(2, 0);
        let b = saw(&mut self.bass, hz(root), sr) * 0.7 + (TAU * self.bass).sin() * 1.1;
        let bass =
            self.bass_lp.1.tick(&self.bass_lp.0, b) * (-s * 2.6).exp() * attack(s, 0.006) * duck;

        // Chords: two slightly detuned voices per note, one on each side.
        let (mut pl, mut pr) = (0.0, 0.0);
        for (i, n) in chord.iter().enumerate() {
            pl += saw(&mut self.pads[i], hz(*n) * 0.9975, sr);
            pr += saw(&mut self.pads[i + 3], hz(*n) * 1.0025, sr);
        }
        let swell = attack(since(16, 0), 0.05) * attack(step_len * 16.0 - since(16, 0), 0.05);
        let pl = self.pad_lp.1[0].tick(&self.pad_lp.0, pl) * swell * duck;
        let pr = self.pad_lp.1[1].tick(&self.pad_lp.0, pr) * swell * duck;

        // Lead: a glottal-like source through four vowel formants, with vibrato and breath.
        let i = step / 2;
        let held = (0..32).find(|k| LEAD[(i + 32 - k) % 32] > 0.0).unwrap_or(0);
        let s = held as f64 * 2.0 * step_len + since(2, 0);
        self.lead_hz += (hz(LEAD[(i + 32 - held) % 32]) - self.lead_hz) * (60.0 / sr);
        let vibrato = 1.0 + 0.006 * (TAU * 5.2 * secs).sin() * attack(s, 0.4);
        let source = saw(&mut self.lead, self.lead_hz * vibrato, sr) + self.rng.signed() * 0.12;
        let voice: f64 = self
            .formants
            .iter_mut()
            .map(|(c, st, g)| st.tick(c, source) * *g)
            .sum::<f64>()
            * attack(s, 0.04)
            * (-s * 0.7).exp();

        // Cymbals: a tick on every eighth, louder off the beat, a little wide.
        let s = since(2, 0);
        let level = if step / 2 % 2 == 1 { 1.0 } else { 0.55 };
        let env = (-s * if step / 2 % 4 == 3 { 13.0 } else { 38.0 }).exp() * level;
        let (n1, n2) = (self.rng.signed(), self.rng.signed());
        let hl = self.hat_hp.1[0].tick(&self.hat_hp.0, n1 + 0.4 * n2) * env;
        let hr = self.hat_hp.1[1].tick(&self.hat_hp.0, n1 * 0.4 + n2) * env;

        let mid = kick * 0.42 + bass * 0.20 + snare * 0.36 + voice * 0.62;
        let l = mid + pl * 0.095 + hl * 0.22;
        let r = mid + pr * 0.095 + hr * 0.22;
        // Rounds off the odd peak where everything lands at once.
        ((l * 0.8).tanh() as f32, (r * 0.8).tanh() as f32)
    }
}

/// The loop's spectrum: (frequency, power) for each third of an octave from 20 Hz. "Find
/// your EQ" matches loudness with it (fx/eq.rs), for the user's own music too, as its
/// balance is that of ordinary music. Measured once, on first use.
pub fn spectrum() -> &'static [(f64, f64)] {
    static SPECTRUM: std::sync::OnceLock<Vec<(f64, f64)>> = std::sync::OnceLock::new();
    SPECTRUM.get_or_init(|| {
        let sr = 48000;
        let mut bands: Vec<(f64, Coefs, State, f64)> = (0..30)
            .map(|i| {
                let f = 20.0 * 2f64.powf(i as f64 / 3.0);
                let c = Coefs::design(FilterKind::BandPass, sr as f64, f, 4.32, 0.0);
                (f, c, State::default(), 0.0)
            })
            .collect();
        let mut m = DemoMusic::new(sr);
        for _ in 0..sr * 10 {
            let (l, r) = m.next();
            let x = (l + r) as f64;
            for (_, c, st, power) in &mut bands {
                *power += st.tick(c, x).powi(2);
            }
        }
        bands.into_iter().map(|b| (b.0, b.3)).collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every EQ band has something to work on: each octave from 63 Hz to 16 kHz is within
    /// 24 dB of the loudest one, and the loop neither clips nor falls silent.
    #[test]
    fn covers_every_eq_band() {
        let sr = 48000;
        let mut m = DemoMusic::new(sr);
        let x: Vec<(f32, f32)> = (0..sr * 10).map(|_| m.next()).collect();
        let peak = x.iter().fold(0f32, |a, v| a.max(v.0.abs()).max(v.1.abs()));
        assert!((0.3..0.95).contains(&peak), "peak {}", peak);
        let bands: Vec<f64> = super::super::fx::eq::GRAPHIC_FREQS
            .iter()
            .map(|f| {
                let c = Coefs::design(FilterKind::BandPass, sr as f64, *f, 1.414, 0.0);
                let mut st = State::default();
                let e: f64 = x.iter().map(|v| st.tick(&c, v.0 as f64).powi(2)).sum();
                10.0 * (e / x.len() as f64).log10()
            })
            .collect();
        let top = bands.iter().cloned().fold(f64::MIN, f64::max);
        println!("peak {:.2}, bands {:.0?}", peak, bands);
        assert!(
            bands[1..].iter().all(|b| top - b < 24.0),
            "band levels {:.0?}",
            bands
        );
        for s in x.chunks(sr as usize / 2) {
            let e: f32 = s.iter().map(|v| v.0 * v.0).sum::<f32>() / s.len() as f32;
            assert!(e > 1e-4, "a silent half second");
        }
    }
}
