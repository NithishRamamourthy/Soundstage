// OutputChoice: which device the spatial mix plays on as headphones connect and disconnect,
// plus the status texts that go with headphones that are not Sony's.
using System.Collections.Generic;
using System.Linq;
using Soundstage.Engine;
using Xunit;

namespace Soundstage.Tests
{
    public class OutputChoiceTests
    {
        static AudioDeviceInfo Dev(string id, string name, uint formFactor) =>
            new AudioDeviceInfo { Id = id, Name = name, Kind = OutputChoice.KindOf(name, formFactor) };

        static readonly AudioDeviceInfo
            Laptop = Dev("laptop", "Speakers (Realtek(R) Audio)", 1),
            Steam = Dev("steam", "Speakers (Steam Streaming Speakers)", 1),
            Buds = Dev("buds", "Headphones (Galaxy Buds3 Pro)", 3),
            Jbl = Dev("jbl", "Headphones (JBL Go 4)", 3),
            Usb = Dev("usb", "Headset (USB Audio)", 5),
            HandsFree = Dev("hf", "Headset (Galaxy Buds3 Pro Hands-Free AG Audio)", 5),
            FakePhones = Dev("fake", "Headphones (Virtual Audio Driver)", 3),
            Sony = Dev("sony", "WH-1000XM6", 0);

        static string Choose(AudioDeviceInfo[] found, string saved = "laptop", string picked = null, string current = null, string source = "steam", AudioDeviceInfo[] before = null) =>
            OutputChoice.Choose(found, saved, picked, current, source, (before ?? found).Select(d => d.Id).ToHashSet())?.Id;

        [Fact]
        public void KindsComeFromTheFormFactorAndVirtualNamesWin()
        {
            Assert.Equal(new[] { "speakers", "virtual", "headphones", "headset", "virtual", "other" },
                new[] { Laptop, Steam, Buds, Usb, FakePhones, Sony }.Select(d => d.Kind));
            Assert.Equal("other", OutputChoice.KindOf("Digital Output", null));
        }

        [Fact]
        public void ConnectedHeadphonesReplaceSavedSpeakersUntilTheyDisconnect()
        {
            var without = new[] { Laptop, Steam };
            var with = new[] { Laptop, Steam, Buds };
            Assert.Equal("laptop", Choose(without));
            Assert.Equal("buds", Choose(with, current: "laptop", before: without));
            Assert.Equal("buds", Choose(with, current: "buds"));
            Assert.Equal("laptop", Choose(without, current: "buds", before: with));
            Assert.Equal("buds", Choose(with, current: "laptop", before: without));
        }

        [Fact]
        public void AnOutputPickedInThisRunIsKeptWhileItIsPresent()
        {
            var with = new[] { Laptop, Steam, Buds };
            Assert.Equal("laptop", Choose(with, picked: "laptop", current: "laptop", before: new[] { Laptop, Steam }));
            Assert.Equal("buds", Choose(new[] { Steam, Buds }, picked: "laptop", current: "laptop", before: with));
        }

        [Fact]
        public void SavedHeadphonesWinOverOthers()
        {
            var all = new[] { Laptop, Steam, Buds, Usb };
            Assert.Equal("usb", Choose(all, saved: "usb", current: "buds", before: new[] { Laptop, Steam, Buds }));
            Assert.Equal("buds", Choose(all, saved: "buds", before: new[] { Laptop, Steam, Buds }));
        }

        [Fact]
        public void HeadphonesComeBeforeHeadsetsAndNewOnesFirst()
        {
            Assert.Equal("buds", Choose(new[] { Usb, Laptop, Buds }));
            Assert.Equal("usb", Choose(new[] { Laptop, Usb }));
            Assert.Equal("buds", Choose(new[] { Jbl, Buds }, current: "jbl", before: new[] { Jbl }));
            // Nothing new: the one in use stays, whatever the order.
            Assert.Equal("buds", Choose(new[] { Jbl, Buds }, current: "buds"));
        }

        [Fact]
        public void VirtualHandsFreeAndTheSourceAreNeverPicked()
        {
            Assert.Equal("laptop", Choose(new[] { Laptop, Steam, FakePhones, HandsFree }, before: new[] { Laptop }));
            Assert.Equal("laptop", Choose(new[] { Laptop, Buds }, source: "buds", before: new[] { Laptop }));
            Assert.Null(Choose(new[] { Steam, FakePhones }, saved: null));
        }

