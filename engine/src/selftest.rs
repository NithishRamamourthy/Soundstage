//! Offline checks of the renderer's direction cues, the tone match, the output queue, the
//! head tracker's maths and the headphone framing. No audio devices needed.

use crate::dsp::fft::{fft, Complex};
use crate::dsp::hrtf::HrtfBinaural;
use crate::dsp::simple::SimpleBinaural;
use crate::dsp::{FixedHead, HeadProvider, RenderSettings, Renderer, Rng, SpeakerLayout};
use crate::ring::{LatencyMode, LatencyPlan, StereoRing};
use std::f64::consts::PI;
use std::sync::Arc;
use std::time::Instant;

struct Tally {
    failures: u32,
    /// The ear profile the measured renderer uses.
    profile: String,
    measured: bool,
}

impl Tally {
    fn check(&mut self, ok: bool) -> &'static str {
        if !ok {
            self.failures += 1;
        }
        if ok {
            "ok"
        } else {
            "FAILED"
        }
    }
}

pub fn run() -> i32 {
    let mut t = Tally {
        failures: 0,
        measured: false,
        profile: crate::dsp::hrtf_set::BUILT_IN.to_string(),
    };
    ring(&mut t);
    tracker_maths(&mut t);
    head_pose(&mut t);
    framing(&mut t);
    println!("== simple head model ==");
    suite(&mut t);
    t.measured = true;
    println!("== measured ear responses ==");
    suite(&mut t);
    front_back(&mut t);
    timbre(&mut t);
    speed(&mut t);
    layouts(&mut t);
    convolution(&mut t);
    ear_profiles(&mut t);
    processing(&mut t);
    profile_library(&mut t);
    sofa_import(&mut t);
    devices_and_calibration(&mut t);
    control_gate(&mut t);
    if t.failures == 0 {
        println!("PASS");
        0
    } else {
        println!("FAIL ({})", t.failures);
        1
    }
}

fn renderer(
    t: &Tally,
    sr: u32,
    layout: SpeakerLayout,
    yaw: f64,
    room: f32,
    match_direct: bool,
) -> Box<dyn Renderer> {
    let head: Arc<dyn HeadProvider> = Arc::new(FixedHead { yaw });
    if t.measured {
        let settings = Arc::new(RenderSettings::with_room(room));
        settings.set_match_direct(match_direct);
        Box::new(
            HrtfBinaural::with_profile(&t.profile, sr, layout, head, settings)
                .expect("measured ear responses must load"),
        )
    } else {
        // With the default (Auto) layout this is the plain head model.
        Box::new(SimpleBinaural::with_settings(
            sr,
            layout,
            head,
            Arc::new(RenderSettings::default()),
        ))
    }
}

/// The output queue at the lowest delay: steady input and output must play without
/// dropouts, and a starved reader must make the queue grow by itself.
fn ring(t: &mut Tally) {
    const SR: usize = 48000;
    let plan = LatencyPlan::for_mode(LatencyMode::Lowest);
    let ring = StereoRing::new(SR, (SR as f64 * plan.ring_ms / 1000.0) as usize);
    ring.set_max_target_frames((SR as f64 * plan.ring_max_ms / 1000.0) as usize);
    let start = ring.target_frames();
    let chunk = vec![0.1f32; 480 * 2];
    let mut dst = vec![0f32; 48 * 2];
    // Two seconds, a millisecond at a time: the output thread takes 1 ms of audio every
    // millisecond, and Windows hands over a 10 ms packet every 10 ms, sometimes 2 ms late.
    let mut late = 0;
    for ms in 0..2000 {
        if ms % 10 == 0 {
            if ms % 70 == 0 {
                late = 2;
            } else {
                ring.write(&chunk, 480);
            }
        }
        if late > 0 {
            late -= 1;
            if late == 0 {
                ring.write(&chunk, 480);
            }
        }
        ring.read(&mut dst, 48, 2, 1.0, SR as u32);
    }
    let steady = ring.underruns() == 0;
    let steady_count = ring.underruns();
    for _ in 0..50 {
        ring.read(&mut dst, 48, 2, 1.0, SR as u32);
    }
    let grew = ring.underruns() > 0
        && ring.target_frames() > start
        && ring.target_frames() <= ring.max_target_frames();
    let ok = steady && grew;
    println!(
        "lowest delay queue: {:.0} ms, steady dropouts {}, after a stall {:.0} ms   {}",
        1000.0 * start as f64 / SR as f64,
        steady_count,
        1000.0 * ring.target_frames() as f64 / SR as f64,
        t.check(ok)
    );
}

