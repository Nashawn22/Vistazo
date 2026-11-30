using Microsoft.UI.Xaml;

namespace Vistazo;

public partial class App : Application
{
    internal static string? Argument;
    public App()
    {
        UnhandledException += (_, e) => Log.Write(e.Exception);
        InitializeComponent();
    }
    protected override void OnLaunched(LaunchActivatedEventArgs args) => PreviewHost.Start(Argument);
}

internal static class Program
{
    [STAThread]
    public static void Main(string[] args)
    {
        AppDomain.CurrentDomain.UnhandledException += (_, e) => Log.Write(e.ExceptionObject as Exception ?? new Exception(e.ExceptionObject.ToString()));
        using var mutex = new Mutex(true, "Local\\Vistazo.Viewer", out var first);
        if (!first) return;
        App.Argument = args.FirstOrDefault();
        WinRT.ComWrappersSupport.InitializeComWrappers();
        Application.Start(_ =>
        {
            SynchronizationContext.SetSynchronizationContext(new Microsoft.UI.Dispatching.DispatcherQueueSynchronizationContext(Microsoft.UI.Dispatching.DispatcherQueue.GetForCurrentThread()));
            new App();
        });
    }
}
