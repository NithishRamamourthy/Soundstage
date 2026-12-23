// OutputWatch: the classic engine's Windows output notice. The same cases as the Rust
// engine's tests in engine/src/service/output_route.rs.
using Soundstage.Engine;
using Xunit;

namespace Soundstage.Tests
{
    public class OutputWatchTests
    {
        const long Settle = OutputWatch.SettleMs;

        static OutputWatch Showing(string device)
        {
            var w = new OutputWatch();
            w.Observe(0, device, "cableA");
            Assert.Equal(OutputSeen.Show, w.Observe(Settle, device, "cableA"));
            return w;
        }

        [Fact]
        public void ANoticeWaitsForTheChangeToSettle()
        {
            var w = new OutputWatch();
            Assert.Equal(OutputSeen.Nothing, w.Observe(0, "cableA", "cableA"));
            Assert.Equal(OutputSeen.Nothing, w.Observe(100, "speakers", "cableA"));
            Assert.True(w.Settling);
            Assert.Equal(OutputSeen.Nothing, w.Observe(100 + Settle - 1, "speakers", "cableA"));
            Assert.Equal(OutputSeen.Show, w.Observe(100 + Settle, "speakers", "cableA"));
            Assert.Equal("speakers", w.Shown);
            Assert.False(w.Settling);
            Assert.Equal(OutputSeen.Nothing, w.Observe(5000, "speakers", "cableA"));
        }

        [Fact]
        public void ABriefFlipRaisesNothing()
        {
            var w = new OutputWatch();
            w.Observe(0, "speakers", "cableA");
            Assert.Equal(OutputSeen.Nothing, w.Observe(400, "cableA", "cableA"));
            Assert.Equal(OutputSeen.Nothing, w.Observe(3000, "cableA", "cableA"));
            w.Observe(3100, "speakers", "cableA");
            w.Observe(3600, "monitor", "cableA");
            Assert.Equal(OutputSeen.Nothing, w.Observe(3600 + Settle - 1, "monitor", "cableA"));
            Assert.Equal(OutputSeen.Show, w.Observe(3600 + Settle, "monitor", "cableA"));
        }

        [Fact]
        public void TheNoticeGoesWhenWindowsComesBackOrRoutingEnds()
        {
            var w = Showing("speakers");
            Assert.Equal(OutputSeen.Hide, w.Observe(Settle + 10, "cableA", "cableA"));
            Assert.Null(w.Shown);
            w.Observe(10_000, "speakers", "cableA");
            w.Observe(20_000, "speakers", "cableA");
            Assert.Equal(OutputSeen.Hide, w.Observe(20_001, "speakers", null));
            Assert.Equal(OutputSeen.Nothing, w.Observe(30_000, null, "cableA"));
        }

        [Fact]
        public void KeepIsNotAskedAboutAgainUntilSomethingChanges()
        {
            var w = Showing("speakers");
            Assert.Equal("speakers", w.Keep());
            Assert.Null(w.Shown);
            Assert.Equal("speakers", w.Kept);
            Assert.Equal(OutputSeen.Nothing, w.Observe(60_000, "speakers", "cableA"));
            Assert.Equal(OutputSeen.Nothing, w.Observe(90_000, "speakers", "cableA"));
            Assert.Null(w.Keep());
            w.Observe(100_000, "monitor", "cableA");
            Assert.Equal(OutputSeen.Show, w.Observe(100_000 + Settle, "monitor", "cableA"));
            Assert.Null(w.Kept);
        }

        [Fact]
        public void KeepEndsWhenWindowsReturnsOrSpatialAudioIsToggled()
        {
            var w = Showing("speakers");
            w.Keep();
            w.Observe(5000, "cableA", "cableA");
            Assert.Null(w.Kept);
            w.Observe(6000, "speakers", "cableA");
            Assert.Equal(OutputSeen.Show, w.Observe(6000 + Settle, "speakers", "cableA"));
            w.Keep();
            Assert.False(w.Reset());
            Assert.Null(w.Kept);
            w.Observe(20_000, "phones", "cableA");
            w.Observe(20_000 + Settle, "phones", "cableA");
            Assert.True(w.Reset());
        }

        [Fact]
        public void SwitchBackTakesTheNoticeDown()
        {
            var w = Showing("speakers");
            Assert.True(w.SwitchedBack());
            Assert.False(w.SwitchedBack());
            Assert.Equal(OutputSeen.Nothing, w.Observe(Settle + 50, "cableA", "cableA"));
        }

        [Fact]
        public void KeepRemembersTheChosenOutputButNeverACaptureDevice()
        {
            Assert.Equal("monitor", OutputWatch.RememberKept("monitor", "cableA", "cableA"));
            Assert.Equal("phones", OutputWatch.RememberKept("phones", "cableA", "cableA"));
            Assert.Null(OutputWatch.RememberKept("cableA", "cableA", "cableA"));
            Assert.Null(OutputWatch.RememberKept("cableB", "cableA", "cableB"));
            Assert.Null(OutputWatch.RememberKept("", "cableA", null));
        }
    }
}