/// The head tracker's maths: a quarter turn about the vertical axis must read as 90
/// degrees of yaw, and the packed-value decoder must undo a known encoding.
fn tracker_maths(t: &mut Tally) {
    use crate::tracker::filter::{FilterConfig, MotionSample, OrientationFilter};
    use crate::tracker::hid_desc::{decode_packed, Field};
    use crate::tracker::math::*;

    let q = rotation_vector_to_quaternion(Vec3::new(0.0, 0.0, PI / 2.0));
    let e = quaternion_to_euler(q);
    let round_trip = quaternion_to_rotation_vector(q);
    let ok_math = (e.yaw - 90.0).abs() < 1e-6
        && e.pitch.abs() < 1e-6
        && (round_trip.z - PI / 2.0).abs() < 1e-9;

    // The filter starts centred, then follows a turn (fast movement, so no smoothing lag
    // remains after a few samples).
    let mut f = OrientationFilter::new(FilterConfig::default());
    let first = f.process(&MotionSample {
        rotation_vector: Vec3::default(),
        angular_velocity: Some(Vec3::default()),
        received_at: 0.0,
    });
    let mut last = first;
    for i in 1..40 {
        // Rotation about the sensor's Z axis, which the default mapping keeps as yaw.
        last = f.process(&MotionSample {
            rotation_vector: Vec3::new(0.0, 0.0, 0.5),
            angular_velocity: Some(Vec3::new(0.0, 0.0, 3.0)),
            received_at: i as f64 * 0.04,
        });
    }
    let ok_filter = first.yaw.abs() < 1e-9 && (last.yaw.abs() - 0.5f64.to_degrees()).abs() < 0.5;

    // Three signed 16-bit values, little-endian, scaled by 10^-4.
    let raw: [i16; 3] = [12345, -2000, 0];
    let mut packed = Vec::new();
    for v in raw {
        packed.extend_from_slice(&v.to_le_bytes());
    }
    let field = Field {
        report_count: 3,
        bit_size: 16,
        logical_min: -32768,
        logical_max: 32767,
        physical_min: 0,
        physical_max: 0,
        unit_exponent: -4,
    };
    let mut values = Vec::new();
    decode_packed(&mut values, &packed, &field);
    // With no physical range the raw value is used as is (the HID parser scales it).
    let ok_decode = values.len() == 3 && values[0] == 12345.0 && values[1] == -2000.0;
    let ok = ok_math && ok_filter && ok_decode;
    println!(
        "head tracker maths: quarter turn {:.1} deg, filter follows {:.1} deg, packed values {:?}   {}",
        e.yaw,
        last.yaw,
        values,
        t.check(ok)
    );
}

/// The quaternion head pose: continuous through +/-180, recenter, hold when silent.
fn head_pose(t: &mut Tally) {
    let (ok, line) = crate::pose::selftest_check();
    println!("{}   {}", line, t.check(ok));
}

/// The headphone control framing must survive the bytes it has to escape.
fn framing(t: &mut Tally) {
    use crate::sony::link::{decode, encode};
    let payload = [0x3C, 0x3D, 0x3E, 0x00, 0xFF];
    let frame = encode(0x0C, 1, &payload);
    let inner = &frame[1..frame.len() - 1];
    let escaped_ok = !inner.iter().any(|&b| b == 0x3C || b == 0x3E);
    let back = decode(inner);
    let ok = escaped_ok
        && back
            .as_ref()
            .map(|m| m.kind == 0x0C && m.sequence == 1 && m.payload == payload)
            .unwrap_or(false);
    println!(
        "headphone control framing: {} bytes, round trip   {}",
        frame.len(),
        t.check(ok)
    );
}

/// Every installed ear profile must load, put a source on the right in the right ear, and
/// sound different from the front and the back. Run from the repository root, this checks assets/ear-profiles.
fn ear_profiles(t: &mut Tally) {
    let repo = std::path::PathBuf::from("assets").join("ear-profiles");
    if repo.join("index.json").is_file() {
        crate::dsp::hrtf_set::set_profile_dir(Some(repo));
    }
    let list = crate::dsp::hrtf_set::profiles();
    println!("== ear profiles: {} ==", list.len());
    if list.len() < 2 {
        println!("(no extra ear profiles found; skipped)");
        return;
    }
    for p in list.iter().skip(1) {
        t.profile = p.id.clone();
        if let Err(e) = crate::dsp::hrtf_set::HrtfSet::for_profile(&p.id, 48000) {
            println!("{}: {}   {}", p.name, e, t.check(false));
            continue;
        }
        let (l, r) = ear_levels(t, 60.0);
        let sides = r - l > 3.0;
        let front = band_levels(t, -30.0);
        let back = band_levels(t, -150.0);
        let mut largest = 0f64;
        for i in 1..front.len() {
            largest = largest.max(((back[i] - back[0]) - (front[i] - front[0])).abs());
        }
        // Real listeners' front/back cues are often weaker than KEMAR's in these broad
        // bands, so this only checks that front and back are not identical.
        let ok = sides && largest > 0.5;
        println!(
            "{:<28} right source {:+.1} dB in the right ear, front/back up to {:.1} dB   {}",
            p.name,
            r - l,
            largest,
            t.check(ok)
        );
    }
    t.profile = crate::dsp::hrtf_set::BUILT_IN.to_string();
}

// Broadband left and right ear levels (dB) for noise from one direction.
fn ear_levels(t: &Tally, az: f64) -> (f64, f64) {
    const N: usize = 19200;
    let mut dsp = renderer(t, 48000, SpeakerLayout::single(az), 0.0, 0.0, false);
    let mut rng = Rng::new(11);
    let input: Vec<f32> = (0..N).map(|_| (rng.signed() * 0.3) as f32).collect();
    let mut output = vec![0f32; N * 2];
    dsp.process(&input, N, &mut output);
    let (mut l, mut r) = (1e-12f64, 1e-12f64);
    for i in 2048..N {
        l += (output[i * 2] as f64).powi(2);
        r += (output[i * 2 + 1] as f64).powi(2);
    }
    (10.0 * l.log10(), 10.0 * r.log10())
}

/// Front and back must differ in tone; the simple model cannot do this.
fn front_back(t: &mut Tally) {
    let front = band_levels(t, -30.0);
    let back = band_levels(t, -150.0);
    let names = ["0.5-2 kHz", "2-5 kHz", "5-9 kHz", "9-14 kHz"];
    let mut largest = 0f64;
    let mut text = String::new();
    for i in 1..front.len() {
        // Tone only: each band relative to that direction's own low band.
        let diff = (back[i] - back[0]) - (front[i] - front[0]);
        largest = largest.max(diff.abs());
        text.push_str(&format!("  {} {:+.1} dB", names[i], diff));
    }
    let ok = largest > 2.0;
    println!(
        "back-left vs front-left tone, left ear:{}   some band must differ by more than 2 dB  {}",
        text,
        t.check(ok)
    );
}

