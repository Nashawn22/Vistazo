using System.Text;
using System.Text.RegularExpressions;

namespace Vistazo;

// Markdown as blocks. Pictures are read only from the disk, next to the file;
// those on the web are shown by name, so opening a file never contacts anyone.
internal sealed partial class DocumentFile
{
    private static readonly Regex Heading = new(@"^ {0,3}(#{1,6})(?:\s+(.*?))?(?:\s+#+)?\s*$", RegexOptions.Compiled);
    private static readonly Regex Item = new(@"^(\s*)([-*+]|\d{1,9}[.)])(?:\s+(.*))?$", RegexOptions.Compiled);
    private static readonly Regex Fence = new(@"^\s*(`{3,}|~{3,})\s*(.*)$", RegexOptions.Compiled);
    private static readonly Regex Rule = new(@"^ {0,3}(?:(?:\*\s*){3,}|(?:-\s*){3,}|(?:_\s*){3,})$", RegexOptions.Compiled);
    private static readonly Regex Divider = new(@"^\s*\|?\s*:?-+:?\s*(?:\|\s*:?-+:?\s*)*\|?\s*$", RegexOptions.Compiled);
    private static readonly Regex Image = new(@"^!\[([^\]]*)\]\(\s*<?([^)\s>]+)>?[^)]*\)$", RegexOptions.Compiled);

