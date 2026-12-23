// HeadphoneModels: model detection and the check on headphone control commands. The Rust
// engine has the same table and gate (engine/src/hal/models.rs, capabilities.rs) and the
// same tests; the conformance suite compares both engines' self-test lines.
using System.Text.Json;
using Soundstage.Engine;
using Xunit;

namespace Soundstage.Tests
{
    public class HeadphoneModelTests
    {
        [Fact]
        public void ModelsAreDetectedFromNames()
        {
            Assert.Equal(HeadphoneModel.Wh1000Xm6, HeadphoneModels.Detect("WH-1000XM6"));
            Assert.Equal(HeadphoneModel.Wh1000Xm5, HeadphoneModels.Detect("wh-1000xm5"));
            Assert.Equal(HeadphoneModel.Wh1000Xm4, HeadphoneModels.Detect("LE_WH-1000XM4"));
            Assert.Equal(HeadphoneModel.Wh1000Xm5, HeadphoneModels.Detect("WH1000XM5"));
            Assert.Equal(HeadphoneModel.Wh1000Xm6, HeadphoneModels.Detect("Nithish's WH-1000XM6"));
            Assert.Equal(HeadphoneModel.Wh1000Xm6, HeadphoneModels.Detect("WH 1000 XM6"));
            // Not a table model even though it starts the same way.
            Assert.Equal(HeadphoneModel.OtherSony("WH-1000XM40"), HeadphoneModels.Detect("WH-1000XM40"));
            Assert.Equal(HeadphoneModel.OtherSony("WF-1000XM5"), HeadphoneModels.Detect("WF-1000XM5"));
            Assert.Equal(HeadphoneModel.OtherSony("LinkBuds S"), HeadphoneModels.Detect("LinkBuds S"));
            Assert.Equal(HeadphoneModel.OtherSony("ULT WEAR"), HeadphoneModels.Detect("ULT WEAR"));
            Assert.Equal(HeadphoneModel.Unknown, HeadphoneModels.Detect("AirPods Pro"));
            Assert.Equal(HeadphoneModel.Unknown, HeadphoneModels.Detect(""));
            Assert.Equal(HeadphoneModel.Unknown, HeadphoneModels.Detect(null));
        }

        [Fact]
        public void TheReportedModelWinsOverTheBluetoothName()
        {
            Assert.Equal(HeadphoneModel.Wh1000Xm6, HeadphoneModels.Identify("WH-1000XM6", "WH-1000XM5"));
            Assert.Equal(HeadphoneModel.Wh1000Xm5, HeadphoneModels.Identify(null, "WH-1000XM5"));
            Assert.Equal(HeadphoneModel.Wh1000Xm4, HeadphoneModels.Identify("garbled", "My headphones WH-1000XM4"));
            Assert.Equal(HeadphoneModel.OtherSony("WF-1000XM5"), HeadphoneModels.Identify("WF-1000XM5", "Earbuds"));
            Assert.Equal(HeadphoneModel.Unknown, HeadphoneModels.Identify(null, null));
        }

        [Fact]
        public void OnlyTheXm6HasVerifiedControls()
        {
            foreach (string cmd in HeadphoneModels.ControlCommands)
            {
                HeadphoneFeature? f = HeadphoneModels.FeatureOfCommand(cmd);
                Assert.True(f.HasValue, cmd);
                Assert.Null(HeadphoneModels.Check(HeadphoneModel.Wh1000Xm6, f.Value, false));
                foreach (HeadphoneModel m in new[] { HeadphoneModel.Wh1000Xm5, HeadphoneModel.Wh1000Xm4, HeadphoneModel.OtherSony("WF-1000XM5"), HeadphoneModel.Unknown })
                {
                    string reason;
                    Assert.Equal(CapabilityStatus.Unverified, HeadphoneModels.Table(m, f.Value, out reason));
                    Assert.Contains("ot verified", reason);
                    ControlRefusal r = HeadphoneModels.Check(m, f.Value, false);
                    Assert.NotNull(r);
                    Assert.Equal("unverified_control", r.Code);
                    Assert.Contains(m.Id, r.Message);
                    Assert.Contains("Allow unverified controls on the Devices page", r.Message);
                    // The user's opt-in lets it through.
                    Assert.Null(HeadphoneModels.Check(m, f.Value, true));
                }
            }
            Assert.Null(HeadphoneModels.FeatureOfCommand("hp.connect"));
            Assert.Null(HeadphoneModels.FeatureOfCommand("hp.nonsense"));
        }

        [Fact]
        public void RefusalMessagesMatchTheRustEngine()
        {
            // The exact text of capabilities::check in the Rust engine.
            Assert.Equal("Not verified on this model (WH-1000XM5). Allow unverified controls on the Devices page to try it anyway.",
                HeadphoneModels.Check(HeadphoneModel.Wh1000Xm5, HeadphoneFeature.NoiseControl, false).Message);
            Assert.Equal("Model not in the compatibility table; not verified on this model (unknown). Allow unverified controls on the Devices page to try it anyway.",
                HeadphoneModels.Check(HeadphoneModel.Unknown, HeadphoneFeature.Volume, false).Message);
        }

        [Fact]
        public void GateLineListsEveryCommand()
        {
            string line = HeadphoneModels.GateLine(HeadphoneModel.Wh1000Xm4, false);
            Assert.StartsWith("hp.noise unverified_control, hp.toggleNoise unverified_control,", line);
            Assert.EndsWith("hp.powerOff unverified_control", line);
            Assert.DoesNotContain("unverified", HeadphoneModels.GateLine(HeadphoneModel.Wh1000Xm6, false));
            Assert.DoesNotContain("unverified", HeadphoneModels.GateLine(HeadphoneModel.Wh1000Xm4, true));
        }

        [Fact]
        public void AllowUnverifiedIsReadFromTheDevicesSettings()
        {
            Assert.True(HeadphoneModels.AllowUnverifiedFrom(JsonDocument.Parse("{\"AllowUnverified\": true, \"Selected\": null}").RootElement));
            Assert.False(HeadphoneModels.AllowUnverifiedFrom(JsonDocument.Parse("{\"AllowUnverified\": false}").RootElement));
            Assert.False(HeadphoneModels.AllowUnverifiedFrom(JsonDocument.Parse("{\"AllowUnverified\": \"yes\"}").RootElement));
            Assert.False(HeadphoneModels.AllowUnverifiedFrom(JsonDocument.Parse("{}").RootElement));
            Assert.False(HeadphoneModels.AllowUnverifiedFrom(JsonDocument.Parse("[true]").RootElement));
            Assert.False(HeadphoneModels.AllowUnverifiedFrom(default(JsonElement)));
        }
    }
}
