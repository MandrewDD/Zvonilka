using System;
using System.Windows;

namespace Zvonilka;

public partial class App : Application
{
    protected override void OnStartup(StartupEventArgs e)
    {
        base.OnStartup(e);
        if (e.Args.Length == 1 && (e.Args[0] == "--self-test" || e.Args[0] == "--relay-test"))
        {
            try
            {
                if (e.Args[0] == "--relay-test")
                    System.Threading.Tasks.Task.Run(SelfTest.VerifyRelay).GetAwaiter().GetResult();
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
        new MainWindow().Show();
    }
}
