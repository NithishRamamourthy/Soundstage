//! The whole engine with a made-up phone around it: what the app will do, without the app.

use crate::phone::{self, Control};
use crate::sony::link;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc::Receiver, Arc};
use std::time::{Duration, Instant};

const XM6: &str = r#"[{"address":"AC800A000001","name":"WH-1000XM6","connected":true,"class":2360324},
    {"address":"AC800A000002","name":"A keyboard","connected":true,"class":1344}]"#;

fn wait(events: &Receiver<Value>, what: &str, ok: impl Fn(&Value) -> bool) -> Value {
    let end = Instant::now() + Duration::from_secs(20);
    let mut seen = Vec::new();
    while let Ok(e) = events.recv_timeout(end.saturating_duration_since(Instant::now())) {
        if ok(&e) {
            return e;
        }
        seen.push(e.to_string().chars().take(300).collect::<String>());
    }
    panic!("never came: {}\n{}", what, seen.join("\n"));
}

/// Level (dB) of a tone on the left and the right after a second of processing.
fn play(hz: f32, side: usize) -> (f32, f32) {
    let (mut input, mut out) = (vec![0f32; 960], vec![0f32; 960]);
    let (mut l, mut r, mut n) = (0f64, 0f64, 0usize);
    for block in 0..100 {
        for i in 0..480 {
            let t = (block * 480 + i) as f32 / 48000.0;
            let v = 0.2 * (t * hz * std::f32::consts::TAU).sin();
            input[i * 2] = if side != 1 { v } else { 0.0 };
            input[i * 2 + 1] = if side != 0 { v } else { 0.0 };
        }
        assert!(phone::audio(&input, &mut out), "no session is running");
        assert!(out.iter().all(|v| v.is_finite() && v.abs() <= 1.0));
        if block >= 50 {
            for f in out.chunks_exact(2) {
                l += (f[0] * f[0]) as f64;
                r += (f[1] * f[1]) as f64;
                n += 1;
            }
        }
    }
    let db = |s: f64| 10.0 * ((s / n as f64).max(1e-12)).log10() as f32;
    (db(l), db(r))
}

/// How much louder (LU) dense, music-like sound comes out than it went in, and the output peak.
fn louder(rms_db: f32) -> (f64, f32) {
    use crate::dsp::fx::dynamics::LoudnessMeter;
    let (mut a, mut b) = (LoudnessMeter::new(48000.0), LoudnessMeter::new(48000.0));
    let mut noise = crate::dsp::Rng::new(5);
    let mut low = [[0f32; 3]; 3]; // pink noise: one shared part, one of each side
    let mut pink = |i: usize| {
        let w = noise.signed() as f32;
        let s: &mut [f32; 3] = &mut low[i];
        s[0] = 0.99765 * s[0] + w * 0.099046;
        s[1] = 0.963 * s[1] + w * 0.2965164;
        s[2] = 0.57 * s[2] + w * 1.0526913;
        s[0] + s[1] + s[2] + w * 0.1848
    };
    let gain = 10f32.powf(rms_db / 20.0) / 1.25;
    let (mut input, mut out, mut peak) = (vec![0f32; 960], vec![0f32; 960], 0f32);
    for block in 0..800 {
        for f in input.chunks_exact_mut(2) {
            let mid = pink(0);
            f[0] = ((mid * 0.85 + pink(1) * 0.5) * gain).clamp(-1.0, 1.0);
            f[1] = ((mid * 0.85 + pink(2) * 0.5) * gain).clamp(-1.0, 1.0);
        }
        assert!(phone::audio(&input, &mut out));
        if block >= 200 {
            for (i, o) in input.chunks_exact(2).zip(out.chunks_exact(2)) {
                a.push(i[0], i[1]);
                b.push(o[0], o[1]);
                peak = peak.max(o[0].abs()).max(o[1].abs());
            }
        }
    }
    (b.short_term().unwrap() - a.short_term().unwrap(), peak)
}

