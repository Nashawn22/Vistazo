using System.Globalization;
using System.IO.Compression;
using System.Text;
using System.Xml;
using System.Xml.Linq;

namespace Vistazo;

// rows of a spreadsheet (.xlsx, .ods) or of a delimited text file.
// Only values are read: no formulas run, no links are followed, nothing is written.
internal readonly record struct TableCell(string Text, bool Right, bool Bold);

internal sealed class SheetData
{
    public const int MaxRows = 50000, MaxColumns = 400;
    private const int FirstRows = 400;
    private readonly object gate = new();
    private readonly List<TableCell[]> rows = [];
    private readonly TaskCompletionSource first = new(TaskCreationOptions.RunContinuationsAsynchronously);
    private int columns;
    public Dictionary<int, double> Widths { get; } = [];
    public bool Truncated { get; set; }
    public volatile bool Complete;
    // Enough rows to fill the window, or the whole sheet when it is short.
    public Task FirstRowsReady => first.Task;
    public int RowCount { get { lock (gate) return rows.Count; } }
    public int ColumnCount { get { lock (gate) return columns; } }
    public TableCell[] Row(int index) { lock (gate) return index >= 0 && index < rows.Count ? rows[index] : []; }

    // False once the sheet is full.
    public bool Add(int index, TableCell[] row)
    {
        lock (gate)
        {
            if (index >= MaxRows) { Truncated = true; return false; }
            while (rows.Count < index) rows.Add([]);
            rows.Add(row);
            columns = Math.Max(columns, row.Length);
            if (rows.Count < FirstRows) return true;
        }
        first.TrySetResult();
        return true;
    }
    public void Finish(Exception? error)
    {
        if (error != null && !first.Task.IsCompleted && RowCount == 0) { first.TrySetException(error); return; }
        if (error != null) Truncated = true;
        Complete = true;
        first.TrySetResult();
    }
}

internal sealed class TableFile
{
    private const long PartLimit = 400L << 20;
    private readonly string path;
    private readonly List<(string Name, string Part)> sheets = [];
    private List<string> shared = [];
    private List<(string? Code, bool Bold)> styles = [];
    private bool from1904;
    private enum Format { Workbook, OpenDocument, Text }
    private readonly Format format;
    public IReadOnlyList<string> Names => sheets.Select(s => s.Name).ToList();

    public static TableFile Open(string path) => new(path);
    private TableFile(string path)
    {
        this.path = path;
        switch (Path.GetExtension(path).ToLowerInvariant())
        {
            case ".csv" or ".tsv" or ".tab": format = Format.Text; sheets.Add(("", "")); return;
            case ".ods" or ".ots": format = Format.OpenDocument; break;
            default: format = Format.Workbook; break;
        }
        using var zip = OfficeZip.Open(path);
        if (format == Format.OpenDocument) ReadOpenDocumentNames(zip); else ReadWorkbook(zip);
        if (sheets.Count == 0) throw new InvalidDataException("No sheets.");
    }

    public SheetData Load(int index, CancellationToken stop)
    {
        var data = new SheetData();
        _ = Task.Run(() =>
        {
            Exception? error = null;
            try
            {
                if (format == Format.Text) ReadText(data, stop);
                else if (format == Format.OpenDocument) ReadOpenDocument(index, data, stop);
                else ReadSheet(sheets[index].Part, data, stop);
            }
            catch (Exception ex) { error = ex; }
            data.Finish(error);
        });
        return data;
    }