// Left-ear level in four frequency bands (dB) for white noise from one direction.
fn band_levels(t: &Tally, az: f64) -> Vec<f64> {
    const SR: usize = 48000;
    const N: usize = 19200;
    const WIN: usize = 1024;
    let mut dsp = renderer(t, SR as u32, SpeakerLayout::single(az), 0.0, 0.0, true);
    let mut rng = Rng::new(7);
    let input: Vec<f32> = (0..N).map(|_| (rng.signed() * 0.3) as f32).collect();
    let mut output = vec![0f32; N * 2];
    dsp.process(&input, N, &mut output);
    let edges = [500.0, 2000.0, 5000.0, 9000.0, 14000.0];
    let mut energy = vec![0f64; edges.len() - 1];
    let mut start = 1024;
    while start + WIN <= N {
        for band in 0..energy.len() {
            let k0 = (edges[band] * WIN as f64 / SR as f64) as usize;
            let k1 = (edges[band + 1] * WIN as f64 / SR as f64) as usize;
            let mut k = k0;
            while k < k1 {
                let (mut re, mut im) = (0.0, 0.0);
                let w = 2.0 * PI * k as f64 / WIN as f64;
                for i in 0..WIN {
                    let v = output[(start + i) * 2] as f64;
                    re += v * (w * i as f64).cos();
                    im -= v * (w * i as f64).sin();
                }
                energy[band] += (re * re + im * im) / (k1 - k0).div_ceil(3) as f64;
                k += 3;
            }
        }
        start += WIN;
    }
    energy.iter().map(|e| 10.0 * e.log10()).collect()
}

/// How close the spatial mix's tone and level are to plain playback.
fn timbre(t: &mut Tally) {
    let stereo = SpeakerLayout::from_mask(2, 0x3);
    let off = stereo_response(t, &stereo, false);
    let on = stereo_response(t, &stereo, true);
    let names = ["63", "125", "250", "500", "1k", "2k", "4k", "8k", "12k"];
    let (mut a, mut b) = (String::new(), String::new());
    let (mut worst, mut worst_on) = (0f64, 0f64);
    for i in 0..off.len() {
        a.push_str(&format!(" {} {:+.1}", names[i], off[i]));
        b.push_str(&format!(" {} {:+.1}", names[i], on[i]));
        worst = worst.max(off[i].abs());
        worst_on = worst_on.max(on[i].abs());
    }
    let ok = worst_on < 2.5 && worst_on < worst * 0.5;
    println!("timbre match off, dB vs direct:{}", a);
    println!(
        "timbre match on,  dB vs direct:{}   worst {:.1} -> {:.1} dB  {}",
        b,
        worst,
        worst_on,
        t.check(ok)
    );
}

/// White-noise response of the stereo path relative to the input, per octave band.
fn stereo_response(t: &Tally, layout: &SpeakerLayout, matched: bool) -> Vec<f64> {
    const SR: usize = 48000;
    const WIN: usize = 8192;
    const FRAMES: usize = 6;
    let ch = layout.count();
    let mut dsp = renderer(t, SR as u32, layout.clone(), 0.0, 0.0, matched);
    let mut rng = Rng::new(11);
    let mut input = vec![0f32; WIN * ch];
    let mut output = vec![0f32; WIN * 2];
    let centres = [
        63.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 12000.0,
    ];
    let mut in_pow = vec![0f64; centres.len()];
    let mut out_pow = vec![0f64; centres.len()];
    for f in 0..=FRAMES {
        for v in input.iter_mut() {
            *v = (rng.signed() * 0.25) as f32;
        }
        dsp.process(&input, WIN, &mut output);
        if f == 0 {
            continue; // let the filters settle
        }
        let mut xi = vec![Complex::default(); WIN];
        let mut xo = vec![Complex::default(); WIN];
        for i in 0..WIN {
            let w = 0.5 - 0.5 * (2.0 * PI * i as f64 / (WIN - 1) as f64).cos();
            let v: f64 = (0..ch).map(|c| input[i * ch + c] as f64).sum();
            xi[i] = Complex::new(v * w, 0.0);
            xo[i] = Complex::new((output[i * 2] + output[i * 2 + 1]) as f64 * w, 0.0);
        }
        fft(&mut xi, false);
        fft(&mut xo, false);
        for (band, &c) in centres.iter().enumerate() {
            let (lo, hi) = (c / 2f64.sqrt(), c * 2f64.sqrt());
            let k0 = ((lo * WIN as f64 / SR as f64) as usize).max(1);
            let k1 = ((hi * WIN as f64 / SR as f64) as usize).min(WIN / 2 - 1);
            for k in k0..=k1 {
                in_pow[band] += xi[k].norm_sqr();
                out_pow[band] += xo[k].norm_sqr();
            }
        }
    }
    (0..centres.len())
        .map(|i| 10.0 * (out_pow[i].max(1e-20) / in_pow[i].max(1e-20)).log10())
        .collect()
}

