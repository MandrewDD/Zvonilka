using System;
using System.Windows;

namespace Zvonilka;

public partial class App : Application
{
    protected override void OnStartup(StartupEventArgs e)
    {
        base.OnStartup(e);
        // Each active peer has a blocking DTLS/TLS reader. Keep capacity for
        // socket completions, cancellation and audio on low-core machines.
        System.Threading.ThreadPool.GetMinThreads(out int workers, out int io);
        System.Threading.ThreadPool.SetMinThreads(Math.Max(workers, 16), io);
        if (e.Args.Length == 1 && e.Args[0] is "--self-test" or "--relay-test" or "--group-test" or "--group-live-test"
            or "--group-turn-test" or "--group-turn-tls-test" or "--group-fallback-test" or "--routes-test" or "--routes-turn-test")
        {
            try
            {
                if (e.Args[0] == "--relay-test")
                    System.Threading.Tasks.Task.Run(SelfTest.VerifyRelay).GetAwaiter().GetResult();
                else if (e.Args[0] is "--routes-test" or "--routes-turn-test")
                {
                    TurnRoute.Enabled = e.Args[0] == "--routes-turn-test";
                    System.Threading.Tasks.Task.Run(GroupTest.TestRoutes).GetAwaiter().GetResult();
                }
                else if (e.Args[0].StartsWith("--group-"))
                {
                    TurnRoute.ForceTls = e.Args[0] == "--group-turn-tls-test";
                    TurnRoute.NoHostForTest = e.Args[0] == "--group-fallback-test";
                    TurnRoute.Enabled = TurnRoute.ForceTls || TurnRoute.NoHostForTest || e.Args[0] == "--group-turn-test";
                    System.Threading.Tasks.Task.Run(() => GroupTest.Run(e.Args[0] != "--group-test")).GetAwaiter().GetResult();
                }
                else SelfTest.Run();
                Shutdown(0);
            }
            catch (Exception ex)
            {
                Console.Error.WriteLine(ex);
                Shutdown(1);
            }
            return;
        }
        if (e.Args.Length == 2 && e.Args[0] == "--updated")
            _ = Updater.CleanupAsync(e.Args[1]);
        TurnRoute.Enabled = true;
        new MainWindow().Show();
    }
}