    // ---- .xlsx
    private void ReadWorkbook(ZipArchive zip)
    {
        var (bookPart, links) = OfficeZip.MainPart(zip);
        var book = OfficeZip.Xml(zip, bookPart) ?? throw new InvalidDataException("No workbook.");
        from1904 = book.Named("workbookPr").FirstOrDefault()?.Value("date1904") is "1" or "true";
        foreach (var sheet in book.Named("sheet"))
            if (sheet.Value("state") is not ("hidden" or "veryHidden") && links.TryGetValue(sheet.Value("id") ?? "", out var link) && zip.GetEntry(link.Part) != null)
                sheets.Add((sheet.Value("name") ?? "", link.Part));
        if (links.Values.FirstOrDefault(l => l.Type.EndsWith("/sharedStrings")).Part is { Length: > 0 } strings) shared = ReadShared(zip, strings);
        if (links.Values.FirstOrDefault(l => l.Type.EndsWith("/styles")).Part is { Length: > 0 } part && OfficeZip.Xml(zip, part) is { } look)
        {
            var codes = new Dictionary<int, string>();
            foreach (var item in look.Named("numFmt")) if (int.TryParse(item.Value("numFmtId"), out int id)) codes[id] = item.Value("formatCode") ?? "";
            var bold = look.Named("fonts").FirstOrDefault()?.Elements().Select(f => f.Elements().FirstOrDefault(e => e.Name.LocalName == "b") is { } b && b.Value("val") is not ("0" or "false")).ToList() ?? [];
            foreach (var cell in look.Named("cellXfs").FirstOrDefault()?.Elements() ?? [])
            {
                int.TryParse(cell.Value("numFmtId"), out int id); int.TryParse(cell.Value("fontId"), out int font);
                styles.Add((codes.TryGetValue(id, out var code) ? code : NumberText.BuiltIn(id), font >= 0 && font < bold.Count && bold[font]));
            }
        }
    }
    private static List<string> ReadShared(ZipArchive zip, string part)
    {
        var result = new List<string>();
        using var xml = OfficeZip.Reader(zip, part);
        if (xml == null) return result;
        var text = new StringBuilder();
        bool inText = false, phonetic = false;
        while (xml.Read())
        {
            if (xml.NodeType == XmlNodeType.Element)
            {
                if (xml.LocalName == "si") { text.Clear(); if (xml.IsEmptyElement) result.Add(""); }
                else if (xml.LocalName == "rPh") phonetic = !xml.IsEmptyElement;
                else if (xml.LocalName == "t") inText = !xml.IsEmptyElement && !phonetic;
            }
            else if (xml.NodeType == XmlNodeType.EndElement)
            {
                if (xml.LocalName == "si") result.Add(text.ToString());
                else if (xml.LocalName == "rPh") phonetic = false;
                else if (xml.LocalName == "t") inText = false;
            }
            else if (inText && IsText(xml)) text.Append(xml.Value);
        }
        return result;
    }
    private static bool IsText(XmlReader xml) => xml.NodeType is XmlNodeType.Text or XmlNodeType.CDATA or XmlNodeType.Whitespace or XmlNodeType.SignificantWhitespace;

