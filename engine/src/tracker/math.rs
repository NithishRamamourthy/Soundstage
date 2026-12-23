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
        Quaternion {
            w: 1.0,
            x: 0.0,
            y: 0.0,
            z: 0.0,
        }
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
    Quaternion {
        w: q.w / n,
        x: q.x / n,
        y: q.y / n,
        z: q.z / n,
    }
}

pub fn conjugate(q: Quaternion) -> Quaternion {
    Quaternion {
        w: q.w,
        x: -q.x,
        y: -q.y,
        z: -q.z,
    }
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
    normalize(Quaternion {
        w: (angle / 2.0).cos(),
        x: v.x * s,
        y: v.y * s,
        z: v.z * s,
    })
}

pub fn quaternion_to_rotation_vector(q: Quaternion) -> Vec3 {
    let mut q = normalize(q);
    if q.w < 0.0 {
        q = Quaternion {
            w: -q.w,
            x: -q.x,
            y: -q.y,
            z: -q.z,
        };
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
    Euler {
        yaw: siny.atan2(cosy) * d,
        pitch: sinp.asin() * d,
        roll: sinr.atan2(cosr) * d,
    }
}

pub fn slerp(a: Quaternion, b: Quaternion, t: f64) -> Quaternion {
    let a = normalize(a);
    let mut b = normalize(b);
    let t = t.clamp(0.0, 1.0);
    let mut dot = a.w * b.w + a.x * b.x + a.y * b.y + a.z * b.z;
    if dot < 0.0 {
        b = Quaternion {
            w: -b.w,
            x: -b.x,
            y: -b.y,
            z: -b.z,
        };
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
    Vec3::new(
        v.get(m.source[0]) * m.sign[0],
        v.get(m.source[1]) * m.sign[1],
        v.get(m.source[2]) * m.sign[2],
    )
}

// ---- Additions for the quaternion head pose (Soundstage) ----

impl Vec3 {
    pub fn scale(&self, k: f64) -> Vec3 {
        Vec3::new(self.x * k, self.y * k, self.z * k)
    }
    pub fn is_finite(&self) -> bool {
        self.x.is_finite() && self.y.is_finite() && self.z.is_finite()
    }
}

impl Quaternion {
    #[cfg(test)]
    pub fn new(w: f64, x: f64, y: f64, z: f64) -> Self {
        Quaternion { w, x, y, z }
    }
    pub fn norm(&self) -> f64 {
        (self.w * self.w + self.x * self.x + self.y * self.y + self.z * self.z).sqrt()
    }
    pub fn is_finite(&self) -> bool {
        self.w.is_finite() && self.x.is_finite() && self.y.is_finite() && self.z.is_finite()
    }
}

pub fn dot(a: Quaternion, b: Quaternion) -> f64 {
    a.w * b.w + a.x * b.x + a.y * b.y + a.z * b.z
}

/// Smallest rotation angle (radians, 0..pi) that takes `a` to `b`; q and -q are the same
/// rotation.
pub fn angle_between(a: Quaternion, b: Quaternion) -> f64 {
    let d = dot(normalize(a), normalize(b)).abs().min(1.0);
    2.0 * d.acos()
}

/// The inverse of `quaternion_to_euler`: yaw about Z, then pitch about Y, then roll about
/// X (degrees).
pub fn euler_to_quaternion(e: Euler) -> Quaternion {
    let r = std::f64::consts::PI / 180.0;
    let (sy, cy) = (e.yaw * r * 0.5).sin_cos();
    let (sp, cp) = (e.pitch * r * 0.5).sin_cos();
    let (sr, cr) = (e.roll * r * 0.5).sin_cos();
    normalize(Quaternion {
        w: cr * cp * cy + sr * sp * sy,
        x: sr * cp * cy - cr * sp * sy,
        y: cr * sp * cy + sr * cp * sy,
        z: cr * cp * sy - sr * sp * cy,
    })
}

/// Scales the rotation `q` describes by `k` (q^k), along the shortest path.
pub fn power(q: Quaternion, k: f64) -> Quaternion {
    rotation_vector_to_quaternion(quaternion_to_rotation_vector(q).scale(k))
}

/// The part of `q` that turns about the vertical (Z) axis: swing-twist decomposition.
/// Stable for any pitch and roll; identity when the twist is undefined (head pointing
/// straight up or down).
pub fn twist_z(q: Quaternion) -> Quaternion {
    let q = normalize(q);
    let n = (q.w * q.w + q.z * q.z).sqrt();
    if n < 1e-9 {
        return Quaternion::default();
    }
    Quaternion {
        w: q.w / n,
        x: 0.0,
        y: 0.0,
        z: q.z / n,
    }
}

/// Rotates the vector `v` by `q` (q v q^-1).
pub fn rotate(q: Quaternion, v: Vec3) -> Vec3 {
    let p = Quaternion {
        w: 0.0,
        x: v.x,
        y: v.y,
        z: v.z,
    };
    let q = normalize(q);
    // Not `multiply`, which would normalise the pure quaternion.
    let mul = |a: Quaternion, b: Quaternion| Quaternion {
        w: a.w * b.w - a.x * b.x - a.y * b.y - a.z * b.z,
        x: a.w * b.x + a.x * b.w + a.y * b.z - a.z * b.y,
        y: a.w * b.y - a.x * b.z + a.y * b.w + a.z * b.x,
        z: a.w * b.z + a.x * b.y - a.y * b.x + a.z * b.w,
    };
    let r = mul(mul(q, p), conjugate(q));
    Vec3::new(r.x, r.y, r.z)
}

/// Body-frame angular velocity (rad/s) that turns `from` into `to` in `seconds`.
pub fn angular_velocity(from: Quaternion, to: Quaternion, seconds: f64) -> Vec3 {
    if seconds <= 0.0 {
        return Vec3::default();
    }
    quaternion_to_rotation_vector(multiply(conjugate(from), to)).scale(1.0 / seconds)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    fn close(a: f64, b: f64, tol: f64) -> bool {
        (a - b).abs() <= tol
    }

    fn same_rotation(a: Quaternion, b: Quaternion) -> bool {
        angle_between(a, b) < 1e-9
    }

    #[test]
    fn multiply_composes_rotations() {
        let a = rotation_vector_to_quaternion(Vec3::new(0.0, 0.0, PI / 4.0));
        let ab = multiply(a, a);
        let e = quaternion_to_euler(ab);
        assert!(close(e.yaw, 90.0, 1e-9));
        // Identity is neutral and q * conj(q) is identity.
        assert!(same_rotation(multiply(a, Quaternion::default()), a));
        assert!(same_rotation(
            multiply(a, conjugate(a)),
            Quaternion::default()
        ));
        // Non-commutative for different axes.
        let b = rotation_vector_to_quaternion(Vec3::new(PI / 2.0, 0.0, 0.0));
        assert!(!same_rotation(multiply(a, b), multiply(b, a)));
    }

    #[test]
    fn conjugate_is_inverse_and_normalize_makes_unit() {
        let q = normalize(Quaternion::new(2.0, 1.0, -3.0, 0.5));
        assert!(close(q.norm(), 1.0, 1e-12));
        let c = conjugate(q);
        assert_eq!(c.w, q.w);
        assert_eq!(c.x, -q.x);
        assert!(same_rotation(multiply(c, q), Quaternion::default()));
        // A degenerate quaternion normalizes to identity rather than NaN.
        let z = normalize(Quaternion::new(0.0, 0.0, 0.0, 0.0));
        assert_eq!(z, Quaternion::default());
    }

    #[test]
    fn slerp_takes_shortest_path() {
        let a = rotation_vector_to_quaternion(Vec3::new(0.0, 0.0, 170f64.to_radians()));
        let b = rotation_vector_to_quaternion(Vec3::new(0.0, 0.0, -170f64.to_radians()));
        // Halfway between +170 and -170 the short way is 180, not 0.
        let mid = slerp(a, b, 0.5);
        let e = quaternion_to_euler(mid);
        assert!(close(e.yaw.abs(), 180.0, 1e-6), "yaw {}", e.yaw);
        // Sign-flipped input is the same rotation, and slerp still goes the short way.
        let neg = Quaternion::new(-b.w, -b.x, -b.y, -b.z);
        let mid2 = slerp(a, neg, 0.5);
        assert!(same_rotation(mid, mid2));
        assert!(same_rotation(slerp(a, b, 0.0), a));
        assert!(same_rotation(slerp(a, b, 1.0), b));
        assert!(close(slerp(a, b, 0.3).norm(), 1.0, 1e-12));
    }

    #[test]
    fn euler_round_trips_away_from_gimbal_lock() {
        for &yaw in &[-179.0, -120.0, -45.0, 0.0, 30.0, 90.0, 150.0, 179.0] {
            for &pitch in &[-80.0, -30.0, 0.0, 25.0, 80.0] {
                for &roll in &[-170.0, -60.0, 0.0, 10.0, 120.0] {
                    let e = Euler { yaw, pitch, roll };
                    let back = quaternion_to_euler(euler_to_quaternion(e));
                    assert!(close(back.yaw, yaw, 1e-7), "{:?} -> {:?}", e, back);
                    assert!(close(back.pitch, pitch, 1e-7), "{:?} -> {:?}", e, back);
                    assert!(close(back.roll, roll, 1e-7), "{:?} -> {:?}", e, back);
                }
            }
        }
    }

    #[test]
    fn rotation_vector_round_trip_and_power() {
        let v = Vec3::new(0.3, -0.2, 1.1);
        let back = quaternion_to_rotation_vector(rotation_vector_to_quaternion(v));
        assert!(
            close(back.x, v.x, 1e-12) && close(back.y, v.y, 1e-12) && close(back.z, v.z, 1e-12)
        );
        let q = rotation_vector_to_quaternion(Vec3::new(0.0, 0.0, 0.4));
        assert!(close(
            quaternion_to_euler(power(q, 2.0)).yaw,
            0.8f64.to_degrees(),
            1e-9
        ));
        assert!(same_rotation(power(q, 0.0), Quaternion::default()));
    }

    #[test]
    fn twist_extracts_yaw_only() {
        let q = euler_to_quaternion(Euler {
            yaw: 40.0,
            pitch: 0.0,
            roll: 0.0,
        });
        assert!(same_rotation(twist_z(q), q));
        let tilted = euler_to_quaternion(Euler {
            yaw: 0.0,
            pitch: 20.0,
            roll: -15.0,
        });
        assert!(angle_between(twist_z(tilted), Quaternion::default()) < 0.05);
        // Pure pitch has no twist at all.
        let p = euler_to_quaternion(Euler {
            yaw: 0.0,
            pitch: 30.0,
            roll: 0.0,
        });
        assert!(same_rotation(twist_z(p), Quaternion::default()));
    }

    #[test]
    fn rotate_turns_vectors() {
        let q = rotation_vector_to_quaternion(Vec3::new(0.0, 0.0, PI / 2.0));
        let v = rotate(q, Vec3::new(1.0, 0.0, 0.0));
        assert!(close(v.x, 0.0, 1e-12) && close(v.y, 1.0, 1e-12) && close(v.z, 0.0, 1e-12));
        let w = Vec3::new(0.3, -1.0, 2.0);
        assert!(close(rotate(q, w).length(), w.length(), 1e-12));
    }

    #[test]
    fn angular_velocity_undoes_a_body_rotation() {
        let q = euler_to_quaternion(Euler {
            yaw: 10.0,
            pitch: 5.0,
            roll: -3.0,
        });
        let w = Vec3::new(0.2, -0.4, 1.5);
        let q2 = multiply(q, rotation_vector_to_quaternion(w.scale(0.05)));
        let est = angular_velocity(q, q2, 0.05);
        assert!(close(est.x, w.x, 1e-9) && close(est.y, w.y, 1e-9) && close(est.z, w.z, 1e-9));
        assert!(close(angle_between(q, q2), w.length() * 0.05, 1e-9));
    }
}