/// How much of one CPU core a full 7.1 mix with the room takes.
fn speed(t: &mut Tally) {
    const SR: usize = 48000;
    const N: usize = 48000;
    let layout = SpeakerLayout::from_mask(8, 0x63F);
    let mut dsp = renderer(t, SR as u32, layout, 0.0, 1.0, true);
    let mut rng = Rng::new(7);
    let input: Vec<f32> = (0..N * 8).map(|_| (rng.signed() * 0.1) as f32).collect();
    let mut output = vec![0f32; N * 2];
    dsp.process(&input, 4800, &mut output); // warm up
    let start = Instant::now();
    for _ in 0..5 {
        dsp.process(&input, N, &mut output);
    }
    let per_second = start.elapsed().as_secs_f64() / 5.0;
    let peak = output.iter().fold(0f32, |m, v| m.max(v.abs()));
    let ok = per_second < 0.25;
    println!(
        "7.1 with room: {:.1}% of one CPU core, output peak {:.2}   must stay under 25%  {}",
        per_second * 100.0,
        peak,
        t.check(ok)
    );
}

fn suite(t: &mut Tally) {
    println!("case                              ILD (R-L) dB   ITD (R-L) samples   expectation");
    let cases: [(&str, f64, f64, i32); 7] = [
        ("source front, head straight", 0.0, 0.0, 0),
        ("source right 90", 90.0, 0.0, 1),
        ("source left 90", -90.0, 0.0, -1),
        ("source front, head turned right 30", 0.0, 30.0, -1),
        ("source front, head turned left 30", 0.0, -30.0, 1),
        ("source right 30, head turned right 30", 30.0, 30.0, 0),
        ("source behind, head straight", 180.0, 0.0, 0),
    ];
    for (name, az, yaw, side) in cases {
        check(t, name, SpeakerLayout::single(az), 0, yaw, side);
    }
    // 7.1: every channel must land on its own side.
    let surround = SpeakerLayout::from_mask(8, 0x63F);
    for i in 0..surround.count() {
        if surround.is_lfe[i] {
            check(
                t,
                &format!("7.1 {} (subwoofer)", surround.names[i]),
                surround.clone(),
                i,
                0.0,
                0,
            );
            continue;
        }
        let az = surround.azimuth[i];
        let side = if az > 1.0 && az < 179.0 {
            1
        } else if az < -1.0 && az > -179.0 {
            -1
        } else {
            0
        };
        check(
            t,
            &format!("7.1 {} at {:.0}", surround.names[i], az),
            surround.clone(),
            i,
            0.0,
            side,
        );
    }
}

// side: +1 = should be heard on the right, -1 = left, 0 = centred.
fn check(t: &mut Tally, name: &str, layout: SpeakerLayout, channel: usize, yaw: f64, side: i32) {
    const SR: usize = 48000;
    const N: usize = 9600;
    let ch = layout.count();
    let mut dsp = renderer(t, SR as u32, layout, yaw, 0.0, true);
    let mut rng = Rng::new(7);
    let mut input = vec![0f32; N * ch];
    for i in 0..N {
        input[i * ch + channel] = (rng.signed() * 0.3) as f32;
    }
    let mut output = vec![0f32; N * 2];
    dsp.process(&input, N, &mut output);
    let (mut el, mut er) = (0f64, 0f64);
    for i in 0..N {
        el += (output[i * 2] * output[i * 2]) as f64;
        er += (output[i * 2 + 1] * output[i * 2 + 1]) as f64;
    }
    let ild = 10.0 * (er / el).log10();
    // Lag of the right ear relative to the left: negative means the right ear hears it first.
    let (mut best_lag, mut best) = (0i32, f64::MIN);
    for lag in -48i32..=48 {
        let mut acc = 0.0;
        for i in 64..N - 64 {
            acc += output[i * 2] as f64 * output[((i as i32 + lag) as usize) * 2 + 1] as f64;
        }
        if acc > best {
            best = acc;
            best_lag = lag;
        }
    }
    let (ok, expect) = match side {
        1 => (ild > 3.0 && best_lag < 0, "right louder and earlier"),
        -1 => (ild < -3.0 && best_lag > 0, "left louder and earlier"),
        _ => (ild.abs() < 0.5 && best_lag == 0, "centred"),
    };
    println!(
        "{:<38}{:>8.1}{:>16}        {}  {}",
        name,
        ild,
        best_lag,
        expect,
        t.check(ok)
    );
}