    private void ReadSheet(string part, SheetData data, CancellationToken stop)
    {
        using var zip = OfficeZip.Open(path);
        using var xml = OfficeZip.Reader(zip, part) ?? throw new InvalidDataException("No sheet.");
        var row = new List<TableCell>();
        var text = new StringBuilder();
        int rowIndex = -1, column = -1, style = 0;
        string type = "";
        bool inValue = false, inCell = false, phonetic = false;
        while (xml.Read())
        {
            if (xml.NodeType == XmlNodeType.Element)
            {
                switch (xml.LocalName)
                {
                    case "col":
                        if (int.TryParse(xml.GetAttribute("min"), out int from) && int.TryParse(xml.GetAttribute("max"), out int to) && double.TryParse(xml.GetAttribute("width"), NumberStyles.Float, CultureInfo.InvariantCulture, out double width))
                            lock (data.Widths) for (int i = from; i <= Math.Min(to, SheetData.MaxColumns); i++) data.Widths[i - 1] = xml.GetAttribute("hidden") is "1" or "true" ? 0 : width * 7.2 + 6;
                        break;
                    case "row":
                        stop.ThrowIfCancellationRequested();
                        rowIndex = int.TryParse(xml.GetAttribute("r"), out int number) && number > rowIndex ? number - 1 : rowIndex + 1;
                        row.Clear(); column = -1;
                        break;
                    case "c":
                        column = Column(xml.GetAttribute("r")) is >= 0 and var known ? known : column + 1;
                        int.TryParse(xml.GetAttribute("s"), out style);
                        type = xml.GetAttribute("t") ?? "n";
                        text.Clear();
                        inCell = !xml.IsEmptyElement;
                        break;
                    case "rPh": phonetic = !xml.IsEmptyElement; break;
                    case "v" or "t": inValue = inCell && !xml.IsEmptyElement && !phonetic; break;
                }
            }
            else if (xml.NodeType == XmlNodeType.EndElement)
            {
                switch (xml.LocalName)
                {
                    case "v" or "t": inValue = false; break;
                    case "rPh": phonetic = false; break;
                    case "c":
                        inCell = false;
                        if (text.Length == 0) break;
                        if (column >= SheetData.MaxColumns) { data.Truncated = true; break; }
                        while (row.Count < column) row.Add(default);
                        if (row.Count == column) row.Add(Value(text.ToString(), type, style));
                        break;
                    case "row":
                        if (row.Count > 0 && !data.Add(rowIndex, [.. row])) return;
                        break;
                }
            }
            else if (inValue && IsText(xml)) text.Append(xml.Value);
        }
    }
    private static int Column(string? reference)
    {
        int value = 0;
        foreach (char c in reference ?? "")
        {
            if (c is >= 'A' and <= 'Z') value = value * 26 + (c - 'A' + 1);
            else break;
            if (value > 100000) break;
        }
        return value - 1;
    }
    private TableCell Value(string raw, string type, int style)
    {
        var (code, bold) = style >= 0 && style < styles.Count ? styles[style] : (null, false);
        switch (type)
        {
            case "s": return new(int.TryParse(raw, out int index) && index >= 0 && index < shared.Count ? shared[index] : "", false, bold);
            case "b": return new(raw == "1" ? "VERDADERO" : "FALSO", false, bold);
            case "inlineStr" or "str" or "e": return new(raw, false, bold);
            case "d": return new(DateTime.TryParse(raw, CultureInfo.InvariantCulture, DateTimeStyles.None, out var date) ? NumberText.Date(date) : raw, true, bold);
        }
        return double.TryParse(raw, NumberStyles.Float, CultureInfo.InvariantCulture, out double number) ? new(NumberText.Show(number, code, from1904), code != "@", bold) : new(raw, false, bold);
    }

    // ---- .ods
    private void ReadOpenDocumentNames(ZipArchive zip)
    {
        using var xml = OfficeZip.Reader(zip, "content.xml") ?? throw new InvalidDataException("No content.");
        while (xml.Read())
            if (xml.NodeType == XmlNodeType.Element && xml.LocalName == "table" && xml.Prefix == "table")
                sheets.Add((xml.GetAttribute("table:name") ?? "", sheets.Count.ToString()));
    }
    private void ReadOpenDocument(int wanted, SheetData data, CancellationToken stop)
    {
        using var zip = OfficeZip.Open(path);
        using var xml = OfficeZip.Reader(zip, "content.xml") ?? throw new InvalidDataException("No content.");
        int table = -1, rowIndex = 0, rowRepeat = 1, cellRepeat = 1, paragraphs = 0, note = 0;
        bool inCell = false, inParagraph = false, right = false;
        var row = new List<TableCell>();
        var text = new StringBuilder();
        void EndCell()
        {
            string value = text.ToString();
            if (value.Length > 0)
                for (int i = 0; i < cellRepeat && row.Count < SheetData.MaxColumns; i++) row.Add(new(value, right, false));
            else for (int i = 0; i < cellRepeat && row.Count < SheetData.MaxColumns; i++) row.Add(default);
        }
        bool EndRow()
        {
            while (row.Count > 0 && string.IsNullOrEmpty(row[^1].Text)) row.RemoveAt(row.Count - 1);
            if (row.Count == 0) { rowIndex = (int)Math.Min(int.MaxValue / 2, (long)rowIndex + rowRepeat); return true; }
            var cells = row.ToArray();
            for (int i = 0; i < rowRepeat; i++) if (!data.Add(rowIndex++, cells)) return false;
            return true;
        }
        while (xml.Read())
        {
            if (xml.NodeType == XmlNodeType.Element)
            {
                string name = xml.LocalName;
                if (name == "table" && xml.Prefix == "table") { if (++table > wanted) return; continue; }
                if (table != wanted) continue;
                switch (name)
                {
                    case "table-row":
                        stop.ThrowIfCancellationRequested();
                        row.Clear(); rowRepeat = int.TryParse(xml.GetAttribute("table:number-rows-repeated"), out int r) ? r : 1;
                        if (xml.IsEmptyElement) EndRow();
                        break;
                    case "table-cell" or "covered-table-cell":
                        cellRepeat = int.TryParse(xml.GetAttribute("table:number-columns-repeated"), out int c) ? c : 1;
                        right = xml.GetAttribute("office:value-type") is "float" or "percentage" or "currency" or "date" or "time";
                        text.Clear(); paragraphs = 0;
                        inCell = !xml.IsEmptyElement;
                        if (!inCell) EndCell();
                        break;
                    case "annotation": if (!xml.IsEmptyElement) note++; break;
                    case "p" when inCell && note == 0: if (paragraphs++ > 0) text.Append('\n'); inParagraph = !xml.IsEmptyElement; break;
                    case "s" when inParagraph: text.Append(' ', int.TryParse(xml.GetAttribute("text:c"), out int spaces) ? Math.Clamp(spaces, 1, 200) : 1); break;
                    case "tab" when inParagraph: text.Append(' '); break;
                    case "line-break" when inParagraph: text.Append('\n'); break;
                }
            }
            else if (xml.NodeType == XmlNodeType.EndElement && table == wanted)
            {
                switch (xml.LocalName)
                {
                    case "annotation": note--; break;
                    case "p": inParagraph = false; break;
                    case "table-cell" or "covered-table-cell": inCell = false; EndCell(); break;
                    case "table-row": if (!EndRow()) return; break;
                }
            }
            else if (inParagraph && IsText(xml)) text.Append(xml.Value);
        }
    }

