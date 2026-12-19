// soundstage-engine-classic: the C# engine, kept as a fallback for the Rust engine in
// engine/. The Tauri app starts it, sends commands on stdin and reads state on stdout.
using System.Text.Json;
using Soundstage.Engine;

namespace Soundstage.Service;

static class Program
{
    [MTAThread]
    static int Main(string[] args)
    {
        if (args.Contains("--selftest")) return SelfTest.Run();
        if (args.Contains("--version")) { Console.WriteLine(UpdateCheck.Current.ToString(3)); return 0; }

        AppDomain.CurrentDomain.UnhandledException += (_, e) =>
        {
            // Last resort: tell the app why we are going away, so it can say so and restart us.
            string message = (e.ExceptionObject as Exception)?.Message ?? "unknown error";
            Protocol.Log("fatal: " + e.ExceptionObject);
            Protocol.Emit("fatal", new { message });
        };

        // Keep the garbage collector from pausing every thread for a full collection while
        // audio is playing. The audio loops allocate nothing, so this costs little.
        System.Runtime.GCSettings.LatencyMode = System.Runtime.GCLatencyMode.SustainedLowLatency;

        var app = new AppService();

        var reader = new Thread(() =>
        {
            string? line;
            while ((line = Console.In.ReadLine()) != null)
            {
                if (line.Length == 0) continue;
                try
                {
                    using var doc = JsonDocument.Parse(line);
                    if (doc.RootElement.ValueKind == JsonValueKind.Object) app.Handle(new Args(doc.RootElement));
                }
                catch (JsonException ex) { Protocol.Log("bad message: " + ex.Message); }
            }
            // The app closed our stdin: it has exited (or crashed). Shut down cleanly so the
            // Windows output is restored and the headphones are released.
            app.Handle(new Args(JsonDocument.Parse("{\"cmd\":\"shutdown\"}").RootElement));
        })
        { IsBackground = true, Name = "stdin" };
        reader.Start();

        app.Run();
        return 0;
    }
}