        [Fact]
        public void WithoutHeadphonesTheCurrentOutputOrASonyNameIsUsed()
        {
            Assert.Equal("laptop", Choose(new[] { Sony, Laptop }, saved: null, current: "laptop"));
            Assert.Equal("sony", Choose(new[] { Laptop, Sony }, saved: null));
            Assert.Null(Choose(new[] { Laptop }, saved: null));
        }

        [Fact]
        public void WindowsMovingToAdoptedHeadphonesIsUndoneOnce()
        {
            var w = new OutputWatch();
            Assert.False(w.Adopt(0, "buds", "cable"));
            Assert.Equal(OutputSeen.SwitchBack, w.Observe(500, "buds", "cable"));
            Assert.Equal(OutputSeen.Nothing, w.Observe(1000, "buds", "cable"));
            Assert.Equal(OutputSeen.Show, w.Observe(1000 + OutputWatch.SettleMs, "buds", "cable"));
        }

        [Fact]
        public void ALaterMoveToTheHeadphonesIsTheUsersAndIsOnlyAskedAbout()
        {
            var w = new OutputWatch();
            // Windows had already moved, and starting the session routed it back.
            w.Adopt(0, "buds", "buds");
            Assert.Equal(OutputSeen.Nothing, w.Observe(500, "buds", "cable"));
            w = new OutputWatch();
            w.Adopt(0, "buds", "cable");
            Assert.Equal(OutputSeen.Nothing, w.Observe(OutputWatch.AdoptMs + 1, "buds", "cable"));
        }

        [Fact]
        public void AnOutputKeptInThisSessionIsNotSwitchedBack()
        {
            var w = new OutputWatch();
            w.Observe(0, "monitor", "cable");
            w.Observe(OutputWatch.SettleMs, "monitor", "cable");
            w.Keep();
            w.Adopt(2000, "buds", "monitor");
            Assert.Equal(OutputSeen.Nothing, w.Observe(2500, "buds", "cable"));
        }

        [Fact]
        public void AdoptingTakesDownTheNoticeAboutTheseHeadphones()
        {
            var w = new OutputWatch();
            w.Observe(0, "buds", "cable");
            w.Observe(OutputWatch.SettleMs, "buds", "cable");
            Assert.False(w.Adopt(2000, "jbl", "buds"));
            Assert.True(w.Adopt(2000, "buds", "buds"));
            Assert.Null(w.Shown);
        }

        [Theory]
        [InlineData(true, 0, 1, "On · looking for head tracker", false)]
        [InlineData(true, 0, 4, "On · no head tracking", true)]
        [InlineData(true, 60, 1, "On · head tracking active", false)]
        [InlineData(false, 0, 4, "On · head tracking off", false)]
        public void TrackingIsActiveOnlyWhenSamplesArrive(bool tracking, double rate, double seconds, string text, bool missing)
        {
            Assert.Equal(text, EngineHost.RunningStatus(false, tracking, rate, seconds, out bool gotMissing));
            Assert.Equal(missing, gotMissing);
        }

        [Fact]
        public void BluetoothAudioThatIsNotSonyIsNamedButNotTreatedAsSony()
        {
            BluetoothDevice Bt(string name, uint cls, bool connected = true) => new BluetoothDevice { Name = name, Class = cls, Connected = connected };
            var mouse = Bt("Mouse", 0x002580);
            var buds = Bt("Galaxy Buds3 Pro", 0x240404);
            Assert.Equal("Galaxy Buds3 Pro", SonyHeadphones.FindAudioOnly(new List<BluetoothDevice> { mouse, Bt("JBL Go 4", 0x240414, false), Bt("WH-1000XM6", 0x240404), buds }));
            Assert.Null(SonyHeadphones.FindHeadphones(new List<BluetoothDevice> { mouse, buds }));
            Assert.Null(SonyHeadphones.FindAudioOnly(new List<BluetoothDevice> { mouse }));
            foreach (string name in new[] { "Sam's WH-1000XM6", "LE_WH-1000XM6" })
                Assert.Equal(name, SonyHeadphones.FindHeadphones(new List<BluetoothDevice> { Bt(name, 0x240404) }).Name);
            Assert.Equal("Galaxy Buds3 Pro is connected for sound. Its own controls and head tracking are not available: Soundstage only knows Sony's.", SonyHeadphones.NoSonyStatus("Galaxy Buds3 Pro", true));
            Assert.Equal("No headphones connected. Connect them in Windows Bluetooth settings.", SonyHeadphones.NoSonyStatus(null, true));
            Assert.Equal("Bluetooth is off or not available on this PC. Turn it on in Windows Settings, or use wired headphones.", SonyHeadphones.NoSonyStatus(null, false));
        }
    }
}