/// The processing chain after the renderer (dsp/fx): bypass, safety limiter, wrapper.
fn processing(t: &mut Tally) {
    println!("== processing chain ==");
    for (name, ok) in crate::dsp::fx::selftest() {
        println!("{}   {}", name, t.check(ok));
    }
}
/// Speaker layouts: 7.1.4 height speakers land on the right side and above, a preset
/// silences the channels it has no speaker for, and a live layout change and ear
/// profile swap reach a running renderer.
fn layouts(t: &mut Tally) {
    use crate::dsp::hrtf::ProfileBundle;
    use crate::dsp::layouts::SpatialConfig;
    println!("== speaker layouts ==");
    const SR: usize = 48000;
    const N: usize = 9600;
    let mask714 = 0x63F | 0x1000 | 0x4000 | 0x8000 | 0x20000;
    let src = SpeakerLayout::from_mask(12, mask714);
    let settings = Arc::new(RenderSettings::with_room(0.0));
    settings.set_match_direct(false);
    settings
        .spatial
        .publish_layout(SpatialConfig::for_preset("7.1.4").unwrap().resolve());
    let head: Arc<dyn HeadProvider> = Arc::new(FixedHead::default());
    let mut dsp = HrtfBinaural::new(SR as u32, src.clone(), head.clone(), settings.clone())
        .expect("measured ear responses must load");
    let tfr = src.names.iter().position(|n| n == "TFR").unwrap_or(0);
    let mut rng = Rng::new(3);
    let mut input = vec![0f32; N * 12];
    for i in 0..N {
        input[i * 12 + tfr] = (rng.signed() * 0.3) as f32;
    }
    let mut out = vec![0f32; N * 2];
    dsp.process(&input, N, &mut out);
    let level = |o: &[f32], ear: usize| {
        10.0 * o
            .chunks(2)
            .skip(1000)
            .map(|s| (s[ear] as f64).powi(2))
            .sum::<f64>()
            .max(1e-30)
            .log10()
    };
    let ild = level(&out, 1) - level(&out, 0);
    println!(
        "7.1.4 top front right (45, up 45): right ear {:+.1} dB   {}",
        ild,
        t.check(ild > 3.0)
    );

    // Stereo preset with a 7.1 source: the surrounds are silent.
    let src71 = SpeakerLayout::from_mask(8, 0x63F);
    let settings2 = Arc::new(RenderSettings::with_room(0.0));
    settings2.set_match_direct(false);
    settings2
        .spatial
        .publish_layout(SpatialConfig::for_preset("Stereo").unwrap().resolve());
    let mut dsp2 = HrtfBinaural::new(SR as u32, src71, head.clone(), settings2.clone())
        .expect("measured ear responses must load");
    let mut input = vec![0f32; N * 8];
    for i in 0..N {
        input[i * 8 + 6] = (rng.signed() * 0.3) as f32; // SL only
    }
    dsp2.process(&input, N, &mut out);
    let silent = level(&out, 0) < -200.0 && level(&out, 1) < -200.0;
    println!(
        "Stereo preset, 7.1 source: side-left channel silent   {}",
        t.check(silent)
    );

    // Live: switch to 7.1 (SL comes back) and swap the ear profile, without restarting.
    settings2
        .spatial
        .publish_layout(SpatialConfig::for_preset("7.1").unwrap().resolve());
    let resolved = settings2.spatial.current_layout();
    match ProfileBundle::prepare(
        crate::dsp::hrtf_set::BUILT_IN,
        SR as u32,
        &SpeakerLayout::from_mask(8, 0x63F),
        &resolved,
    ) {
        Ok(b) => settings2.spatial.publish_profile(b),
        Err(e) => println!("profile prepare failed: {}", e),
    }
    dsp2.process(&input, N, &mut out);
    let (applied, rejected) = settings2.spatial.profile_counts();
    let back = level(&out, 0) - level(&out, 1);
    settings2.spatial.collect();
    let ok = back > 3.0 && applied == 1 && rejected == 0;
    println!("live change to 7.1: side-left plays on the left ({:+.1} dB), profile swaps applied {} rejected {}   {}", back, applied, rejected, t.check(ok));
}

/// Partitioned convolution against direct convolution.
fn convolution(t: &mut Tally) {
    use crate::dsp::convolve::PartitionedConvolver;
    let mut rng = Rng::new(9);
    let h: Vec<f32> = (0..3000).map(|_| (rng.signed() * 0.2) as f32).collect();
    let x: Vec<f32> = (0..8000).map(|_| (rng.signed() * 0.5) as f32).collect();
    let mut worst = 0f64;
    let mut peak = 0f64;
    let (mut parts, mut blocks_ok) = (0, true);
    for zero in [false, true] {
        let mut c = if zero {
            PartitionedConvolver::zero_latency(&h, 128)
        } else {
            PartitionedConvolver::new(&h, 100)
        };
        parts = c.partitions();
        let lat = c.latency();
        blocks_ok &= c.block() == 128 && lat == if zero { 0 } else { 128 };
        let mut y = vec![0f32; x.len()];
        c.process(&x, &mut y);
        for (n, &yn) in y.iter().enumerate() {
            let mut want = 0f64;
            if n >= lat {
                let m = n - lat;
                for (k, &hk) in h.iter().enumerate().take(m + 1) {
                    want += hk as f64 * x[m - k] as f64;
                }
            }
            peak = peak.max(want.abs());
            worst = worst.max((yn as f64 - want).abs());
        }
    }
    let rel = worst / peak.max(1e-12);
    println!(
        "partitioned convolution, 3000 taps in {} partitions: worst error {:.1e} of peak   {}",
        parts,
        rel,
        t.check(rel < 1e-4 && blocks_ok)
    );
}