    // ---- .csv and .tsv
    private void ReadText(SheetData data, CancellationToken stop)
    {
        string text = TextDecoding.Read(path, 48 << 20, out bool cut);
        data.Truncated = cut;
        int at = 0;
        char separator = Path.GetExtension(path).ToLowerInvariant() is ".tsv" or ".tab" ? '\t' : '\0';
        if (text.StartsWith("sep=", StringComparison.OrdinalIgnoreCase) && text.Length > 4)
        {
            separator = text[4];
            at = text.IndexOf('\n') is >= 0 and var end ? end + 1 : text.Length;
        }
        if (separator == '\0') separator = Separator(text, at);
        var row = new List<TableCell>();
        var value = new StringBuilder();
        int index = 0;
        bool quoted = false, wasQuoted = false, header = false;
        bool EndRow()
        {
            EndValue();
            if (index == 0) header = row.Count > 1 && row.All(c => c.Text.Length > 0 && !c.Right);
            if (index == 0 && header) for (int i = 0; i < row.Count; i++) row[i] = row[i] with { Bold = true };
            bool room = data.Add(index++, row.Count == 1 && row[0].Text.Length == 0 ? [] : [.. row]);
            row.Clear();
            return room;
        }
        void EndValue()
        {
            string cell = value.ToString();
            value.Clear();
            if (!wasQuoted) cell = cell.Trim();
            wasQuoted = false;
            if (row.Count < SheetData.MaxColumns) row.Add(new(cell, LooksNumeric(cell), false)); else data.Truncated = true;
        }
        for (; at < text.Length; at++)
        {
            char c = text[at];
            if (quoted)
            {
                if (c != '"') value.Append(c);
                else if (at + 1 < text.Length && text[at + 1] == '"') { value.Append('"'); at++; }
                else quoted = false;
            }
            else if (c == '"' && value.ToString().AsSpan().Trim().Length == 0 && !wasQuoted) { value.Clear(); quoted = wasQuoted = true; }
            else if (c == separator) EndValue();
            else if (c is '\n' or '\r')
            {
                if (c == '\r' && at + 1 < text.Length && text[at + 1] == '\n') at++;
                stop.ThrowIfCancellationRequested();
                if (!EndRow()) return;
            }
            else value.Append(c);
        }
        if (value.Length > 0 || row.Count > 0 || wasQuoted) EndRow();
    }
    private static char Separator(string text, int start)
    {
        // The one that splits the first lines most evenly.
        char best = ','; double score = 0;
        foreach (char candidate in ",;\t|")
        {
            var counts = new List<int>();
            int count = 0; bool quoted = false;
            for (int i = start; i < text.Length && counts.Count < 20 && i < start + 200000; i++)
            {
                char c = text[i];
                if (c == '"') quoted = !quoted;
                else if (!quoted && c == candidate) count++;
                else if (!quoted && c == '\n') { counts.Add(count); count = 0; }
            }
            if (counts.Count == 0) counts.Add(count);
            double average = counts.Average(), same = counts.Count(n => n == counts[0]) / (double)counts.Count;
            if (counts[0] > 0 && same * 100 + Math.Min(average, 50) / 10 > score) { score = same * 100 + Math.Min(average, 50) / 10; best = candidate; }
        }
        return best;
    }
    private static bool LooksNumeric(string text)
    {
        if (text.Length is 0 or > 24) return false;
        bool digit = false;
        foreach (char c in text)
        {
            if (char.IsAsciiDigit(c)) digit = true;
            else if (c is not ('.' or ',' or '-' or '+' or '%' or '$' or '€' or ' ' or ' ')) return false;
        }
        return digit;
    }
}

