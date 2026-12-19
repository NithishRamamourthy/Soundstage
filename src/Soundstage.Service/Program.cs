// soundstage-engine-classic: the C# engine, kept as a fallback for the Rust engine in
// engine/. The Tauri app starts it, sends commands on stdin and reads state on stdout.
using System.Text.Json;
using Soundstage.Engine;

namespace Soundstage.Service;

static class Program
{
    /// <summary>Most app commands waiting for the command thread at once. Beyond this, new
    /// commands are refused with busy instead of queueing without limit.</summary>
    public const int MaxPending = 256;

    static int _pending;

    [MTAThread]
    static int Main(string[] args)
    {
        if (args.Contains("--selftest-protocol")) return ProtocolSelfTest.Run();
        if (args.Contains("--selftest")) return SelfTest.Run() | ProtocolSelfTest.Run();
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

        // Sent from a timer thread, so it keeps coming even if the command thread is stuck;
        // a growing pendingCommands then shows it.
        using var health = new Timer(_ => Protocol.Emit("health", Protocol.Health(Volatile.Read(ref _pending))), null, 5000, 5000);

        var reader = new Thread(() =>
        {
            var lines = new Protocol.LineReader(Console.OpenStandardInput(), Protocol.MaxLineBytes);
            while (true)
            {
                Protocol.LineKind kind;
                string line;
                long length;
                try { kind = lines.Next(out line, out length); }
                catch (IOException) { break; }
                if (kind == Protocol.LineKind.Eof) break;
                if (kind == Protocol.LineKind.TooLong)
                {
                    Protocol.ProtocolError(ErrorCode.LineTooLong, $"A command of {length} bytes was skipped; the limit is {Protocol.MaxLineBytes}.");
                    continue;
                }
                if (kind == Protocol.LineKind.NotUtf8) { Protocol.ProtocolError(ErrorCode.BadJson, "A command was not UTF-8 text."); continue; }
                if (line.Trim().Length == 0) continue;
                // A bug in one command must not end the loop that reads all the others.
                try { Dispatch(app, line); }
                catch (Exception ex)
                {
                    Protocol.RecordError(ErrorCode.Internal, "a command could not be read");
                    Protocol.Log("a command could not be read: " + ex);
                }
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

    /// <summary>Parses, checks and routes one command line on the stdin thread.</summary>
    static void Dispatch(AppService app, string line)
    {
        Protocol.Request req;
        try { req = Protocol.ParseRequest(line); }
        catch (Protocol.RejectedException rej)
        {
            if (rej.HasId)
            {
                Protocol.CountCommand();
                new Responder(rej.Id, true).Err(rej.Code, rej.Message);
            }
            else Protocol.ProtocolError(rej.Code, rej.Message);
            return;
        }
        Protocol.CountCommand();
        var r = new Responder(req.Id, req.Id != null);
        string? problem = Protocol.CheckArgs(req.Cmd, req.Args);
        if (problem != null)
        {
            if (r.HasId) { r.Err(ErrorCode.InvalidArgument, problem); return; }
            // Protocol 1 commands carry on exactly as before (missing values get their
            // defaults); the problem is only noted in the log.
            Protocol.Log(req.Cmd + ": " + problem);
        }

        using var doc = JsonDocument.Parse(req.Args.ToJsonString());
        var a = new Args(doc.RootElement);
        if (req.Cmd.StartsWith("hp.", StringComparison.Ordinal))
        {
            if (!Protocol.IsKnown(req.Cmd) && r.HasId) { r.Err(ErrorCode.UnknownCommand, "unknown command: " + req.Cmd); return; }
            // Headphone commands go to their own Bluetooth queue; the result arrives as the
            // next headphones event (or an error event if the headphones refuse).
            app.Handle(a);
            r.Ok(new { accepted = true });
            return;
        }

        if (Interlocked.Increment(ref _pending) > MaxPending)
        {
            Interlocked.Decrement(ref _pending);
            r.Err(ErrorCode.Busy, "The engine is busy; try again in a moment.");
            return;
        }
        app.HandleRequest(a, r, () => Interlocked.Decrement(ref _pending));
    }
}