    private void ReadMarkdown(string source)
    {
        var lines = source.Replace("\r\n", "\n").Replace('\r', '\n').Split('\n');
        int at = 0;
        // Front matter: shown as it is.
        if (lines.Length > 2 && lines[0].TrimEnd() == "---" && Array.FindIndex(lines, 1, l => l.TrimEnd() is "---" or "...") is > 0 and <= 60 and var close)
        {
            AddCode(lines[1..close]);
            at = close + 1;
        }
        Markdown(lines[at..], 0);
    }
    private void AddCode(string[] lines)
    {
        // Long listings in pieces, so only what is on screen is laid out.
        for (int i = 0; i < Math.Max(1, lines.Length); i += 120)
            Add(new() { Kind = BlockKind.Code, Spans = [new(string.Join('\n', lines.Skip(i).Take(120)).Replace("\t", "    "))] });
    }
    private void Markdown(string[] lines, int quote)
    {
        var paragraph = new List<string>();
        void EndParagraph()
        {
            if (paragraph.Count == 0) return;
            var text = new StringBuilder();
            for (int i = 0; i < paragraph.Count; i++)
            {
                string line = paragraph[i];
                bool hard = line.EndsWith("  ") || line.EndsWith('\\') || Regex.IsMatch(line, @"<br\s*/?>\s*$");
                text.Append(line.TrimEnd('\\').Trim());
                if (i + 1 < paragraph.Count) text.Append(hard ? "\n" : " ");
            }
            paragraph.Clear();
            AddText(text.ToString(), quote > 0 ? BlockKind.Quote : BlockKind.Paragraph, quote, "");
        }
        bool comment = false;
        for (int i = 0; i < lines.Length; i++)
        {
            string line = lines[i];
            if (comment) { if (line.Contains("-->")) comment = false; continue; }
            if (line.TrimStart().StartsWith("<!--")) { EndParagraph(); comment = !line.Contains("-->"); continue; }
            if (line.Trim().Length == 0) { EndParagraph(); continue; }
            if (Fence.Match(line) is { Success: true } fence && !fence.Groups[2].Value.Contains('`'))
            {
                EndParagraph();
                string mark = fence.Groups[1].Value;
                int indent = line.Length - line.TrimStart().Length, end = i + 1;
                while (end < lines.Length && !(lines[end].Trim() is var candidate && candidate.Length >= mark.Length && candidate.All(c => c == mark[0]))) end++;
                AddCode(lines[(i + 1)..Math.Min(end, lines.Length)].Select(l => l.Length >= indent && l[..indent].Trim().Length == 0 ? l[indent..] : l.TrimStart()).ToArray());
                i = end; continue;
            }
            if (Heading.Match(line) is { Success: true } heading)
            {
                EndParagraph();
                AddText(heading.Groups[2].Value, BlockKind.Heading, heading.Groups[1].Length, "");
                continue;
            }
            // Underlined headings.
            if (paragraph.Count > 0 && Regex.IsMatch(line, @"^ {0,3}(=+|-{2,})\s*$"))
            {
                string title = string.Join(' ', paragraph.Select(p => p.Trim()));
                paragraph.Clear();
                AddText(title, BlockKind.Heading, line.TrimStart()[0] == '=' ? 1 : 2, "");
                continue;
            }
            if (Rule.IsMatch(line)) { EndParagraph(); Add(new() { Kind = BlockKind.Rule }); continue; }
            if (line.TrimStart().StartsWith('>'))
            {
                EndParagraph();
                var inside = new List<string>();
                for (; i < lines.Length && lines[i].Trim().Length > 0 && (lines[i].TrimStart().StartsWith('>') || !Item.IsMatch(lines[i]) && !Heading.IsMatch(lines[i]) && !Fence.IsMatch(lines[i])); i++)
                {
                    string text = lines[i].TrimStart();
                    inside.Add(!text.StartsWith('>') ? text : text.Length > 1 && text[1] == ' ' ? text[2..] : text[1..]);
                }
                i--;
                if (quote < 8) Markdown([.. inside], quote + 1); else foreach (var text in inside) AddText(text, BlockKind.Quote, quote, "");
                continue;
            }
            if (line.Contains('|') && i + 1 < lines.Length && lines[i + 1].Contains('-') && lines[i + 1].Contains('|') && Divider.IsMatch(lines[i + 1]))
            {
                EndParagraph();
                var rows = new List<List<List<TextSpan>>> { Row(line) };
                for (i += 2; i < lines.Length && lines[i].Contains('|') && lines[i].Trim().Length > 0; i++) rows.Add(Row(lines[i]));
                i--;
                AddTable(rows, true);
                continue;
            }
            if (Item.Match(line) is { Success: true } item && (paragraph.Count == 0 || item.Groups[3].Length > 0 && (!char.IsDigit(item.Groups[2].Value[0]) || item.Groups[2].Value is "1." or "1)")))
            {
                EndParagraph();
                string text = item.Groups[3].Value, marker = item.Groups[2].Value;
                marker = char.IsDigit(marker[0]) ? marker : "•";
                if (Regex.Match(text, @"^\[([ xX])\]\s+") is { Success: true } task) { marker = task.Groups[1].Value == " " ? "☐" : "☑︎"; text = text[task.Length..]; }
                // Lines that go on with the same item.
                while (i + 1 < lines.Length && lines[i + 1].Trim().Length > 0 && !Item.IsMatch(lines[i + 1]) && !Heading.IsMatch(lines[i + 1]) && !Fence.IsMatch(lines[i + 1]) && !lines[i + 1].TrimStart().StartsWith('>') && !Rule.IsMatch(lines[i + 1])) text += " " + lines[++i].Trim();
                AddText(text, BlockKind.Item, Math.Min(8, Columns(item.Groups[1].Value) / 2), marker);
                continue;
            }
            if (paragraph.Count == 0 && (line.StartsWith("    ") || line.StartsWith('\t')) && (blocks.Count == 0 || blocks[^1].Kind != BlockKind.Item))
            {
                var code = new List<string>();
                for (; i < lines.Length && (lines[i].StartsWith("    ") || lines[i].StartsWith('\t') || lines[i].Trim().Length == 0); i++) code.Add(lines[i].StartsWith('\t') ? lines[i][1..] : lines[i].Length >= 4 ? lines[i][4..] : "");
                i--;
                while (code.Count > 0 && code[^1].Trim().Length == 0) code.RemoveAt(code.Count - 1);
                AddCode([.. code]);
                continue;
            }
            paragraph.Add(line);
        }
        EndParagraph();
    }
    private static int Columns(string indent) => indent.Sum(c => c == '\t' ? 4 : 1);
    private static List<List<TextSpan>> Row(string line)
    {
        line = line.Trim();
        if (line.StartsWith('|')) line = line[1..];
        if (line.EndsWith('|') && !line.EndsWith("\\|")) line = line[..^1];
        return Regex.Split(line, @"(?<!\\)\|").Select(cell => Inline(cell.Trim().Replace("\\|", "|"))).ToList();
    }
    private void AddText(string text, BlockKind kind, int level, string marker)
    {
        text = text.Trim();
        if (Image.Match(text) is { Success: true } image && LocalPicture(image.Groups[2].Value) is { } local) { Add(new() { Kind = BlockKind.Picture, Picture = () => File.ReadAllBytes(local) }); return; }
        var spans = Inline(text);
        if (spans.Any(s => s.Text.Trim().Length > 0)) Add(new() { Kind = kind, Level = level, Marker = marker, Spans = spans });
    }
    private string? LocalPicture(string target)
    {
        try
        {
            // No addresses, no network folders: only files in this folder or below it.
            if (target.Contains(':') || target.StartsWith("//") || target.StartsWith("\\\\")) return null;
            string folder = Path.GetFullPath(Path.GetDirectoryName(path)!).TrimEnd('\\') + "\\", full = Path.GetFullPath(Path.Combine(folder, Uri.UnescapeDataString(target.Split('?', '#')[0]).TrimStart('/')));
            return full.StartsWith(folder, StringComparison.OrdinalIgnoreCase) && new FileInfo(full) is { Exists: true, Length: < 30 << 20 } file && ((int)file.Attributes & 0x441000) == 0 ? full : null;
        }
        catch (Exception ex) when (ex is ArgumentException or IOException or NotSupportedException or UnauthorizedAccessException or UriFormatException) { return null; }
    }

