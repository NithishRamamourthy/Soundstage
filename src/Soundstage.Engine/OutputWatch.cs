// The Windows output notice for the classic engine: while spatial audio is on and Soundstage
// pointed Windows at the capture device, it notices another program (or the user) moving the
// Windows output away, and says when to offer "Switch back" or "Keep". It never switches
// anything itself; only right after headphones connect does it ask for one switch back,
// because Windows moves to them on its own. Plain logic with the time passed in, so it is tested without a clock or Windows.
// The same rules as the Rust engine's engine/src/service/output_route.rs (Watch,
// remember_for, remember_kept); protocol in docs/protocol.md#windows-output-notice.
using System;

namespace Soundstage.Engine
{
    /// <summary>What the watch wants done after a look at the Windows output.</summary>
    public enum OutputSeen
    {
        Nothing,
        /// <summary>Windows has played to another device for <see cref="OutputWatch.SettleMs"/>: show the notice.</summary>
        Show,
        /// <summary>The notice no longer applies: take it down.</summary>
        Hide,
        /// <summary>Windows moved to the headphones Soundstage just adopted: route it back, once.</summary>
        SwitchBack,
    }

    public sealed class OutputWatch
    {
        /// <summary>How long a new Windows output must stay before anything is said, so a
        /// brief flip (a device re-enumerating) raises no notice.</summary>
        public const long SettleMs = 1500;

        /// <summary>How long after headphones connect Windows' move to them is taken as its
        /// own doing, not the user's choice.</summary>
        public const long AdoptMs = 5000;

        string _adopted;
        long _adoptUntil;
        string _pending;
        long _pendingSince;
        string _shown;
        string _kept;

        /// <summary>The output the notice is about, while it shows.</summary>
        public string Shown => _shown;

        /// <summary>The output the user chose to keep in this session.</summary>
        public string Kept => _kept;

        /// <summary>True while a new output waits out <see cref="SettleMs"/>.</summary>
        public bool Settling => _pending != null;

        /// <summary>Soundstage now plays on headphones that just connected, and
        /// <paramref name="current"/> is what Windows plays to. A later move of Windows to
        /// them is answered with one <see cref="OutputSeen.SwitchBack"/>, unless the user kept an
        /// output in this session. A notice about them
        /// is dropped (true if one was showing), since the caller routes Windows back now.</summary>
        public bool Adopt(long nowMs, string id, string current)
        {
            _adopted = current == id ? null : id;
            _adoptUntil = nowMs + AdoptMs;
            if (_shown != id) return false;
            _shown = null;
            return true;
        }

        /// <summary>Looks at what Windows plays to against the capture device Soundstage
        /// routed it to (null when it did not, or no longer does).</summary>
        public OutputSeen Observe(long nowMs, string current, string routed)
        {
            if (routed == null || current == null) { _pending = null; _adopted = null; return Hide(); }
            if (current == _adopted && _kept == null)
            {
                _adopted = null;
                if (nowMs <= _adoptUntil) { _pending = null; return OutputSeen.SwitchBack; }
            }
            if (current == routed) { _pending = null; _kept = null; return Hide(); }
            if (current == _kept || current == _shown) { _pending = null; return OutputSeen.Nothing; }
            if (_pending == current)
            {
                if (nowMs - _pendingSince < SettleMs) return OutputSeen.Nothing;
                _pending = null;
                _kept = null;
                _shown = current;
                return OutputSeen.Show;
            }
            _pending = current;
            _pendingSince = nowMs;
            return OutputSeen.Nothing;
        }

        /// <summary>"Keep": the shown output is kept for this session. Returns it, or null
        /// when no notice was showing.</summary>
        public string Keep()
        {
            string chosen = _shown;
            if (chosen == null) return null;
            _shown = null;
            _pending = null;
            _kept = chosen;
            return chosen;
        }

        /// <summary>Windows was routed back to the capture device. True if a notice was showing.</summary>
        public bool SwitchedBack() => Reset();

        /// <summary>Spatial audio was turned on or off: forget everything. True if a notice was showing.</summary>
        public bool Reset()
        {
            bool was = _shown != null;
            _adopted = null;
            _pending = null;
            _kept = null;
            _shown = null;
            return was;
        }

        OutputSeen Hide()
        {
            if (_shown == null) return OutputSeen.Nothing;
            _shown = null;
            return OutputSeen.Hide;
        }

        /// <summary>The output to remember after "Keep": the user's latest real choice, never
        /// a capture device. Turning spatial audio off then leaves it playing, and if Windows
        /// comes back to the capture device later, it is what is restored.</summary>
        public static string RememberKept(string chosen, string routed, string source) =>
            string.IsNullOrEmpty(chosen) || chosen == routed || chosen == source ? null : chosen;
    }
}