// Numbers the way the spreadsheet shows them, in the user's own language.
internal static class NumberText
{
    private static CultureInfo Culture => CultureInfo.CurrentCulture;
    public static string? BuiltIn(int id) => id switch
    {
        1 => "0", 2 => "0.00", 3 or 37 or 38 => "#,##0", 4 or 39 or 40 => "#,##0.00", 9 => "0%", 10 => "0.00%", 11 => "0.00E+00",
        14 => "\u0001", 15 => "d-mmm-yy", 16 => "d-mmm", 17 => "mmm-yy", 18 => "h:mm AM/PM", 19 => "h:mm:ss AM/PM", 20 => "h:mm", 21 => "h:mm:ss", 22 => "\u0002",
        41 or 42 => "#,##0", 43 or 44 => "#,##0.00", 45 => "mm:ss", 46 => "[h]:mm:ss", 47 => "mm:ss", 48 => "0.0E+0", 49 => "@", _ => null
    };
    public static string Date(DateTime date) => date.ToString(date.TimeOfDay == TimeSpan.Zero ? "d" : "g", Culture);
    public static string General(double value)
    {
        double size = Math.Abs(value);
        if (size >= 1e15 || (size > 0 && size < 1e-9)) return value.ToString("0.#####E+0", Culture);
        int whole = size < 1 ? 1 : (int)Math.Floor(Math.Log10(size)) + 1;
        return value.ToString("0." + new string('#', Math.Clamp(11 - whole, 0, 10)), Culture);
    }

