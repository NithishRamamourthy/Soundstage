// HeadPose: tracker samples to the smoothed, recentred pose the renderer reads. HeadPose
// keeps its own clock, so these tests space samples more than 0.25 s apart, where the
// velocity estimate resets to zero, and use large render steps so the smoothing settles:
// that keeps every expected value exact regardless of how fast the machine runs.
using System;
using System.Threading;
using Soundstage.Engine;
using Xunit;

namespace Soundstage.Tests
{
    public class HeadPoseTests
    {
        const int Apart = 300; // ms; more than the 0.25 s velocity window

        static HeadPose Pose(bool autoCenter = false)
        {
            return new HeadPose { AutoCenter = autoCenter, PredictSeconds = 0 };
        }

        static double Yaw(HeadPose p, double dt = 1.0)
        {
            p.GetPose(dt, out double yaw, out _, out _);
            return yaw;
        }

        [Fact]
        public void NoSamplesMeansStraightAhead()
        {
            var p = Pose();
            p.GetPose(1.0, out double y, out double pi, out double r);
            Assert.Equal(0, y);
            Assert.Equal(0, pi);
            Assert.Equal(0, r);
        }

        [Fact]
        public void FirstSampleDefinesFront()
        {
            var p = Pose();
            p.OnSample(40, 10, -5);
            p.GetPose(1.0, out double y, out double pi, out double r);
            Assert.Equal(0, y, 9);
            Assert.Equal(0, pi, 9);
            Assert.Equal(0, r, 9);
            Assert.Equal(1, p.SampleCount);
        }

        [Fact]
        public void LaterSamplesAreRelativeToFront()
        {
            var p = Pose();
            p.OnSample(40, 10, -5);
            Thread.Sleep(Apart);
            p.OnSample(65, 0, 5);
            p.GetPose(1.0, out double y, out double pi, out double r);
            Assert.Equal(25, y, 6);
            Assert.Equal(-10, pi, 6);
            Assert.Equal(10, r, 6);
        }

        [Fact]
        public void YawIsUnwrappedAcrossTheBackOfTheCircle()
        {
            var p = Pose();
            p.OnSample(170, 0, 0);
            Thread.Sleep(Apart);
            p.OnSample(-170, 0, 0); // 20 degrees further right, not 340 to the left
            Assert.Equal(20, Yaw(p), 6);
        }

        [Fact]
        public void SmoothingFollowsAnExponentialStep()
        {
            var p = Pose();
            p.OnSample(0, 0, 0);
            Thread.Sleep(Apart);
            p.OnSample(20, 0, 0);
            // One smoothing time constant gets 1 - 1/e of the way there.
            Assert.Equal(20 * (1 - Math.Exp(-1)), Yaw(p, p.SmoothSeconds), 6);
            Assert.Equal(20, Yaw(p, 1.0), 6);
        }

        [Fact]
        public void RecenterMakesTheCurrentDirectionFront()
        {
            var p = Pose();
            p.OnSample(0, 0, 0);
            Thread.Sleep(Apart);
            p.OnSample(30, 5, 0);
            Assert.Equal(30, Yaw(p), 6);
            p.Recenter();
            p.GetPose(1.0, out double y, out double pi, out _);
            Assert.Equal(0, y, 6);
            Assert.Equal(0, pi, 6);
        }

        [Fact]
        public void AutoCenterDriftsFrontTowardsTheHead()
        {
            var p = Pose(autoCenter: true);
            p.OnSample(0, 0, 0);
            Thread.Sleep(Apart);
            p.OnSample(24, 0, 0);
            Assert.Equal(24, Yaw(p, 1.0), 6);
            // After that second, front moved 24 * 1 / AutoCenterSeconds toward the head.
            Assert.Equal(24 - 24 / p.AutoCenterSeconds, Yaw(p, 1.0), 6);
        }

        [Fact]
        public void DisabledTrackingHoldsStraightAhead()
        {
            var p = Pose();
            p.Enabled = false;
            p.OnSample(0, 0, 0);
            Thread.Sleep(Apart);
            p.OnSample(45, 0, 0);
            Assert.Equal(0, Yaw(p), 9);
        }

        [Fact]
        public void FlippingAnAxisMirrorsIt()
        {
            var p = Pose();
            p.OnSample(0, 0, 0);
            Thread.Sleep(Apart);
            p.OnSample(15, 0, 0);
            Assert.Equal(15, Yaw(p), 6);
            p.FlipSign('y');
            Assert.Equal(-15, Yaw(p), 6);
        }

        [Fact]
        public void ResetForgetsFront()
        {
            var p = Pose();
            p.OnSample(0, 0, 0);
            Thread.Sleep(Apart);
            p.OnSample(50, 0, 0);
            Assert.Equal(50, Yaw(p), 6);
            p.Reset();
            p.OnSample(80, 0, 0); // defines front again
            Assert.Equal(0, Yaw(p), 6);
        }
    }
}
