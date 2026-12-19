//! Quaternion, Euler and axis-remap maths for the head tracker.
//!
//! Ported from sony-head-tracker by Nicholas Slattery and contributors (MIT License,
//! see NOTICE.md).

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec3 {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

impl Vec3 {
    pub fn new(x: f64, y: f64, z: f64) -> Self {
        Vec3 { x, y, z }
    }
    pub fn get(&self, i: usize) -> f64 {
        match i {
            0 => self.x,
            1 => self.y,
            _ => self.z,
        }
    }
    pub fn set(&mut self, i: usize, v: f64) {
        match i {
            0 => self.x = v,
            1 => self.y = v,
            _ => self.z = v,
        }
    }
    pub fn length(&self) -> f64 {
        (self.x * self.x + self.y * self.y + self.z * self.z).sqrt()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quaternion {
    pub w: f64,
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

impl Default for Quaternion {
    fn default() -> Self {
        Quaternion { w: 1.0, x: 0.0, y: 0.0, z: 0.0 }
    }
}

/// Degrees.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Euler {
    pub yaw: f64,
    pub pitch: f64,
    pub roll: f64,
}

/// Which source axis feeds each output axis, and its sign.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AxisMapping {
    pub source: [usize; 3],
    pub sign: [f64; 3],
}

pub fn normalize(q: Quaternion) -> Quaternion {
    let n = (q.w * q.w + q.x * q.x + q.y * q.y + q.z * q.z).sqrt();
    if n < 1e-12 {
        return Quaternion::default();
    }
    Quaternion { w: q.w / n, x: q.x / n, y: q.y / n, z: q.z / n }
}

pub fn conjugate(q: Quaternion) -> Quaternion {
    Quaternion { w: q.w, x: -q.x, y: -q.y, z: -q.z }
}

pub fn multiply(a: Quaternion, b: Quaternion) -> Quaternion {
    normalize(Quaternion {
        w: a.w * b.w - a.x * b.x - a.y * b.y - a.z * b.z,
        x: a.w * b.x + a.x * b.w + a.y * b.z - a.z * b.y,
        y: a.w * b.y - a.x * b.z + a.y * b.w + a.z * b.x,
        z: a.w * b.z + a.x * b.y - a.y * b.x + a.z * b.w,
    })
}

pub fn rotation_vector_to_quaternion(v: Vec3) -> Quaternion {
    let angle = v.length();
    if angle < 1e-12 {
        return Quaternion::default();
    }
    let s = (angle / 2.0).sin() / angle;
    normalize(Quaternion { w: (angle / 2.0).cos(), x: v.x * s, y: v.y * s, z: v.z * s })
}

pub fn quaternion_to_rotation_vector(q: Quaternion) -> Vec3 {
    let mut q = normalize(q);
    if q.w < 0.0 {
        q = Quaternion { w: -q.w, x: -q.x, y: -q.y, z: -q.z };
    }
    let half = q.w.clamp(-1.0, 1.0).acos();
    let s = half.sin();
    if s.abs() < 1e-12 {
        return Vec3::default();
    }
    let f = 2.0 * half / s;
    Vec3::new(q.x * f, q.y * f, q.z * f)
}

/// Android head axes: X right, Y forward, Z up. Yaw is around Z.
pub fn quaternion_to_euler(q: Quaternion) -> Euler {
    let q = normalize(q);
    let sinr = 2.0 * (q.w * q.x + q.y * q.z);
    let cosr = 1.0 - 2.0 * (q.x * q.x + q.y * q.y);
    let sinp = (2.0 * (q.w * q.y - q.z * q.x)).clamp(-1.0, 1.0);
    let siny = 2.0 * (q.w * q.z + q.x * q.y);
    let cosy = 1.0 - 2.0 * (q.y * q.y + q.z * q.z);
    let d = 180.0 / std::f64::consts::PI;
    Euler { yaw: siny.atan2(cosy) * d, pitch: sinp.asin() * d, roll: sinr.atan2(cosr) * d }
}

pub fn slerp(a: Quaternion, b: Quaternion, t: f64) -> Quaternion {
    let a = normalize(a);
    let mut b = normalize(b);
    let t = t.clamp(0.0, 1.0);
    let mut dot = a.w * b.w + a.x * b.x + a.y * b.y + a.z * b.z;
    if dot < 0.0 {
        b = Quaternion { w: -b.w, x: -b.x, y: -b.y, z: -b.z };
        dot = -dot;
    }
    if dot > 0.9995 {
        return normalize(Quaternion {
            w: a.w + t * (b.w - a.w),
            x: a.x + t * (b.x - a.x),
            y: a.y + t * (b.y - a.y),
            z: a.z + t * (b.z - a.z),
        });
    }
    let theta = dot.clamp(-1.0, 1.0).acos();
    let scale = theta.sin();
    let aa = ((1.0 - t) * theta).sin() / scale;
    let bb = (t * theta).sin() / scale;
    normalize(Quaternion {
        w: aa * a.w + bb * b.w,
        x: aa * a.x + bb * b.x,
        y: aa * a.y + bb * b.y,
        z: aa * a.z + bb * b.z,
    })
}

pub fn remap(v: Vec3, m: &AxisMapping) -> Vec3 {
    Vec3::new(v.get(m.source[0]) * m.sign[0], v.get(m.source[1]) * m.sign[1], v.get(m.source[2]) * m.sign[2])
}