    public static string Show(double value, string? code, bool from1904)
    {
        if (string.IsNullOrEmpty(code) || code == "@" || code.StartsWith("General", StringComparison.OrdinalIgnoreCase)) return General(value);
        try
        {
            if (code is "\u0001" or "\u0002") return Moment(value, from1904) is { } built ? built.ToString(code == "\u0001" ? "d" : "g", Culture) : General(value);
            var sections = Sections(code);
            int section = sections.Count > 1 && value < 0 ? 1 : sections.Count > 2 && value == 0 ? 2 : 0;
            if (section == 1 || sections.Count > 2) value = section == 1 ? Math.Abs(value) : value;
            string chosen = sections[section];
            return IsDate(chosen) ? DateText(value, chosen, from1904) : Number(value, chosen);
        }
        catch (Exception ex) when (ex is FormatException or ArgumentException or OverflowException) { return General(value); }
    }
    private static List<string> Sections(string code)
    {
        var result = new List<string>();
        var part = new StringBuilder();
        for (int i = 0; i < code.Length; i++)
        {
            char c = code[i];
            if (c == '"') { int end = code.IndexOf('"', i + 1); if (end < 0) end = code.Length - 1; part.Append(code, i, end - i + 1); i = end; }
            else if (c == '\\' && i + 1 < code.Length) { part.Append(c).Append(code[++i]); }
            else if (c == ';') { result.Add(part.ToString()); part.Clear(); }
            else part.Append(c);
        }
        result.Add(part.ToString());
        return result;
    }
    private static bool IsDate(string code)
    {
        for (int i = 0; i < code.Length; i++)
        {
            char c = code[i];
            if (c == '"') { i = code.IndexOf('"', i + 1); if (i < 0) return false; }
            else if (c is '\\' or '_' or '*') i++;
            else if (c == '[')
            {
                int end = code.IndexOf(']', i);
                if (end < 0) return false;
                if (end > i + 1 && code[(i + 1)..end].All(x => "hHmMsS".Contains(x))) return true;
                i = end;
            }
            else if ("yYdDhHsSmM".Contains(c)) return true;
            else if ("0#?".Contains(c)) return false;
        }
        return false;
    }
    private static DateTime? Moment(double value, bool from1904)
    {
        if (from1904) value += 1462;
        if (value < 0 || value > 2958465.99) return null;
        // Excel counts a 29 February 1900 that never was.
        if (value < 60) value += 1;
        return DateTime.FromOADate(Math.Round(value * 86400) / 86400);
    }
    private static string DateText(double value, string code, bool from1904)
    {
        if (Moment(value, from1904) is not { } date) return General(value);
        bool half = code.Contains("AM/PM", StringComparison.OrdinalIgnoreCase) || code.Contains("A/P", StringComparison.OrdinalIgnoreCase);
        var result = new StringBuilder();
        char previous = ' ';
        var culture = Culture;
        for (int i = 0; i < code.Length; i++)
        {
            char c = char.ToLowerInvariant(code[i]);
            if (c == '"') { int end = code.IndexOf('"', i + 1); if (end < 0) break; result.Append(code, i + 1, end - i - 1); i = end; continue; }
            if (c == '\\') { if (i + 1 < code.Length) result.Append(code[++i]); continue; }
            if (c is '_' or '*') { i++; continue; }
            if (c == '[')
            {
                int end = code.IndexOf(']', i);
                if (end < 0) break;
                string inside = code[(i + 1)..end].ToLowerInvariant();
                if (inside.Length > 0 && inside.All(x => x == 'h')) { result.Append(((long)Math.Floor(value * 24 + 1e-9)).ToString(inside.Length > 1 ? "00" : "0")); previous = 'h'; }
                else if (inside.Length > 0 && inside.All(x => x == 'm')) { result.Append(((long)Math.Floor(value * 1440 + 1e-9)).ToString(inside.Length > 1 ? "00" : "0")); previous = 'm'; }
                else if (inside.Length > 0 && inside.All(x => x == 's')) { result.Append((long)Math.Round(value * 86400)); previous = 's'; }
                i = end; continue;
            }
            if (c == 'a' && half)
            {
                int length = string.Compare(code, i, "AM/PM", 0, 5, StringComparison.OrdinalIgnoreCase) == 0 ? 5 : string.Compare(code, i, "A/P", 0, 3, StringComparison.OrdinalIgnoreCase) == 0 ? 3 : 0;
                if (length > 0) { result.Append(date.Hour < 12 ? "AM" : "PM"); i += length - 1; continue; }
            }
            if (c is 'y' or 'm' or 'd' or 'h' or 's')
            {
                int run = 1;
                while (i + run < code.Length && char.ToLowerInvariant(code[i + run]) == c) run++;
                int hour = half ? (date.Hour % 12 == 0 ? 12 : date.Hour % 12) : date.Hour;
                bool minutes = c == 'm' && run <= 2 && (previous == 'h' || NextIs(code, i + run, 's'));
                result.Append(c switch
                {
                    'y' => run > 2 ? date.Year.ToString("0000") : (date.Year % 100).ToString("00"),
                    'd' => run switch { 1 => date.Day.ToString(), 2 => date.Day.ToString("00"), 3 => culture.DateTimeFormat.GetAbbreviatedDayName(date.DayOfWeek), _ => culture.DateTimeFormat.GetDayName(date.DayOfWeek) },
                    'h' => hour.ToString(run > 1 ? "00" : "0"),
                    's' => date.Second.ToString(run > 1 ? "00" : "0"),
                    _ when minutes => date.Minute.ToString(run > 1 ? "00" : "0"),
                    _ => run switch { 1 => date.Month.ToString(), 2 => date.Month.ToString("00"), 3 => culture.DateTimeFormat.GetAbbreviatedMonthName(date.Month), 5 => culture.DateTimeFormat.GetMonthName(date.Month)[..1], _ => culture.DateTimeFormat.GetMonthName(date.Month) }
                });
                previous = c; i += run - 1; continue;
            }
            if (c == '@') continue;
            // Fractions of a second are not shown.
            if (c == '.' && i + 1 < code.Length && code[i + 1] == '0') { while (i + 1 < code.Length && code[i + 1] == '0') i++; continue; }
            result.Append(code[i]);
        }
        return result.ToString().Trim();
    }
    private static bool NextIs(string code, int at, char wanted)
    {
        for (; at < code.Length; at++) if (char.IsLetter(code[at])) return char.ToLowerInvariant(code[at]) == wanted;
        return false;
    }
    private static string Number(double value, string code)
    {
        var before = new StringBuilder();
        var after = new StringBuilder();
        var digits = new StringBuilder();
        bool percent = false;
        for (int i = 0; i < code.Length; i++)
        {
            char c = code[i];
            var literal = digits.Length == 0 ? before : after;
            if (c == '"') { int end = code.IndexOf('"', i + 1); if (end < 0) end = code.Length; literal.Append(code, i + 1, end - i - 1); i = end; }
            else if (c == '\\') { if (i + 1 < code.Length) literal.Append(code[++i]); }
            else if (c is '_' or '*') i++;
            else if (c == '[')
            {
                int end = code.IndexOf(']', i);
                if (end < 0) break;
                string inside = code[(i + 1)..end];
                if (inside.StartsWith('$')) literal.Append(inside[1..].Split('-')[0]); // currency; colours and conditions are dropped
                i = end;
            }
            else if (c is '0' or '#' or '?' or '.' or ',') digits.Append(c);
            else if (c == '%') { percent = true; after.Append(c); }
            else if (c is 'E' or 'e' && i + 1 < code.Length && code[i + 1] is '+' or '-')
            {
                int places = digits.ToString() is var text && text.IndexOf('.') is >= 0 and var dot ? text.Length - dot - 1 : 0;
                return before + value.ToString("0" + (places > 0 ? "." + new string('0', places) : "") + "E+00", Culture) + after;
            }
            else if (c == '/' && digits.Length > 0) return General(value); // fractions
            else literal.Append(c);
        }
        string shape = digits.ToString();
        if (shape.Length == 0) return (before.ToString() + after).Trim();
        if (percent) value *= 100;
        while (shape.EndsWith(',')) { value /= 1000; shape = shape[..^1]; }
        int point = shape.IndexOf('.');
        string whole = point < 0 ? shape : shape[..point], part = point < 0 ? "" : shape[(point + 1)..].Replace(",", "");
        if (part.EndsWith(',')) part = part.TrimEnd(',');
        bool groups = whole.Contains(',');
        int zeros = whole.Count(c => c == '0');
        string format = (groups ? "#,##" : "") + new string('0', zeros > 0 ? zeros : 0);
        if (zeros == 0) format = groups ? "#,###" : "#";
        if (part.Length > 0) format += "." + part.Replace('?', '0');
        return (before + value.ToString(format, Culture) + after).Trim();
    }
}

