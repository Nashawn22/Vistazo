namespace Vistazo;

// Optional folder artwork: PNG files in %LOCALAPPDATA%\Vistazo\iconos (carpeta, descargas,
// imagenes, documentos, musica, videos, escritorio). Without them, Windows' own icons.
internal static class FolderArt
{
    private static readonly string root = Path.Combine(Log.DirectoryPath, "iconos");
    private static readonly Dictionary<string, string> known = Known();
    private static readonly string? generic = Art("carpeta");

    private static string? Art(string name) { var path = Path.Combine(root, name + ".png"); return File.Exists(path) ? path : null; }
    private static Dictionary<string, string> Known()
    {
        var result = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        void Add(string folder, string name) { if (!string.IsNullOrEmpty(folder) && Art(name) is { } art) result[folder.TrimEnd('\\')] = art; }
        Add(Native.Downloads(), "descargas");
        Add(Environment.GetFolderPath(Environment.SpecialFolder.MyPictures), "imagenes");
        Add(Environment.GetFolderPath(Environment.SpecialFolder.MyDocuments), "documentos");
        Add(Environment.GetFolderPath(Environment.SpecialFolder.MyMusic), "musica");
        Add(Environment.GetFolderPath(Environment.SpecialFolder.MyVideos), "videos");
        Add(Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory), "escritorio");
        return result;
    }
    public static string? For(string folder) => known.TryGetValue(folder.TrimEnd('\\'), out var art) ? art : generic;
}