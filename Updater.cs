using System;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Net.Http;
using System.Reflection;
using System.Runtime.Serialization;
using System.Runtime.Serialization.Json;
using System.Security.Cryptography;
using System.Threading;
using System.Threading.Tasks;

namespace Zvonilka;

internal static class Updater
{
    public const string Repository = "MandrewDD/Zvonilka";
    public static readonly Version Current = Version.Parse(Assembly.GetExecutingAssembly().GetName().Version.ToString(3));
    private static readonly string Exe = Assembly.GetExecutingAssembly().Location;
    private static readonly HttpClient Client = new HttpClient
    {
        Timeout = TimeSpan.FromSeconds(35), MaxResponseContentBufferSize = 16 * 1024 * 1024
    };

    static Updater() => Client.DefaultRequestHeaders.UserAgent.ParseAdd("Zvonilka/" + Current);

    [DataContract]
    private sealed class Release
    {
        [DataMember(Name = "tag_name")] public string Tag = "";
        [DataMember(Name = "assets")] public Asset[] Assets = Array.Empty<Asset>();
    }

    [DataContract]
    internal sealed class Asset
    {
        [DataMember(Name = "name")] public string Name = "";
        [DataMember(Name = "digest")] public string Digest = "";
        [DataMember(Name = "size")] public int Size { get; set; }
        public Version Version = new Version();
    }

    public static Task<Asset> LatestAsync() => CheckAsync(Client);

    internal static async Task<Asset> CheckAsync(HttpClient client)
    {
        // The API allowance can be shared with other users of the same VPN exit.
        // A small release asset offers the same fields without an API request.
        using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(7));
        byte[] data;
        try
        {
            using var response = await client.GetAsync($"https://api.github.com/repos/{Repository}/releases/latest", timeout.Token);
            response.EnsureSuccessStatusCode();
            data = await response.Content.ReadAsByteArrayAsync();
        }
        catch (Exception error) when (error is HttpRequestException or OperationCanceledException)
        {
            data = await client.GetByteArrayAsync($"https://github.com/{Repository}/releases/latest/download/update.json");
        }
        return ParseRelease(data);
    }

    internal static Asset ParseRelease(byte[] data)
    {
        using var json = new MemoryStream(data);
        var release = (Release?)new DataContractJsonSerializer(typeof(Release)).ReadObject(json);
        if (release?.Tag == null || release.Assets == null ||
            !Version.TryParse(release.Tag.TrimStart('v'), out var version) || version.Build < 0 ||
            release.Tag != "v" + version.ToString(3)) throw new InvalidDataException();
        var matching = release.Assets.Where(a => a?.Name == "Zvonilka.exe").ToArray();
        if (matching.Length != 1) throw new InvalidDataException();
        var asset = matching[0];
        asset.Version = version;
        if (asset.Digest?.Length != 71 || !asset.Digest.StartsWith("sha256:", StringComparison.Ordinal) ||
            !asset.Digest.Skip(7).All(Uri.IsHexDigit) ||
            asset.Size <= 0 || asset.Size > Client.MaxResponseContentBufferSize)
            throw new InvalidDataException();
        return asset;
    }

    internal static async Task<byte[]> DownloadAsync(Asset asset)
    {
        var url = $"https://github.com/{Repository}/releases/download/v{asset.Version}/Zvonilka.exe";
        byte[] bytes = await Client.GetByteArrayAsync(url);
        using var sha = SHA256.Create();
        string digest = "sha256:" + BitConverter.ToString(sha.ComputeHash(bytes)).Replace("-", "");
        if (bytes.Length != asset.Size || !digest.Equals(asset.Digest, StringComparison.OrdinalIgnoreCase))
            throw new InvalidDataException("SHA-256");
        return bytes;
    }

    public static async Task InstallAsync(Asset asset)
    {
        if (asset.Version <= Current) throw new InvalidOperationException();
        byte[] bytes = await DownloadAsync(asset);
        Replace(Exe, bytes, asset.Version);
    }

    // Rename the running image on the same volume. Keep it until the replacement starts.
    internal static void Replace(string exe, byte[] bytes, Version version)
    {
        string id = Guid.NewGuid().ToString("N");
        string backup = exe + "." + id + ".old";
        string staging = exe + "." + id + ".new";
        using (var file = new FileStream(staging, FileMode.CreateNew, FileAccess.Write))
            file.Write(bytes, 0, bytes.Length);
        try
        {
            if (AssemblyName.GetAssemblyName(staging).Version.ToString(3) != version.ToString(3))
                throw new InvalidDataException();
            File.Move(exe, backup);
            try
            {
                File.Move(staging, exe);
                try
                {
                    Process.Start(new ProcessStartInfo(exe, "--updated " + id) { UseShellExecute = false });
                }
                catch { File.Move(exe, staging); throw; }
            }
            catch { File.Move(backup, exe); throw; }
        }
        finally { File.Delete(staging); }
    }

    public static async Task CleanupAsync(string id)
    {
        if (!Guid.TryParseExact(id, "N", out _)) return;
        for (int i = 0; i < 8; i++)
        {
            await Task.Delay(1000);
            try { File.Delete(Exe + "." + id + ".old"); return; }
            catch (Exception e) when (e is IOException || e is UnauthorizedAccessException) { }
        }
    }
}
