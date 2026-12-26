using System;
using System.Diagnostics;
using System.IO;
using System.Reflection;
using System.Security.Cryptography;
using System.Windows.Forms;

namespace Zvonilka;

// 0.5.x verifies the managed assembly version before replacing its own EXE.
// Only packaging and GitHub updates stay here. Audio and networking run in Rust.
internal static class Program
{
    private static readonly Assembly Self = Assembly.GetExecutingAssembly();

    private static string Hash(Stream stream)
    {
        using var sha = SHA256.Create();
        return BitConverter.ToString(sha.ComputeHash(stream)).Replace("-", "").ToLowerInvariant();
    }

    private static void Extract(string path, Stream input, string digest)
    {
        if (!File.Exists(path))
        {
            string tmp = path + "." + Guid.NewGuid().ToString("N") + ".tmp";
            try
            {
                input.Position = 0;
                using (var file = new FileStream(tmp, FileMode.CreateNew, FileAccess.Write))
                    input.CopyTo(file);
                try { File.Move(tmp, path); }
                catch (IOException) when (File.Exists(path)) { }
            }
            finally { File.Delete(tmp); }
        }
        using var check = File.OpenRead(path);
        if (Hash(check) != digest) throw new InvalidDataException();
    }

    [STAThread]
    private static int Main(string[] args)
    {
        bool check = args.Length == 1 && args[0] == "--check-update";
        try
        {
            if (check)
            {
                var next = Updater.LatestAsync().GetAwaiter().GetResult();
                if (next.Version <= Updater.Current) return 0;
                Updater.InstallAsync(next).GetAwaiter().GetResult();
                return 10;
            }
            using var compressed = Self.GetManifestResourceStream("desktop.exe");
            using var payload = new MemoryStream();
            using (var unzip = new System.IO.Compression.GZipStream(compressed, System.IO.Compression.CompressionMode.Decompress))
                unzip.CopyTo(payload);
            payload.Position = 0;
            using var notices = Self.GetManifestResourceStream("notices.txt");
            var digest = Hash(payload);
            string dir = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
                "Zvonilka-Rust", "bin", Updater.Current + "-" + digest.Substring(0, 16));
            Directory.CreateDirectory(dir);
            string exe = Path.Combine(dir, "Zvonilka.exe");
            Extract(exe, payload, digest);
            Extract(Path.Combine(dir, "NOTICES.txt"), notices, Hash(notices));
            var info = new ProcessStartInfo(exe) { UseShellExecute = false, WorkingDirectory = dir };
            info.EnvironmentVariables["ZVONILKA_LAUNCHER"] = Self.Location;
            Process.Start(info)?.Dispose();
            if (args.Length == 2 && args[0] == "--updated")
                Updater.CleanupAsync(args[1]).GetAwaiter().GetResult();
            return 0;
        }
        catch (Exception)
        {
            if (!check)
                MessageBox.Show("Не удалось запустить Звонилку. Проверьте права доступа к папке приложения.",
                    "Звонилка", MessageBoxButtons.OK, MessageBoxIcon.Error);
            return 1;
        }
    }
}