/// The ear profile library: the built-in pack validates, and a pack imports into a
/// temporary user folder, exports byte for byte and is removed again. On Windows this
/// also exercises the path rules with real drive-letter paths.
fn profile_library(t: &mut Tally) {
    use crate::dsp::hrtf_library::{self, ImportMeta};
    use crate::dsp::hrtf_set;
    let built_in = hrtf_library::validate_bytes(hrtf_set::built_in_pack());
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let root = std::env::temp_dir().join(format!(
        "soundstage-selftest-{}-{}",
        std::process::id(),
        nonce
    ));
    let (user, work) = (root.join("user"), root.join("work"));
    let result = (|| -> Result<(), String> {
        std::fs::create_dir_all(&user).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(&work).map_err(|e| e.to_string())?;
        hrtf_set::set_user_profile_dir(Some(user.clone()));
        // A copy of the built-in pack, under a new name, is a valid import (but would be
        // refused as a duplicate of the built-in one); export it first to get a file.
        let exported = work.join("kemar.hrir");
        hrtf_library::export(hrtf_set::BUILT_IN, exported.to_str().ok_or("path")?, false)?;
        let dup = hrtf_library::import(exported.to_str().ok_or("path")?, &ImportMeta::default());
        if dup.is_ok() {
            return Err("a duplicate of the built-in profile was imported".into());
        }
        // Change one sample so it is a different profile, then import it.
        let mut bytes = std::fs::read(&exported).map_err(|e| e.to_string())?;
        let n = bytes.len();
        bytes[n - 2] ^= 1;
        let changed = work.join("changed.hrir");
        std::fs::write(&changed, &bytes).map_err(|e| e.to_string())?;
        let p = hrtf_library::import(
            changed.to_str().ok_or("path")?,
            &ImportMeta {
                name: Some("Self-test".into()),
                ..Default::default()
            },
        )?;
        crate::dsp::hrtf_set::HrtfSet::for_profile(&p.id, 48000)?;
        let back = work.join("back.hrir");
        hrtf_library::export(&p.id, back.to_str().ok_or("path")?, false)?;
        if std::fs::read(&back).map_err(|e| e.to_string())? != bytes {
            return Err("exported bytes differ".into());
        }
        let traversal = format!(
            "{}{}..{}x.hrir",
            work.display(),
            std::path::MAIN_SEPARATOR,
            std::path::MAIN_SEPARATOR
        );
        if hrtf_library::import(&traversal, &ImportMeta::default()).is_ok() {
            return Err("a path with .. was accepted".into());
        }
        hrtf_library::remove(&p.id)?;
        Ok(())
    })();
    hrtf_set::set_user_profile_dir(None);
    let _ = std::fs::remove_dir_all(&root);
    let ok = built_in.is_ok() && result.is_ok();
    let detail = match (&built_in, &result) {
        (Err(e), _) | (_, Err(e)) => format!(" ({})", e),
        _ => String::new(),
    };
    println!(
        "ear profile library: validate, import, export, remove{}   {}",
        detail,
        t.check(ok)
    );
}

/// SOFA import: the synthetic fixture in tests/fixtures/sofa converts to the pack the
/// offline pipeline (tools/ear-profiles/build.py) made from it, within one step per sample,
/// and the converted pack passes the import checks. Skipped (and said so) when the fixture
/// is not there, as when the self-test runs outside the repository.
fn sofa_import(t: &mut Tally) {
    use crate::dsp::{hrtf_library, sofa};
    let dir = std::path::Path::new("tests/fixtures/sofa");
    let (Ok(src), Ok(want)) = (
        std::fs::read(dir.join("synthetic-44k-dense.sofa")),
        std::fs::read(dir.join("synthetic-44k-dense.hrir")),
    ) else {
        println!(
            "SOFA import: fixture not found (run from the repository root), skipped   {}",
            t.check(true)
        );
        return;
    };
    let result = sofa::import_bytes(&src).and_then(|i| {
        hrtf_library::validate_bytes(&i.pack)?;
        if i.pack.len() != want.len() || i.pack[..14] != want[..14] {
            return Err("the converted pack's layout differs from the pipeline's".into());
        }
        let worst = i.pack[14..]
            .chunks_exact(2)
            .zip(want[14..].chunks_exact(2))
            .map(|(a, b)| {
                (i16::from_le_bytes([a[0], a[1]]) as i32 - i16::from_le_bytes([b[0], b[1]]) as i32)
                    .abs()
            })
            .max()
            .unwrap_or(0);
        let same = i.pack == want;
        Ok((i.directions, worst, same))
    });
    match result {
        Ok((dirs, worst, same)) => println!("SOFA import: fixture converted to {} directions, {} the pipeline's pack (largest difference {} steps)   {}", dirs, if same { "identical to" } else { "within one step of" }, worst, t.check(worst <= 1)),
        Err(e) => println!("SOFA import: {}   {}", e, t.check(false)),
    }
}

// ------------------------------------------------------------------ benchmark

/// `--bench`: processing time per second of audio for each renderer, layout and sample
/// rate, and direct versus partitioned convolution. Measured on this machine; the
/// numbers depend on the CPU and are recorded in docs/spatial-audio.md.
pub fn bench() -> i32 {
    println!("Soundstage engine benchmark (release build, one thread, best of 3 runs)");
    println!("CPU ms per second of audio (and % of one core)");
    let layouts: [(&str, usize, u32); 3] =
        [("stereo", 2, 0x3), ("5.1", 6, 0x3F), ("7.1", 8, 0x63F)];
    let rates = [44100u32, 48000, 96000];
    println!(
        "{:<40}{:>16}{:>16}{:>16}",
        "renderer / layout", "44.1 kHz", "48 kHz", "96 kHz"
    );
    for (label, measured, room) in [
        ("head model", false, 0.0f32),
        ("measured", true, 0.0),
        ("measured + room", true, 0.15),
    ] {
        for &(name, ch, mask) in &layouts {
            let mut row = format!("{:<40}", format!("{} / {}", label, name));
            for &sr in &rates {
                let ms = bench_renderer(measured, room, sr, SpeakerLayout::from_mask(ch, mask));
                row.push_str(&format!("{:>16}", format!("{:.2} ({:.2}%)", ms, ms / 10.0)));
            }
            println!("{}", row);
        }
    }
    // 7.1.4 (height speakers) and a turning head, which makes the renderer crossfade
    // to new responses (every few blocks at 60 deg/s, almost every block at 360 deg/s).
    let mask714 = 0x63F | 0x1000 | 0x4000 | 0x8000 | 0x20000;
    for (label, ch, mask, turn) in [
        ("measured + room / 7.1.4", 12usize, mask714, 0.0),
        ("measured + room / 7.1, turning 60/s", 8, 0x63F, 60.0),
        ("measured + room / 7.1, turning 360/s", 8, 0x63F, 360.0),
    ] {
        let mut row = format!("{:<40}", label);
        for &sr in &rates {
            let ms = bench_renderer_turning(0.15, sr, SpeakerLayout::from_mask(ch, mask), turn);
            row.push_str(&format!("{:>16}", format!("{:.2} ({:.2}%)", ms, ms / 10.0)));
        }
        println!("{}", row);
    }
    println!();
    println!("convolution, one channel, CPU ms per second of audio at 48 kHz");
    println!(
        "{:<18}{:>14}{:>22}{:>22}",
        "filter taps", "direct", "partitioned b=32", "partitioned b=256"
    );
    for &taps in &[112usize, 512, 4096, 24000] {
        let d = bench_direct(taps);
        let p32 = bench_partitioned(taps, 32);
        let p256 = bench_partitioned(taps, 256);
        println!("{:<18}{:>14.2}{:>22.2}{:>22.2}", taps, d, p32, p256);
    }
    // A head-tracked HRIR changes every control block (32 samples at 48 kHz), so a
    // partitioned convolver would have to re-transform its filter every block.
    let hrir = bench_partitioned_updating(112, 32);
    println!(
        "{:<18}{:>14.2}{:>22.2}{:>22}",
        "112, new filter",
        bench_direct(112),
        hrir,
        "-"
    );
    println!(
        "(\"new filter\": the response is replaced every 32-sample block, as head tracking does)"
    );
    0
}

