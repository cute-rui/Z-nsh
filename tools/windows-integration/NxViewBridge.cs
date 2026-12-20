// Built by the .NET Framework compiler on the Windows packaging runner.
using System;
using System.Diagnostics;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

[assembly: ComVisible(false)]

[ComVisible(true), Guid("ea1baf14-ba26-462a-8b56-d10229cfbf7e")]
[InterfaceType(ComInterfaceType.InterfaceIsIDispatch)]
public interface IWorkstation
{
    [DispId(1)] void OpenFolder(string path);
    [DispId(2)] void SelectItems([MarshalAs(UnmanagedType.Struct)] object pathList);
}

[ComVisible(true), Guid("2f84405b-c124-4414-8e96-e9f214099701")]
[ProgId("NxView.Application"), ClassInterface(ClassInterfaceType.None)]
[ComDefaultInterface(typeof(IWorkstation))]
public sealed class Workstation : IWorkstation
{
    static int live;
    static readonly Stopwatch idle = Stopwatch.StartNew();

    public Workstation() { Interlocked.Increment(ref live); }
    ~Workstation() { Interlocked.Decrement(ref live); }

    internal static string Arguments(bool folder, Array items)
    {
        if (items == null || items.Rank != 1 || items.Length < 1 ||
            items.Length > (folder ? 1 : 48)) throw new ArgumentException("Choose up to 48 files in one folder.");
        var arguments = new StringBuilder("--znsh-open");
        string parent = null;
        foreach (object item in items)
        {
            var input = item as string;
            if (input == null || input.Length < 3 || input[1] != ':' || input[2] != '\\' ||
                !Char.IsLetter(input[0]) || input.IndexOfAny(Path.GetInvalidPathChars()) != -1 ||
                input.IndexOf(':', 2) != -1 || input.IndexOf('/') != -1 ||
                Array.IndexOf(input.Split('\\'), "..") >= 0)
                throw new ArgumentException("Use an absolute path on a local disk.");
            var path = Path.GetFullPath(input);
            if (new DriveInfo(Path.GetPathRoot(path)).DriveType == DriveType.Network ||
                !(folder ? Directory.Exists(path) : File.Exists(path)) ||
                (File.GetAttributes(path) & FileAttributes.ReparsePoint) != 0)
                throw new ArgumentException("Choose an existing local folder or file.");
            var directory = Path.GetDirectoryName(path);
            if (parent != null && !String.Equals(parent, directory, StringComparison.OrdinalIgnoreCase))
                throw new ArgumentException("Select files from the same folder.");
            parent = directory;
            arguments.Append(" \"").Append(path);
            // Escape trailing backslashes immediately before the closing quote.
            for (int i = path.Length - 1; i >= 0 && path[i] == '\\'; i--) arguments.Append('\\');
            arguments.Append('"');
        }
        if (arguments.Length > 30000) throw new ArgumentException("Selection too long.");
        return arguments.ToString();
    }

    static void Launch(bool folder, Array paths)
    {
        var exe = Path.Combine(AppDomain.CurrentDomain.BaseDirectory, "Imaging workstation.exe");
        using (var child = Process.Start(new ProcessStartInfo(exe, Arguments(folder, paths))
            { UseShellExecute = false, WorkingDirectory = AppDomain.CurrentDomain.BaseDirectory })) {}
    }
    public void OpenFolder(string path) { Launch(true, new string[] { path }); }
    public void SelectItems(object pathList)
    {
        Launch(false, pathList is string ? new object[] { pathList } : pathList as Array);
    }

    [MTAThread]
    static int Main(string[] args)
    {
        var registrar = new RegistrationServices();
        int cookie = registrar.RegisterTypeForComClients(typeof(Workstation),
            RegistrationClassContext.LocalServer, RegistrationConnectionType.MultipleUse);
        try
        {
            if (args.Length == 1 && args[0] == "--self-test")
            {
                var dir = AppDomain.CurrentDomain.BaseDirectory;
                var exe = Path.Combine(dir, "Imaging workstation.exe");
                if (Arguments(false, new object[] { exe }) != "--znsh-open \"" + exe + "\"") return 1;
                if (!Arguments(true, new object[] { dir }).EndsWith("\\\\\"")) return 2;
                var client = (IWorkstation)Activator.CreateInstance(Type.GetTypeFromCLSID(typeof(Workstation).GUID, true));
                try { client.SelectItems(new object[] { "..\\image.jpg" }); return 3; }
                catch (ArgumentException) {}
                try { client.OpenFolder(@"\\server\share"); return 4; }
                catch (ArgumentException) {}
                return 0;
            }
            // Exit after the last client releases its object.
            while (idle.Elapsed.TotalSeconds < 30)
            {
                Thread.Sleep(2000);
                GC.Collect();
                GC.WaitForPendingFinalizers();
                if (Interlocked.CompareExchange(ref live, 0, 0) != 0) idle.Restart();
            }
            return 0;
        }
        finally { registrar.UnregisterTypeForComClients(cookie); }
    }
}