#[test]
fn a_phone_runs_the_whole_engine() {
    // In a process of its own: the other tests expect that no phone is attached.
    if std::env::var_os("SOUNDSTAGE_PHONE").is_none() {
        let run = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::a_phone_runs_the_whole_engine"])
            .args(["--nocapture"])
            .env("SOUNDSTAGE_PHONE", "1")
            .status();
        assert!(run.unwrap().success());
        return;
    }
    let dir = std::env::temp_dir().join(format!("soundstage-core-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    crate::dsp::hrtf_set::set_profile_dir(Some("../../assets/ear-profiles".into()));
    let mut c = phone::start(dir.clone());
    phone::set_devices(crate::jni::paired(XM6));

    // The app's side of the control channel, with headphones that acknowledge everything
    // and say which protocol they speak (what `connect` needs).
    let (to_test, events) = std::sync::mpsc::channel();
    let raw = std::mem::replace(&mut c.events, std::sync::mpsc::channel().1);
    std::thread::spawn(move || {
        for line in raw {
            let e: Value = serde_json::from_str(&line).unwrap();
            if e["type"] == "control" {
                let d = &e["data"];
                let id = d["id"].as_u64().unwrap() as usize;
                match d["do"].as_str().unwrap() {
                    "open" => phone::control(id, Control::Opened),
                    "send" => {
                        let hex = d["hex"].as_str().unwrap();
                        let b: Vec<u8> = (0..hex.len() / 2)
                            .map(|i| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap())
                            .collect();
                        let m = link::decode(&b[1..b.len() - 1]).unwrap();
                        if m.kind != link::TYPE_ACK {
                            let next = 1 - m.sequence;
                            let ack = link::encode(link::TYPE_ACK, next, &[]);
                            phone::control(id, Control::Received(ack));
                            if m.payload[0] == 0 {
                                let info = [1, 0, 0, 2, 0, 0, 0, 0];
                                let r = link::encode(link::TYPE_COMMAND1, m.sequence, &info);
                                phone::control(id, Control::Received(r));
                            }
                        }
                    }
                    _ => {}
                }
            }
            let _ = to_test.send(e);
        }
    });
    let reader = std::io::BufReader::new(c.reader);
    let engine = std::thread::spawn(move || crate::service::serve(reader));
    let send = |v: Value| c.commands.send(v.to_string().into_bytes()).unwrap();
    let state = |what: &str, ok: &dyn Fn(&Value) -> bool| {
        wait(&events, what, |e| e["type"] == "state" && ok(&e["data"]))
    };

    // The headphones become the output, the phone's apps the source; the controls connect.
    send(json!({ "cmd": "refreshDevices" }));
    let s = state("the headphones as output", &|d| {
        d.to_string().contains("AC800A000001")
    });
    assert!(s.to_string().contains("Apps on this phone"), "{}", s);
    wait(&events, "the control channel to open", |e| {
        e["type"] == "control" && e["data"]["do"] == "open"
    });
    wait(&events, "the controls", |e| {
        e["type"] == "log" && e["data"].as_str().unwrap().contains("controls connected")
    });

    // Spatial audio: a sound on the left is louder on the left, and turning the head
    // left moves the music to the right ear.
    send(json!({ "cmd": "setSpatial", "on": true }));
    let end = Instant::now() + Duration::from_secs(20);
    while !phone::audio(&[0.0; 2], &mut [0.0; 2]) {
        assert!(Instant::now() < end, "spatial audio did not start");
        std::thread::sleep(Duration::from_millis(20));
    }
    let (l, r) = play(3000.0, 0);
    assert!(l > r + 3.0, "left {} dB, right {} dB", l, r);

    // As loud as without Soundstage, also for music mastered as loud as it gets.
    for (rms, allowed) in [(-24.0, 1.5), (-14.0, 1.5), (-9.0, 2.5)] {
        let (change, peak) = louder(rms);
        println!("music at {} dB: {:+.1} LU, peak {:.2}", rms, change, peak);
        assert!(
            change > -allowed,
            "music at {} dB loses {:.1} LU",
            rms,
            -change
        );
    }

    let angle = Arc::new(AtomicBool::new(false));
    let (turn, done) = (angle.clone(), Arc::new(AtomicBool::new(false)));
    let quit = done.clone();
    let sensor = std::thread::spawn(move || {
        // What the headphones send for a turn; the axis is the one the sensor turns about.
        while !quit.load(Ordering::Relaxed) {
            let v = if turn.load(Ordering::Relaxed) {
                0.52
            } else {
                0.0
            };
            phone::head(phone::Reading {
                rotation_vector: [0.0, 0.0, v],
                angular_velocity: Some([0.0; 3]),
            });
            std::thread::sleep(Duration::from_millis(40));
        }
    });
    wait(&events, "the head tracker", |e| {
        e["type"] == "log" && e["data"].as_str().unwrap().contains("motion sensor")
    });
    std::thread::sleep(Duration::from_millis(300));
    // Each speaker alone: together, one tone from both can cancel at one ear.
    let ears = || {
        let (a, b) = (play(3000.0, 0), play(3000.0, 1));
        let sum = |x: f32, y: f32| 10.0 * (10f32.powf(x / 10.0) + 10f32.powf(y / 10.0)).log10();
        sum(a.0, b.0) - sum(a.1, b.1)
    };
    let ahead = ears();
    angle.store(true, Ordering::Relaxed);
    std::thread::sleep(Duration::from_millis(500));
    let turned = ears();
    println!(
        "left minus right ear: ahead {:.1} dB, head turned left {:.1} dB",
        ahead, turned
    );
    assert!(ahead.abs() < 2.0, "music ahead is off centre");
    // Seen on the phone (app 0.9): a left turn is a positive reading, and the music then
    // belongs to the right ear.
    assert!(turned < -3.0, "the music follows the head the wrong way");
    send(json!({ "cmd": "recenter" }));
    std::thread::sleep(Duration::from_millis(500));
    let recentred = ears();
    assert!(
        recentred.abs() < 2.0,
        "recentre left the music at {:.1} dB",
        recentred
    );

    // "Find your EQ": heard over live audio or as demo music, and gone again afterwards.
    let audition = |v: Value| {
        send(v);
        state("the EQ comparison", &|_| true);
    };
    let gains = |bass: f64| json!([bass, bass, bass, 0, 0, 0, 0, 0, 0, 0]);
    let before = play(60.0, 2).0;
    audition(json!({ "cmd": "fx.audition", "on": true, "gains": gains(6.0) }));
    let more = play(60.0, 2).0;
    audition(json!({ "cmd": "fx.audition", "on": true, "gains": gains(-6.0) }));
    let less = play(60.0, 2).0;
    assert!(more > less + 5.0, "bass up {} dB, down {} dB", more, less);
    audition(json!({ "cmd": "fx.audition", "on": false }));
    let after = play(60.0, 2).0;
    assert!(
        (after - before).abs() < 0.5,
        "the sound before did not come back"
    );
    let hear = |what: &str| {
        let end = Instant::now() + Duration::from_secs(20);
        let mut out = [0f32; 960];
        while out.iter().all(|v| v.abs() < 0.01) {
            assert!(Instant::now() < end, "{} is silent", what);
            phone::audio(&[0.0; 960], &mut out);
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    send(json!({ "cmd": "fx.audition", "on": true, "gains": gains(0.0), "music": true }));
    state("the demo music", &|d| {
        d["audition"] == "music" && d["testing"] == true
    });
    hear("the demo music");
    send(json!({ "cmd": "fx.audition", "on": false }));
    state("live audio again", &|d| {
        d["audition"].is_null() && d["isOn"] == true
    });

    // The test sound plays without any app playing.
    send(json!({ "cmd": "testSound" }));
    hear("the test sound");

    send(json!({ "cmd": "shutdown" }));
    assert_eq!(engine.join().unwrap(), 0);
    done.store(true, Ordering::Relaxed);
    sensor.join().unwrap();
    assert!(!phone::audio(&[0.0; 2], &mut [0.0; 2]));
    assert!(dir.join("settings.json").exists());
    let _ = std::fs::remove_dir_all(&dir);
}