// Parts inside Office and OpenDocument files, which are zip archives of XML.
internal static class OfficeZip
{
    private const long PartLimit = 400L << 20;
    public static ZipArchive Open(string path)
    {
        var stream = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete);
        try { return new(stream, ZipArchiveMode.Read); }
        catch { stream.Dispose(); throw; }
    }
    private static readonly XmlReaderSettings settings = new() { DtdProcessing = DtdProcessing.Prohibit, XmlResolver = null, CloseInput = true };
    public static XmlReader? Reader(ZipArchive zip, string part) => zip.GetEntry(part) is { } entry && entry.Length <= PartLimit ? XmlReader.Create(entry.Open(), settings) : null;
    public static XElement? Xml(ZipArchive zip, string part)
    {
        if (zip.GetEntry(part) is not { Length: <= 80 << 20 } entry) return null;
        using var reader = XmlReader.Create(entry.Open(), settings);
        return XElement.Load(reader, LoadOptions.PreserveWhitespace);
    }
    public static byte[]? Bytes(string path, string part)
    {
        try
        {
            using var zip = Open(path);
            if (zip.GetEntry(part) is not { Length: > 0 and <= 30 << 20 } entry) return null;
            using var stream = entry.Open();
            using var memory = new MemoryStream();
            stream.CopyTo(memory);
            return memory.ToArray();
        }
        catch (Exception ex) when (ex is IOException or InvalidDataException or UnauthorizedAccessException) { return null; }
    }
    // Main part of an Office file, and what it links to.
    public static (string Part, Dictionary<string, (string Type, string Part)> Links) MainPart(ZipArchive zip)
    {
        var part = Links(zip, "").Values.FirstOrDefault(l => l.Type.EndsWith("/officeDocument")).Part ?? throw new InvalidDataException("Not an Office file.");
        return (part, Links(zip, part));
    }
    public static Dictionary<string, (string Type, string Part)> Links(ZipArchive zip, string part)
    {
        var result = new Dictionary<string, (string, string)>();
        string folder = part.Contains('/') ? part[..(part.LastIndexOf('/') + 1)] : "", name = part[folder.Length..];
        if (Xml(zip, folder + "_rels/" + name + ".rels") is not { } list) return result;
        foreach (var item in list.Elements())
            if (item.Value("TargetMode") != "External" && item.Value("Id") is { } id && item.Value("Target") is { } target)
                result[id] = (item.Value("Type") ?? "", Resolve(folder, target));
        return result;
    }
    private static string Resolve(string folder, string target)
    {
        if (target.StartsWith('/')) return target[1..];
        var parts = folder.Split('/', StringSplitOptions.RemoveEmptyEntries).ToList();
        foreach (var piece in target.Split('/'))
        {
            if (piece == "..") { if (parts.Count > 0) parts.RemoveAt(parts.Count - 1); }
            else if (piece is not ("" or ".")) parts.Add(piece);
        }
        return string.Join('/', parts);
    }
    // Names without their namespace: the strict and the usual variants differ only there.
    public static string? Value(this XElement element, string attribute) => element.Attributes().FirstOrDefault(a => a.Name.LocalName == attribute && !a.IsNamespaceDeclaration)?.Value;
    public static XElement? Child(this XElement element, string name) => element.Elements().FirstOrDefault(e => e.Name.LocalName == name);
    public static IEnumerable<XElement> Named(this XElement element, string name) => element.Descendants().Where(e => e.Name.LocalName == name);
}

