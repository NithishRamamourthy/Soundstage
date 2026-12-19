// Binaural.ToHeadFrame: a room-fixed direction seen from a rotated head. Both renderers
// use it, so a sign error here would flip every head movement.
using System;
using Soundstage.Engine;
using Xunit;

namespace Soundstage.Tests
{
    public class HeadFrameTests
    {
        const double Tol = 1e-12;

        static (double x, double y, double z) Frame(double az, double el, double yaw = 0, double pitch = 0, double roll = 0)
        {
            Binaural.ToHeadFrame(az, el, yaw, pitch, roll, out double x, out double y, out double z);
            return (x, y, z);
        }

        [Theory]
        [InlineData(0, 0, 0, 0, 1)]     // straight ahead
        [InlineData(90, 0, 1, 0, 0)]    // right
        [InlineData(-90, 0, -1, 0, 0)]  // left
        [InlineData(180, 0, 0, 0, -1)]  // behind
        [InlineData(0, 90, 0, 1, 0)]    // overhead
        public void UnrotatedHeadSeesRoomDirections(double az, double el, double x, double y, double z)
        {
            var f = Frame(az, el);
            Assert.Equal(x, f.x, 12);
            Assert.Equal(y, f.y, 12);
            Assert.Equal(z, f.z, 12);
        }

        [Fact]
        public void TurningRightMovesAFrontSourceToTheLeft()
        {
            var f = Frame(0, 0, yaw: 90);
            Assert.Equal(-1, f.x, 12);
            Assert.Equal(0, f.z, 12);
        }

        [Fact]
        public void FacingTheSourceCentresIt()
        {
            var f = Frame(30, 0, yaw: 30);
            Assert.Equal(0, f.x, 12);
            Assert.Equal(1, f.z, 12);
        }

        [Fact]
        public void LookingUpMovesAFrontSourceDown()
        {
            var f = Frame(0, 0, pitch: 30);
            Assert.Equal(-0.5, f.y, 12);
            Assert.Equal(Math.Cos(Math.PI / 6), f.z, 12);
        }

        [Fact]
        public void RollingTheRightEarDownRaisesARightSource()
        {
            var f = Frame(90, 0, roll: 30);
            Assert.Equal(Math.Cos(Math.PI / 6), f.x, 12);
            Assert.Equal(0.5, f.y, 12);
        }

        [Fact]
        public void RotationKeepsUnitLength()
        {
            var rng = new Random(3);
            for (int i = 0; i < 1000; i++)
            {
                var f = Frame(rng.NextDouble() * 360 - 180, rng.NextDouble() * 180 - 90,
                    rng.NextDouble() * 360 - 180, rng.NextDouble() * 180 - 90, rng.NextDouble() * 180 - 90);
                Assert.InRange(f.x * f.x + f.y * f.y + f.z * f.z, 1 - Tol, 1 + Tol);
            }
        }
    }
}