    private static List<TextSpan> Inline(string text)
    {
        var result = new List<TextSpan>();
        Inline(text, new(""), result, 0);
        return Tidy(result);
    }
    private static void Inline(string text, TextSpan look, List<TextSpan> result, int depth)
    {
        var plain = new StringBuilder();
        void Flush() { if (plain.Length > 0) { result.Add(look with { Text = System.Net.WebUtility.HtmlDecode(plain.ToString()) }); plain.Clear(); } }
        for (int i = 0; i < text.Length; i++)
        {
            char c = text[i];
            if (depth > 10) { plain.Append(c); continue; }
            if (c == '\\' && i + 1 < text.Length && char.IsPunctuation(text[i + 1]) | char.IsSymbol(text[i + 1])) { plain.Append(text[++i]); continue; }
            if (c == '`')
            {
                int run = 1;
                while (i + run < text.Length && text[i + run] == '`') run++;
                int end = i + run;
                while ((end = text.IndexOf(new string('`', run), end, StringComparison.Ordinal)) >= 0 && end + run < text.Length && text[end + run] == '`') { while (end < text.Length && text[end] == '`') end++; }
                if (end > 0)
                {
                    Flush();
                    string code = text[(i + run)..end];
                    if (code.Length > 2 && code[0] == ' ' && code[^1] == ' ' && code.Trim().Length > 0) code = code[1..^1];
                    result.Add(look with { Text = code, Code = true });
                    i = end + run - 1; continue;
                }
                plain.Append('`', run); i += run - 1; continue;
            }
            bool picture = c == '!' && i + 1 < text.Length && text[i + 1] == '[';
            if (c == '[' || picture)
            {
                int open = picture ? i + 1 : i, close = Matching(text, open, '[', ']');
                if (close > 0)
                {
                    int end = close;
                    bool link = false;
                    if (close + 1 < text.Length && text[close + 1] == '(' && Matching(text, close + 1, '(', ')') is > 0 and var target) { end = target; link = true; }
                    else if (close + 1 < text.Length && text[close + 1] == '[' && text.IndexOf(']', close + 2) is > 0 and var reference) { end = reference; link = true; }
                    if (link)
                    {
                        Flush();
                        string label = text[(open + 1)..close];
                        if (picture) result.Add(look with { Text = label.Length > 0 ? $"[{label}]" : "[imagen]", Italic = true });
                        else Inline(label, look with { Link = true }, result, depth + 1);
                        i = end; continue;
                    }
                }
            }
            if (c == '<' && text.IndexOf('>', i) is > 0 and var tagEnd && (i + 1 < text.Length && (char.IsAsciiLetter(text[i + 1]) || text[i + 1] is '/' or '!')))
            {
                string tag = text[(i + 1)..tagEnd];
                Flush();
                if (Regex.IsMatch(tag, @"^(https?://|mailto:)|^[^\s/]+@[^\s]+$")) result.Add(look with { Text = tag, Link = true });
                else if (Regex.IsMatch(tag, @"^br\s*/?$", RegexOptions.IgnoreCase)) result.Add(look with { Text = "\n" });
                i = tagEnd; continue;
            }
            if (c is '*' or '_' or '~')
            {
                int run = 1;
                while (i + run < text.Length && text[i + run] == c) run++;
                int use = c == '~' ? (run == 2 ? 2 : 0) : Math.Min(run, 3);
                bool wordBefore = i > 0 && char.IsLetterOrDigit(text[i - 1]), spaceAfter = i + run >= text.Length || char.IsWhiteSpace(text[i + run]);
                if (use > 0 && !spaceAfter && !(c == '_' && wordBefore) && Closing(text, i + run, c, use) is > 0 and var end)
                {
                    Flush();
                    plain.Append(c, run - use); Flush();
                    var inner = c == '~' ? look with { Strike = true } : look with { Bold = look.Bold || use >= 2, Italic = look.Italic || use != 2 };
                    Inline(text[(i + run)..end], inner, result, depth + 1);
                    i = end + use - 1; continue;
                }
                plain.Append(c, run); i += run - 1; continue;
            }
            if (c == 'h' && (i == 0 || !char.IsLetterOrDigit(text[i - 1])) && Regex.Match(text[i..Math.Min(text.Length, i + 8)], "^https?://") is { Success: true })
            {
                int end = i;
                while (end < text.Length && !char.IsWhiteSpace(text[end]) && text[end] is not ('<' or '>' or ')' or ']' or '"')) end++;
                while (end > i && text[end - 1] is '.' or ',' or ';' or ':' or '*' or '_') end--;
                Flush();
                result.Add(look with { Text = text[i..end], Link = true });
                i = end - 1; continue;
            }
            plain.Append(c);
        }
        Flush();
    }
    private static int Matching(string text, int open, char left, char right)
    {
        int level = 0;
        for (int i = open; i < text.Length && i < open + 4000; i++)
        {
            if (text[i] == '\\') i++;
            else if (text[i] == left) level++;
            else if (text[i] == right && --level == 0) return i;
        }
        return -1;
    }
    private static int Closing(string text, int from, char mark, int count)
    {
        for (int i = from; i < text.Length; i++)
        {
            if (text[i] == '\\') { i++; continue; }
            if (text[i] == '`') { int end = text.IndexOf('`', i + 1); if (end > 0) i = end; continue; }
            if (text[i] != mark) continue;
            int run = 1;
            while (i + run < text.Length && text[i + run] == mark) run++;
            bool spaceBefore = char.IsWhiteSpace(text[i - 1]), wordAfter = i + run < text.Length && char.IsLetterOrDigit(text[i + run]);
            if (i > from && !spaceBefore && !(mark == '_' && wordAfter) && (run == count || run > count && run != 2 && count != 1 || run == 3)) return i + run - count;
            i += run - 1;
        }
        return -1;
    }
}
