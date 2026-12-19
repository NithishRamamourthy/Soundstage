//! Orientation filter: adaptive smoothing, recenter, gentle drift correction and axis
//! mapping.
//!
//! Ported from sony-head-tracker by Nicholas Slattery and contributors (MIT License,
//! see NOTICE.md).

use super::math::*;

#[derive(Clone, Copy, Debug)]
pub struct FilterConfig {
    pub smoothing: f64,
    pub fast_movement_radians_per_second: f64,
    pub drift_correction_per_second: f64,
    /// Default convention: YXZ axis order with X and Z inverted, which gives correct head
    /// tracking on the WH-1000XM5 and later.
    pub axes: AxisMapping,
}

impl Default for FilterConfig {
    fn default() -> Self {
        FilterConfig {
            smoothing: 0.18,
            fast_movement_radians_per_second: 2.5,
            drift_correction_per_second: 0.002,
            axes: AxisMapping { source: [1, 0, 2], sign: [-1.0, 1.0, -1.0] },
        }
    }
}

/// One reading from the headphones' motion sensor.
#[derive(Clone, Copy, Debug, Default)]
pub struct MotionSample {
    pub rotation_vector: Vec3,
    pub angular_velocity: Option<Vec3>,
    /// Seconds on a monotonic clock.
    pub received_at: f64,
}

#[derive(Default)]
pub struct OrientationFilter {
    config: FilterConfig,
    filtered: Quaternion,
    center: Quaternion,
    drift: Quaternion,
    gyro_bias: Vec3,
    integrated_drift: Vec3,
    initialized: bool,
    recenter_pending: bool,
    last: f64,
}

impl OrientationFilter {
    pub fn new(config: FilterConfig) -> Self {
        OrientationFilter { config, ..Default::default() }
    }

    /// Returns the head orientation for a sample, as Euler angles in degrees.
    pub fn process(&mut self, sample: &MotionSample) -> Euler {
        let rotation = remap(sample.rotation_vector, &self.config.axes);
        // Missing angular velocity counts as zero for the still-detection heuristic, so an
        // orientation-only device simply goes without drift correction.
        let angular = sample.angular_velocity.map(|v| remap(v, &self.config.axes)).unwrap_or_default();
        let raw = rotation_vector_to_quaternion(rotation);
        if !self.initialized {
            self.filtered = raw;
            self.center = raw;
            self.last = sample.received_at;
            self.initialized = true;
        }
        if self.recenter_pending {
            self.center = raw;
            self.drift = Quaternion::default();
            self.gyro_bias = Vec3::default();
            self.integrated_drift = Vec3::default();
            self.recenter_pending = false;
        }
        let dt = (sample.received_at - self.last).clamp(0.0, 0.1);
        self.last = sample.received_at;
        let speed = angular.length();
        let fast = (speed / self.config.fast_movement_radians_per_second.max(0.01)).clamp(0.0, 1.0);
        let alpha = (self.config.smoothing + (1.0 - self.config.smoothing) * fast).clamp(0.001, 1.0);
        self.filtered = slerp(self.filtered, raw, alpha);
        // Estimate only a tiny gyro bias while nearly still. Never pull a deliberately held
        // pose toward the centre.
        if speed < 0.08 && self.config.drift_correction_per_second > 0.0 {
            let adapt = (self.config.drift_correction_per_second * dt).clamp(0.0, 0.01);
            self.gyro_bias.x += (angular.x - self.gyro_bias.x) * adapt;
            self.gyro_bias.y += (angular.y - self.gyro_bias.y) * adapt;
            self.gyro_bias.z += (angular.z - self.gyro_bias.z) * adapt;
            self.integrated_drift.x += self.gyro_bias.x * dt;
            self.integrated_drift.y += self.gyro_bias.y * dt;
            self.integrated_drift.z += self.gyro_bias.z * dt;
            self.drift = rotation_vector_to_quaternion(self.integrated_drift);
        }
        let orientation = multiply(conjugate(self.drift), multiply(conjugate(self.center), self.filtered));
        quaternion_to_euler(orientation)
    }
}