fn best_of<F: FnMut()>(mut f: F) -> f64 {
    f(); // warm up
    let mut best = f64::MAX;
    for _ in 0..3 {
        let start = Instant::now();
        f();
        best = best.min(start.elapsed().as_secs_f64());
    }
    best
}

/// A head turning at a constant rate, for the benchmark.
struct TurningHead {
    rate: f64,
    t: std::sync::atomic::AtomicU64,
}

impl HeadProvider for TurningHead {
    fn get_pose(&self, dt: f64) -> (f64, f64, f64) {
        use std::sync::atomic::Ordering;
        let t = f64::from_bits(self.t.load(Ordering::Relaxed)) + dt;
        self.t.store(t.to_bits(), Ordering::Relaxed);
        (self.rate * t, 0.0, 0.0)
    }
}

/// The measured renderer with a turning head, CPU milliseconds per second of audio.
fn bench_renderer_turning(room: f32, sr: u32, layout: SpeakerLayout, rate: f64) -> f64 {
    const SECONDS: usize = 2;
    let ch = layout.count();
    let frames = sr as usize * SECONDS;
    let head: Arc<dyn HeadProvider> = Arc::new(TurningHead {
        rate,
        t: std::sync::atomic::AtomicU64::new(0),
    });
    let mut dsp = HrtfBinaural::new(sr, layout, head, Arc::new(RenderSettings::with_room(room)))
        .expect("built-in ear responses must load");
    let mut rng = Rng::new(3);
    let input: Vec<f32> = (0..frames * ch)
        .map(|_| (rng.signed() * 0.1) as f32)
        .collect();
    let mut output = vec![0f32; frames * 2];
    let packet = sr as usize / 100;
    let secs = best_of(|| {
        let mut done = 0;
        while done < frames {
            let n = packet.min(frames - done);
            dsp.process(
                &input[done * ch..(done + n) * ch],
                n,
                &mut output[done * 2..(done + n) * 2],
            );
            done += n;
        }
    });
    1000.0 * secs / SECONDS as f64
}

/// CPU milliseconds per second of audio.
fn bench_renderer(measured: bool, room: f32, sr: u32, layout: SpeakerLayout) -> f64 {
    const SECONDS: usize = 2;
    let ch = layout.count();
    let frames = sr as usize * SECONDS;
    let head: Arc<dyn HeadProvider> = Arc::new(FixedHead { yaw: 10.0 });
    let mut dsp: Box<dyn Renderer> = if measured {
        let settings = Arc::new(RenderSettings::with_room(room));
        Box::new(
            HrtfBinaural::new(sr, layout, head, settings)
                .expect("built-in ear responses must load"),
        )
    } else {
        Box::new(SimpleBinaural::new(sr, layout, head))
    };
    let mut rng = Rng::new(3);
    let input: Vec<f32> = (0..frames * ch)
        .map(|_| (rng.signed() * 0.1) as f32)
        .collect();
    let mut output = vec![0f32; frames * 2];
    // Feed the audio in 10 ms packets, as WASAPI capture does.
    let packet = sr as usize / 100;
    let secs = best_of(|| {
        let mut done = 0;
        while done < frames {
            let n = packet.min(frames - done);
            dsp.process(
                &input[done * ch..(done + n) * ch],
                n,
                &mut output[done * 2..(done + n) * 2],
            );
            done += n;
        }
    });
    1000.0 * secs / SECONDS as f64
}

fn bench_direct(taps: usize) -> f64 {
    const SR: usize = 48000;
    let mut rng = Rng::new(5);
    let h: Vec<f32> = (0..taps).map(|_| (rng.signed() * 0.1) as f32).collect();
    let x: Vec<f32> = (0..SR + taps)
        .map(|_| (rng.signed() * 0.1) as f32)
        .collect();
    let mut sink = 0f32;
    let secs = best_of(|| {
        for n in 0..SR {
            let w = &x[n..n + taps];
            let mut acc = [0f32; 8];
            let chunks = taps / 8;
            for c in 0..chunks {
                for l in 0..8 {
                    acc[l] += h[c * 8 + l] * w[c * 8 + l];
                }
            }
            sink += acc.iter().sum::<f32>();
        }
    });
    std::hint::black_box(sink);
    1000.0 * secs
}

