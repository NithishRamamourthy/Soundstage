// Asks GitHub whether a newer Soundstage release exists. Failures are silent: an offline
// machine simply never shows the "update available" link.
using System.Reflection;
using System.Text.Json;

namespace Soundstage.Service;

static class UpdateCheck
{
    const string ApiUrl = "https://api.github.com/repos/NithishRamamourthy/Soundstage/releases/latest";
    /// <summary>Only release pages of this repository are ever offered as a link.</summary>
    public const string AllowedPrefix = "https://github.com/NithishRamamourthy/Soundstage/releases/";

    public static async Task<(string Version, string Url)?> FindNewerAsync()
    {
        using var http = new HttpClient { Timeout = TimeSpan.FromSeconds(10) };
        http.DefaultRequestHeaders.UserAgent.ParseAdd("Soundstage");
        http.DefaultRequestHeaders.Accept.ParseAdd("application/vnd.github+json");
        using var response = await http.GetAsync(ApiUrl);
        if (!response.IsSuccessStatusCode) return null;
        using var doc = await JsonDocument.ParseAsync(await response.Content.ReadAsStreamAsync());
        if (!doc.RootElement.TryGetProperty("tag_name", out var tagEl)) return null;
        string tag = tagEl.GetString() ?? "";
        if (tag.StartsWith('v') || tag.StartsWith('V')) tag = tag[1..];
        if (!System.Version.TryParse(tag, out var remote)) return null;
        if (remote <= Current) return null;
        string url = doc.RootElement.TryGetProperty("html_url", out var u) ? u.GetString() ?? "" : "";
        if (!url.StartsWith(AllowedPrefix, StringComparison.OrdinalIgnoreCase)) url = AllowedPrefix + "latest";
        return (tag, url);
    }

    public static Version Current
    {
        get
        {
            var v = Assembly.GetExecutingAssembly().GetName().Version ?? new Version(0, 0, 0);
            return new Version(v.Major, v.Minor, Math.Max(0, v.Build));
        }
    }
}