internal static class TextDecoding
{
    public static string Read(string path, int limit, out bool cut)
    {
        using var stream = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete);
        var bytes = new byte[(int)Math.Min(stream.Length, limit)];
        int read = stream.ReadAtLeast(bytes, bytes.Length, throwOnEndOfStream: false);
        cut = stream.Length > read;
        return Decode(bytes.AsSpan(0, read));
    }
    public static string Decode(ReadOnlySpan<byte> bytes)
    {
        if (bytes.StartsWith((ReadOnlySpan<byte>)[0xEF, 0xBB, 0xBF])) return Encoding.UTF8.GetString(bytes[3..]);
        if (bytes.StartsWith((ReadOnlySpan<byte>)[0xFF, 0xFE])) return Encoding.Unicode.GetString(bytes[2..]);
        if (bytes.StartsWith((ReadOnlySpan<byte>)[0xFE, 0xFF])) return Encoding.BigEndianUnicode.GetString(bytes[2..]);
        string text = Encoding.UTF8.GetString(bytes);
        // A cut can split the last character; anything earlier means it is not UTF-8.
        return text.AsSpan(0, Math.Max(0, text.Length - 4)).Contains('�') ? Western.GetString(bytes) : text;
    }
    private static Encoding? western;
    public static Encoding Western
    {
        get
        {
            if (western != null) return western;
            Encoding.RegisterProvider(CodePagesEncodingProvider.Instance);
            return western = Encoding.GetEncoding(1252);
        }
    }
}