fn bench_partitioned_updating(taps: usize, block: usize) -> f64 {
    use crate::dsp::convolve::PartitionedConvolver;
    const SR: usize = 48000;
    let mut rng = Rng::new(5);
    let filters: Vec<Vec<f32>> = (0..4)
        .map(|_| (0..taps).map(|_| (rng.signed() * 0.1) as f32).collect())
        .collect();
    let x: Vec<f32> = (0..SR).map(|_| (rng.signed() * 0.1) as f32).collect();
    let mut y = vec![0f32; SR];
    let mut c = PartitionedConvolver::new(&filters[0], block);
    let secs = best_of(|| {
        for (i, chunk) in (0..SR / block).enumerate() {
            c.set_ir(&filters[i % 4]);
            let r = chunk * block..(chunk + 1) * block;
            c.process(&x[r.clone()], &mut y[r]);
        }
    });
    std::hint::black_box(&y);
    1000.0 * secs
}

fn bench_partitioned(taps: usize, block: usize) -> f64 {
    use crate::dsp::convolve::PartitionedConvolver;
    const SR: usize = 48000;
    let mut rng = Rng::new(5);
    let h: Vec<f32> = (0..taps).map(|_| (rng.signed() * 0.1) as f32).collect();
    let x: Vec<f32> = (0..SR).map(|_| (rng.signed() * 0.1) as f32).collect();
    let mut y = vec![0f32; SR];
    let mut c = PartitionedConvolver::new(&h, block);
    let secs = best_of(|| {
        for chunk in 0..SR / 480 {
            let r = chunk * 480..(chunk + 1) * 480;
            c.process(&x[r.clone()], &mut y[r]);
        }
    });
    std::hint::black_box(&y);
    1000.0 * secs
}

/// The calibration bursts through the measured renderer (right of the head and raised:
/// louder in the right ear), and the capability table's evidence rule.
fn devices_and_calibration(t: &mut Tally) {
    use crate::calibration::signals::{BurstGenerator, CalibSignal};
    use crate::hal::capabilities::resolve;
    use crate::hal::models::{CapStatus, Feature, Model};
    let sr = 48000u32;
    let mut layout = SpeakerLayout::single(60.0);
    layout.elevation[0] = 40.0;
    let mut r = renderer(t, sr, layout, 0.0, 0.0, false);
    let mut g = BurstGenerator::new(
        CalibSignal {
            seed: 5,
            ..Default::default()
        },
        sr,
    );
    let n = sr as usize; // one second: the first two bursts
    let input: Vec<f32> = (0..n).map(|_| g.next()).collect();
    let mut out = vec![0f32; n * 2];
    for (i, o) in input.chunks(512).zip(out.chunks_mut(1024)) {
        r.process(i, i.len(), o);
    }
    let (mut l, mut rr) = (0.0f64, 0.0f64);
    for f in out.chunks(2) {
        l += (f[0] as f64).powi(2);
        rr += (f[1] as f64).powi(2);
    }
    let ild = 10.0 * (rr.max(1e-20) / l.max(1e-20)).log10();
    let finite = out.iter().all(|v| v.is_finite());
    println!(
        "calibration bursts at 60 deg right, 40 deg up: right ear {:+.1} dB   {}",
        ild,
        t.check(finite && ild > 3.0)
    );
    let xm6 = resolve(&Model::Wh1000Xm6, None, None, false);
    let xm5 = resolve(&Model::Wh1000Xm5, None, None, false);
    let status = |caps: &[crate::hal::capabilities::Capability], f: Feature| {
        caps.iter().find(|c| c.feature == f).map(|c| c.status)
    };
    let ok = status(&xm6, Feature::NoiseControl) == Some(CapStatus::Supported)
        && status(&xm5, Feature::NoiseControl) == Some(CapStatus::Unverified)
        && status(&xm6, Feature::FirmwareUpdate) == Some(CapStatus::Unsupported)
        && xm6.iter().chain(&xm5).all(|c| !c.enabled);
    println!(
        "headphone capabilities: XM6 supported, XM5 not verified, firmware update not offered   {}",
        t.check(ok)
    );
}

/// The model check on headphone control commands: what each `hp.*` command gets on each
/// model, with unverified controls off and on. The classic engine prints the same lines
/// (EngineHost.cs, SelfTest.ControlGate) and the conformance suite compares them.
fn control_gate(t: &mut Tally) {
    use crate::hal::capabilities::{
        check, feature_of_command, CONTROL_COMMANDS, UNVERIFIED_CONTROL,
    };
    use crate::hal::models::detect;
    for name in [
        "WH-1000XM6",
        "WH-1000XM5",
        "WH-1000XM4",
        "WF-1000XM5",
        "unknown",
    ] {
        let model = detect(name);
        for allow in [false, true] {
            let mut ok = true;
            let answers: Vec<String> = CONTROL_COMMANDS
                .iter()
                .map(|cmd| {
                    let answer = match feature_of_command(cmd) {
                        Some(f) => match check(&model, f, allow) {
                            Ok(()) => "ok",
                            Err(r) => r.code,
                        },
                        None => "none",
                    };
                    // Only the WH-1000XM6 has verified controls; every other model needs the opt-in.
                    let expected = if allow || name == "WH-1000XM6" {
                        "ok"
                    } else {
                        UNVERIFIED_CONTROL
                    };
                    ok &= answer == expected;
                    format!("{} {}", cmd, answer)
                })
                .collect();
            println!(
                "control gate {}, unverified {}: {}   {}",
                model,
                if allow { "on" } else { "off" },
                answers.join(", "),
                t.check(ok)
            );
        }
    }
}
