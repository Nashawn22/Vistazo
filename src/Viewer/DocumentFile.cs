using System.Globalization;
using System.IO.Compression;
using System.Text;
using System.Text.RegularExpressions;
using System.Xml.Linq;

namespace Vistazo;

// the text of a document as a list of blocks: Word, OpenDocument, RTF,
// PowerPoint and Markdown. Nothing is run, and nothing is fetched from the network.
internal sealed record TextSpan(string Text, bool Bold = false, bool Italic = false, bool Underline = false, bool Strike = false, bool Code = false, bool Link = false);
internal enum BlockKind { Paragraph, Heading, Item, Code, Quote, Rule, TableRow, Picture, Slide, Plain }
internal enum BlockAlign { Left, Center, Right }
internal sealed class Block
{
    public BlockKind Kind;
    public int Level;
    public string Marker = "";
    public BlockAlign Align;
    public bool Header;
    public List<TextSpan> Spans = [];
    public List<List<TextSpan>> Cells = [];
    public double[] Weights = [];
    public Func<byte[]?>? Picture;
    public double Width, Height;
    public int Length => Spans.Sum(s => s.Text.Length);
}

internal sealed partial class DocumentFile
{
    private const int BlockLimit = 30000;
    private readonly string path;
    private readonly List<Block> blocks = [];
    public IReadOnlyList<Block> Blocks => blocks;
    public int Slides { get; private set; }

    public static DocumentFile Open(string path)
    {
        var file = new DocumentFile(path);
        switch (Path.GetExtension(path).ToLowerInvariant())
        {
            case ".md" or ".markdown" or ".mdown" or ".mkd" or ".mdx": file.ReadMarkdown(TextDecoding.Read(path, 4 << 20, out _)); break;
            case ".rtf": file.ReadRtf(); break;
            case ".odt" or ".ott" or ".odp": file.ReadOpenDocument(); break;
            case ".pptx" or ".pptm" or ".ppsx" or ".potx": file.ReadSlides(); break;
            default: file.ReadWord(); break;
        }
        return file;
    }
    // Plain text in pieces, so only what is on screen is laid out.
    public static DocumentFile FromText(string text)
    {
        var file = new DocumentFile("");
        var lines = text.Replace("\r\n", "\n").Replace('\r', '\n').Replace("\t", "    ").Split('\n');
        for (int i = 0; i < lines.Length;)
        {
            int from = i, size = 0;
            while (i < lines.Length && i - from < 50 && (size == 0 || size + lines[i].Length < 6000)) size += lines[i++].Length + 1;
            file.Add(new() { Kind = BlockKind.Plain, Spans = [new(string.Join('\n', lines[from..i]))] });
        }
        return file;
    }
    private DocumentFile(string path) => this.path = path;
    private void Add(Block block) { if (blocks.Count < BlockLimit) blocks.Add(block); }

    // Joins neighbours that look the same and drops the empty ones.
    private static List<TextSpan> Tidy(List<TextSpan> spans)
    {
        var result = new List<TextSpan>();
        foreach (var span in spans)
        {
            if (span.Text.Length == 0) continue;
            if (result.Count > 0 && result[^1] with { Text = "" } == span with { Text = "" }) result[^1] = result[^1] with { Text = result[^1].Text + span.Text };
            else result.Add(span);
        }
        return result;
    }
    private void AddTable(List<List<List<TextSpan>>> rows, bool header)
    {
        int columns = Math.Min(40, rows.Count == 0 ? 0 : rows.Max(r => r.Count));
        if (columns == 0) return;
        var weights = new double[columns];
        foreach (var row in rows.Take(200))
            for (int i = 0; i < Math.Min(columns, row.Count); i++) weights[i] = Math.Max(weights[i], Math.Clamp(row[i].Sum(s => s.Text.Length), 4, 48));
        for (int i = 0; i < columns; i++) weights[i] = Math.Max(4, weights[i]);
        for (int r = 0; r < rows.Count; r++) Add(new() { Kind = BlockKind.TableRow, Cells = rows[r], Weights = weights, Header = header && r == 0 });
    }

    // ---- Word
    private sealed record WordStyle(string? Parent, int? Outline, string Name, string? NumberId, int NumberLevel, bool? Bold, bool? Italic);
    private readonly Dictionary<string, WordStyle> wordStyles = [];
    private readonly Dictionary<string, (string Kind, string Text, int Start)> wordLists = [];
    private readonly Dictionary<string, int> wordCounters = [];
    private Dictionary<string, (string Type, string Part)> wordLinks = [];

    private void ReadWord()
    {
        using var zip = OfficeZip.Open(path);
        var (part, links) = OfficeZip.MainPart(zip);
        wordLinks = links;
        var document = OfficeZip.Xml(zip, part) ?? throw new InvalidDataException("No document.");
        if (links.Values.FirstOrDefault(l => l.Type.EndsWith("/styles")).Part is { Length: > 0 } stylePart && OfficeZip.Xml(zip, stylePart) is { } styles)
            foreach (var style in styles.Elements().Where(e => e.Name.LocalName == "style"))
            {
                var paragraph = style.Child("pPr"); var run = style.Child("rPr");
                int? outline = int.TryParse(paragraph?.Child("outlineLvl")?.Value("val"), out int level) ? level : null;
                int.TryParse(paragraph?.Child("numPr")?.Child("ilvl")?.Value("val"), out int numberLevel);
                wordStyles[style.Value("styleId") ?? ""] = new(style.Child("basedOn")?.Value("val"), outline, style.Child("name")?.Value("val") ?? "", paragraph?.Child("numPr")?.Child("numId")?.Value("val"), numberLevel, Toggle(run, "b"), Toggle(run, "i"));
            }
        if (links.Values.FirstOrDefault(l => l.Type.EndsWith("/numbering")).Part is { Length: > 0 } listPart && OfficeZip.Xml(zip, listPart) is { } lists)
        {
            var shapes = lists.Elements().Where(e => e.Name.LocalName == "abstractNum").ToDictionary(e => e.Value("abstractNumId") ?? "", e => e);
            foreach (var list in lists.Elements().Where(e => e.Name.LocalName == "num"))
                if (list.Child("abstractNumId")?.Value("val") is { } id && shapes.TryGetValue(id, out var shape))
                    foreach (var level in shape.Elements().Where(e => e.Name.LocalName == "lvl"))
                        wordLists[list.Value("numId") + ":" + level.Value("ilvl")] = (level.Child("numFmt")?.Value("val") ?? "bullet", level.Child("lvlText")?.Value("val") ?? "", int.TryParse(level.Child("start")?.Value("val"), out int start) ? start : 1);
        }
        if (document.Child("body") is { } body) WordBody(body, 0);
    }
    private static bool? Toggle(XElement? properties, string name) => properties?.Child(name) is { } found ? found.Value("val") is not ("0" or "false" or "off") : null;
    private T? Inherited<T>(string? id, Func<WordStyle, T?> value)
    {
        for (int i = 0; i < 12 && id != null && wordStyles.TryGetValue(id, out var style); i++, id = style.Parent)
            if (value(style) is { } found) return found;
        return default;
    }
    private void WordBody(XElement body, int depth)
    {
        if (depth > 20) return;
        foreach (var element in body.Elements())
        {
            switch (element.Name.LocalName)
            {
                case "p": WordParagraph(element, depth); break;
                case "tbl": WordTable(element, depth); break;
                case "sdt": if (element.Child("sdtContent") is { } content) WordBody(content, depth + 1); break;
                case "ins" or "moveTo" or "customXml" or "smartTag": WordBody(element, depth + 1); break;
                case "AlternateContent": if (element.Child("Choice") is { } choice) WordBody(choice, depth + 1); break;
            }
        }
    }
    private void WordParagraph(XElement paragraph, int depth)
    {
        var properties = paragraph.Child("pPr");
        string? style = properties?.Child("pStyle")?.Value("val");
        int heading = 0;
        string? outline = properties?.Child("outlineLvl")?.Value("val");
        if (int.TryParse(outline, out int own) && own < 9) heading = own + 1;
        else if (Inherited(style, s => s.Outline) is { } inherited && inherited < 9) heading = inherited + 1;
        else if (style != null && wordStyles.TryGetValue(style, out var named) && named.Name.Equals("title", StringComparison.OrdinalIgnoreCase)) heading = 1;
        bool bold = heading == 0 && (Inherited(style, s => s.Bold) ?? false), italic = Inherited(style, s => s.Italic) ?? false;
        var block = new Block { Kind = heading > 0 ? BlockKind.Heading : BlockKind.Paragraph, Level = Math.Min(6, heading) };
        block.Align = properties?.Child("jc")?.Value("val") switch { "center" => BlockAlign.Center, "right" or "end" => BlockAlign.Right, _ => BlockAlign.Left };
        var pictures = new List<Block>();
        var boxes = new List<XElement>();
        WordRuns(paragraph, block.Spans, bold, italic, false, pictures, boxes, 0);
        block.Spans = Tidy(block.Spans);

        var number = properties?.Child("numPr");
        string? list = number?.Child("numId")?.Value("val") ?? Inherited(style, s => s.NumberId);
        int level = int.TryParse(number?.Child("ilvl")?.Value("val"), out int explicitLevel) ? explicitLevel : Inherited(style, s => s.NumberId) != null && style != null && wordStyles.TryGetValue(style, out var listed) ? listed.NumberLevel : 0;
        if (list is not (null or "0") && block.Spans.Count > 0 && wordLists.TryGetValue(list + ":" + level, out var shape))
        {
            string marker = Marker(list, level, shape);
            if (heading > 0) { if (shape.Kind != "bullet" && marker.Length > 0) block.Spans.Insert(0, new(marker + " ")); }
            else { block.Kind = BlockKind.Item; block.Level = level; block.Marker = marker; }
        }
        bool rule = block.Spans.Count == 0 && properties?.Child("pBdr")?.Child("bottom") != null;
        if (block.Spans.Any(s => s.Text.Trim().Length > 0)) Add(block);
        else if (rule) Add(new() { Kind = BlockKind.Rule });
        foreach (var picture in pictures) { picture.Align = block.Align; Add(picture); }
        foreach (var box in boxes) WordBody(box, depth + 1);
    }
    private string Marker(string list, int level, (string Kind, string Text, int Start) shape)
    {
        string Key(int l) => list + ":" + l;
        int value = wordCounters[Key(level)] = wordCounters.TryGetValue(Key(level), out int last) ? last + 1 : shape.Start;
        for (int deeper = level + 1; deeper < 9; deeper++) wordCounters.Remove(Key(deeper));
        if (shape.Kind == "bullet") return "•";
        if (shape.Kind == "none") return "";
        string text = shape.Text;
        for (int l = 0; l <= level; l++)
        {
            int count = l == level ? value : wordCounters.TryGetValue(Key(l), out int upper) ? upper : 1;
            string kind = wordLists.TryGetValue(Key(l), out var at) ? at.Kind : "decimal";
            text = text.Replace("%" + (l + 1), Count(count, kind));
        }
        return text;
    }
    private static string Count(int value, string kind)
    {
        switch (kind)
        {
            case "lowerLetter" or "upperLetter":
                var letters = "";
                for (int v = Math.Max(1, value); v > 0; v = (v - 1) / 26) letters = (char)('a' + (v - 1) % 26) + letters;
                return kind[0] == 'u' ? letters.ToUpperInvariant() : letters;
            case "lowerRoman" or "upperRoman":
                var roman = new StringBuilder();
                int left = Math.Clamp(value, 1, 3999);
                foreach (var (amount, sign) in new[] { (1000, "m"), (900, "cm"), (500, "d"), (400, "cd"), (100, "c"), (90, "xc"), (50, "l"), (40, "xl"), (10, "x"), (9, "ix"), (5, "v"), (4, "iv"), (1, "i") })
                    for (; left >= amount; left -= amount) roman.Append(sign);
                return kind[0] == 'u' ? roman.ToString().ToUpperInvariant() : roman.ToString();
            default: return value.ToString();
        }
    }
    private void WordRuns(XElement parent, List<TextSpan> spans, bool bold, bool italic, bool link, List<Block> pictures, List<XElement> boxes, int depth)
    {
        if (depth > 20) return;
        foreach (var element in parent.Elements())
        {
            switch (element.Name.LocalName)
            {
                case "r":
                    var properties = element.Child("rPr");
                    string? style = properties?.Child("rStyle")?.Value("val");
                    if (Toggle(properties, "vanish") == true) break;
                    var look = new TextSpan("", Toggle(properties, "b") ?? Inherited(style, s => s.Bold) ?? bold, Toggle(properties, "i") ?? Inherited(style, s => s.Italic) ?? italic,
                        properties?.Child("u")?.Value("val") is not (null or "none") && !link, Toggle(properties, "strike") == true, false, link);
                    WordRun(element, look, spans, pictures, boxes, 0);
                    break;
                case "hyperlink": WordRuns(element, spans, bold, italic, true, pictures, boxes, depth + 1); break;
                case "ins" or "moveTo" or "smartTag" or "customXml" or "fldSimple" or "sdtContent" or "sdt" or "dir" or "bdo": WordRuns(element, spans, bold, italic, link, pictures, boxes, depth + 1); break;
                case "oMath" or "oMathPara": spans.Add(new(string.Concat(element.Named("t").Select(t => t.Value)), Italic: true)); break;
            }
        }
    }
    private void WordRun(XElement run, TextSpan look, List<TextSpan> spans, List<Block> pictures, List<XElement> boxes, int depth)
    {
        if (depth > 12) return;
        foreach (var piece in run.Elements())
        {
            switch (piece.Name.LocalName)
            {
                case "t": spans.Add(look with { Text = piece.Value }); break;
                case "tab" or "ptab": spans.Add(look with { Text = "    " }); break;
                case "br" or "cr": if (piece.Value("type") is not ("page" or "column")) spans.Add(look with { Text = "\n" }); break;
                case "noBreakHyphen": spans.Add(look with { Text = "-" }); break;
                case "AlternateContent": if (piece.Child("Choice") is { } choice) WordRun(choice, look, spans, pictures, boxes, depth + 1); break;
                case "drawing" or "pict" or "object":
                    boxes.AddRange(piece.Named("txbxContent").Where(b => !b.Ancestors().TakeWhile(a => a != piece).Any(a => a.Name.LocalName is "txbxContent" or "Fallback")));
                    var size = piece.Named("extent").FirstOrDefault();
                    foreach (var image in piece.Descendants().Where(e => e.Name.LocalName is "blip" or "imagedata" && !e.Ancestors().TakeWhile(a => a != piece).Any(a => a.Name.LocalName is "txbxContent" or "Fallback")))
                        if (Picture(wordLinks, image.Value("embed") ?? image.Value("id")) is { } picture)
                        {
                            if (double.TryParse(size?.Value("cx"), out double w) && double.TryParse(size?.Value("cy"), out double h) && w > 0 && h > 0) { picture.Width = w / 9525; picture.Height = h / 9525; }
                            pictures.Add(picture);
                        }
                    break;
            }
        }
    }
    private Block? Picture(Dictionary<string, (string Type, string Part)> links, string? id) =>
        id != null && links.TryGetValue(id, out var link) && link.Type.EndsWith("/image") ? new Block { Kind = BlockKind.Picture, Picture = () => OfficeZip.Bytes(path, link.Part) } : null;
    private void WordTable(XElement table, int depth)
    {
        var rows = new List<List<List<TextSpan>>>();
        var pictures = new List<Block>();
        foreach (var row in Wrapped(table, "tr"))
        {
            var cells = new List<List<TextSpan>>();
            foreach (var cell in Wrapped(row, "tc"))
            {
                var spans = new List<TextSpan>();
                // Paragraphs of nested tables are listed in the same cell.
                foreach (var paragraph in cell.Named("p").Where(p => !p.Ancestors().TakeWhile(a => a != cell).Any(a => a.Name.LocalName is "txbxContent" or "Fallback")))
                {
                    if (spans.Count > 0) spans.Add(new("\n"));
                    string? style = paragraph.Child("pPr")?.Child("pStyle")?.Value("val");
                    WordRuns(paragraph, spans, Inherited(style, s => s.Bold) ?? false, Inherited(style, s => s.Italic) ?? false, false, pictures, [], 0);
                }
                while (spans.Count > 0 && spans[^1].Text.Trim().Length == 0) spans.RemoveAt(spans.Count - 1);
                cells.Add(Tidy(spans));
                int span = int.TryParse(cell.Child("tcPr")?.Child("gridSpan")?.Value("val"), out int wide) ? Math.Clamp(wide, 1, 40) : 1;
                for (int i = 1; i < span; i++) cells.Add([]);
            }
            rows.Add(cells);
        }
        // A one-cell table is only a frame around text.
        AddTable(rows, rows.Count > 1 && table.Named("tblHeader").Any());
        foreach (var picture in pictures) Add(picture);
    }
    private static IEnumerable<XElement> Wrapped(XElement parent, string name)
    {
        foreach (var child in parent.Elements())
        {
            if (child.Name.LocalName == name) yield return child;
            else if (child.Name.LocalName is "sdt" or "sdtContent" or "ins" or "customXml") foreach (var inner in Wrapped(child, name)) yield return inner;
        }
    }

    // ---- PowerPoint: the text and pictures of each slide, in order
    private void ReadSlides()
    {
        using var zip = OfficeZip.Open(path);
        var (part, links) = OfficeZip.MainPart(zip);
        var show = OfficeZip.Xml(zip, part) ?? throw new InvalidDataException("No presentation.");
        foreach (var entry in show.Named("sldId"))
        {
            if (entry.Attributes().FirstOrDefault(a => a.Name.LocalName == "id" && a.Name.NamespaceName.Length > 0)?.Value is not { } id || !links.TryGetValue(id, out var link)) continue;
            if (OfficeZip.Xml(zip, link.Part) is not { } slide) continue;
            var slideLinks = OfficeZip.Links(zip, link.Part);
            Slides++;
            Add(new() { Kind = BlockKind.Slide, Marker = "Diapositiva " + Slides });
            if (slide.Child("cSld")?.Child("spTree") is { } shapes) SlideShapes(shapes, slideLinks, 0);
        }
    }
    private void SlideShapes(XElement shapes, Dictionary<string, (string Type, string Part)> links, int depth)
    {
        if (depth > 12) return;
        foreach (var shape in shapes.Elements())
        {
            switch (shape.Name.LocalName)
            {
                case "grpSp": SlideShapes(shape, links, depth + 1); break;
                case "AlternateContent": if (shape.Child("Choice") is { } choice) SlideShapes(choice, links, depth + 1); break;
                case "sp":
                    string kind = shape.Named("ph").FirstOrDefault()?.Value("type") ?? "";
                    if (kind is "sldNum" or "dt" or "ftr") break;
                    foreach (var paragraph in shape.Child("txBody")?.Elements().Where(e => e.Name.LocalName == "p") ?? [])
                    {
                        var spans = SlideSpans(paragraph);
                        if (!spans.Any(s => s.Text.Trim().Length > 0)) continue;
                        int.TryParse(paragraph.Child("pPr")?.Value("lvl"), out int level);
                        bool title = kind is "title" or "ctrTitle", body = kind is "body" or "" && shape.Named("ph").Any() && paragraph.Child("pPr")?.Child("buNone") == null;
                        Add(new() { Kind = title ? BlockKind.Heading : body ? BlockKind.Item : BlockKind.Paragraph, Level = title ? 2 : body ? level : 0, Marker = body ? "•" : "", Spans = spans });
                    }
                    break;
                case "pic":
                    if (Picture(links, shape.Named("blip").FirstOrDefault()?.Value("embed")) is { } picture)
                    {
                        var size = shape.Child("spPr")?.Child("xfrm")?.Child("ext");
                        if (double.TryParse(size?.Value("cx"), out double w) && double.TryParse(size?.Value("cy"), out double h) && w > 0 && h > 0) { picture.Width = w / 9525; picture.Height = h / 9525; }
                        Add(picture);
                    }
                    break;
                case "graphicFrame":
                    if (shape.Named("tbl").FirstOrDefault() is { } table)
                        AddTable(table.Elements().Where(e => e.Name.LocalName == "tr").Select(r => r.Elements().Where(e => e.Name.LocalName == "tc").Select(c => Tidy(c.Named("p").SelectMany((p, i) => i == 0 ? SlideSpans(p) : SlideSpans(p).Prepend(new("\n"))).ToList())).ToList()).ToList(), true);
                    break;
            }
        }
    }
    private static List<TextSpan> SlideSpans(XElement paragraph)
    {
        var spans = new List<TextSpan>();
        foreach (var run in paragraph.Elements())
        {
            if (run.Name.LocalName == "br") spans.Add(new("\n"));
            else if (run.Name.LocalName is "r" or "fld")
            {
                var look = run.Child("rPr");
                spans.Add(new(run.Child("t")?.Value ?? "", look?.Value("b") is "1" or "true", look?.Value("i") is "1" or "true", look?.Value("u") is not (null or "none"), Link: look?.Child("hlinkClick") != null));
            }
        }
        return Tidy(spans);
    }

    // ---- OpenDocument text and presentations
    private readonly Dictionary<string, (bool Bold, bool Italic, bool Underline, string? Parent)> openStyles = [];
    private void ReadOpenDocument()
    {
        using var zip = OfficeZip.Open(path);
        var content = OfficeZip.Xml(zip, "content.xml") ?? throw new InvalidDataException("No content.");
        foreach (var style in content.Named("style"))
        {
            var look = style.Child("text-properties");
            openStyles[style.Value("name") ?? ""] = (look?.Value("font-weight") is "bold", look?.Value("font-style") is "italic", look?.Value("text-underline-style") is not (null or "none"), style.Value("parent-style-name"));
        }
        if (content.Child("body") is { } body) OpenBody(body, 0, "", 0);
    }
    private void OpenBody(XElement parent, int listLevel, string marker, int depth)
    {
        if (depth > 30) return;
        foreach (var element in parent.Elements())
        {
            switch (element.Name.LocalName)
            {
                case "h": OpenParagraph(element, BlockKind.Heading, int.TryParse(element.Value("outline-level"), out int level) ? Math.Clamp(level, 1, 6) : 1, ""); break;
                case "p": OpenParagraph(element, listLevel > 0 ? BlockKind.Item : BlockKind.Paragraph, Math.Max(0, listLevel - 1), marker); marker = ""; break;
                case "list":
                    foreach (var item in element.Elements().Where(e => e.Name.LocalName is "list-item" or "list-header")) OpenBody(item, listLevel + 1, "•", depth + 1);
                    break;
                case "table":
                    var rows = new List<List<List<TextSpan>>>();
                    foreach (var row in element.Named("table-row").Where(r => r.Ancestors().First(a => a.Name.LocalName == "table") == element))
                        rows.Add(row.Elements().Where(e => e.Name.LocalName is "table-cell" or "covered-table-cell").Select(cell =>
                        {
                            var spans = new List<TextSpan>();
                            foreach (var line in cell.Descendants().Where(e => e.Name.LocalName is "p" or "h")) { if (spans.Count > 0) spans.Add(new("\n")); OpenSpans(line, spans, new(""), null, 0); }
                            return Tidy(spans);
                        }).ToList());
                    AddTable(rows, element.Child("table-header-rows") != null);
                    break;
                case "page": Slides++; Add(new() { Kind = BlockKind.Slide, Marker = "Diapositiva " + Slides }); OpenBody(element, 0, "", depth + 1); break;
                case "frame":
                    if (OpenPicture(element) is { } picture) Add(picture); else OpenBody(element, 0, "", depth + 1);
                    break;
                case "tracked-changes" or "notes" or "annotation" or "forms" or "sequence-decls": break;
                default: if (element.HasElements) OpenBody(element, listLevel, marker, depth + 1); break;
            }
        }
    }
    private Block? OpenPicture(XElement frame)
    {
        if (frame.Child("image")?.Value("href") is not { Length: > 0 } part || part.Contains(':') || frame.Child("text-box") != null) return null;
        return new() { Kind = BlockKind.Picture, Width = Length(frame.Value("width")), Height = Length(frame.Value("height")), Picture = () => OfficeZip.Bytes(path, part.StartsWith("./") ? part[2..] : part) };
    }
    private static double Length(string? text)
    {
        if (text == null) return 0;
        string unit = new(text.SkipWhile(c => !char.IsLetter(c)).ToArray());
        if (!double.TryParse(text[..^unit.Length], NumberStyles.Float, CultureInfo.InvariantCulture, out double value)) return 0;
        return value * unit switch { "cm" => 37.8, "mm" => 3.78, "in" => 96, "pt" => 1.333, "px" => 1, _ => 0 };
    }
    private void OpenParagraph(XElement paragraph, BlockKind kind, int level, string marker)
    {
        var pictures = new List<Block>();
        var spans = new List<TextSpan>();
        OpenSpans(paragraph, spans, kind == BlockKind.Heading ? new("") : OpenLook(new(""), paragraph.Value("style-name")), pictures, 0);
        spans = Tidy(spans);
        if (spans.Any(s => s.Text.Trim().Length > 0)) Add(new() { Kind = kind, Level = level, Marker = marker, Spans = spans });
        foreach (var picture in pictures) Add(picture);
    }
    private TextSpan OpenLook(TextSpan look, string? name)
    {
        for (int i = 0; i < 8 && name != null && openStyles.TryGetValue(name, out var style); i++, name = style.Parent)
            look = look with { Bold = look.Bold || style.Bold, Italic = look.Italic || style.Italic, Underline = look.Underline || style.Underline };
        return look;
    }
    private void OpenSpans(XElement parent, List<TextSpan> spans, TextSpan look, List<Block>? pictures, int depth)
    {
        if (depth > 20) return;
        foreach (var node in parent.Nodes())
        {
            if (node is XText text) { spans.Add(look with { Text = Regex.Replace(text.Value, "\\s+", " ") }); continue; }
            if (node is not XElement element) continue;
            switch (element.Name.LocalName)
            {
                case "span": OpenSpans(element, spans, OpenLook(look, element.Value("style-name")), pictures, depth + 1); break;
                case "a": OpenSpans(element, spans, look with { Link = true }, pictures, depth + 1); break;
                case "s": spans.Add(look with { Text = new string(' ', int.TryParse(element.Value("c"), out int count) ? Math.Clamp(count, 1, 200) : 1) }); break;
                case "tab": spans.Add(look with { Text = "    " }); break;
                case "line-break": spans.Add(look with { Text = "\n" }); break;
                case "frame":
                    if (OpenPicture(element) is { } picture) pictures?.Add(picture);
                    else foreach (var line in element.Named("p")) { if (spans.Count > 0) spans.Add(new("\n")); OpenSpans(line, spans, look, pictures, depth + 1); }
                    break;
                case "note" or "annotation" or "annotation-end" or "bookmark": break;
                default: OpenSpans(element, spans, look, pictures, depth + 1); break;
            }
        }
    }

    // ---- RTF
    private void ReadRtf()
    {
        string source;
        using (var stream = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete))
        {
            var bytes = new byte[(int)Math.Min(stream.Length, 24 << 20)];
            int read = stream.ReadAtLeast(bytes, bytes.Length, throwOnEndOfStream: false);
            source = Encoding.Latin1.GetString(bytes, 0, read);
        }
        if (!source.StartsWith("{\\rtf")) throw new InvalidDataException("Not RTF.");
        Encoding encoding = TextDecoding.Western;
        var states = new Stack<(TextSpan Look, bool Skip, int Unicode)>();
        var look = new TextSpan("");
        bool skip = false, starred = false, inTable = false;
        int unicode = 1, pending = 0;
        var text = new StringBuilder();
        var spans = new List<TextSpan>();
        var cells = new List<List<TextSpan>>();
        var rows = new List<List<List<TextSpan>>>();
        var align = BlockAlign.Left;
        void Flush() { if (text.Length > 0) { spans.Add(look with { Text = text.ToString() }); text.Clear(); } }
        void EndTable() { if (rows.Count > 0) { AddTable(rows, false); rows = []; } }
        void EndParagraph()
        {
            Flush();
            if (spans.Any(s => s.Text.Trim().Length > 0))
            {
                EndTable();
                var tidy = Tidy(spans);
                bool item = tidy[0].Text.TrimStart() is { Length: > 1 } start && start[0] is '•' or '·' or '';
                if (item) tidy[0] = tidy[0] with { Text = tidy[0].Text.TrimStart()[1..].TrimStart() };
                Add(new() { Kind = item ? BlockKind.Item : BlockKind.Paragraph, Marker = item ? "•" : "", Spans = tidy, Align = align });
            }
            spans = [];
        }
        void Put(string value) { if (!skip) text.Append(value); }
        for (int i = 0; i < source.Length && blocks.Count < BlockLimit; i++)
        {
            char c = source[i];
            if (c == '{') { states.Push((look, skip, unicode)); starred = false; continue; }
            if (c == '}') { if (states.Count == 0) break; Flush(); (look, skip, unicode) = states.Pop(); continue; }
            if (c is '\r' or '\n') continue;
            if (c != '\\')
            {
                if (pending > 0) pending--; else Put(c < 128 ? c.ToString() : encoding.GetString([(byte)c]));
                continue;
            }
            if (++i >= source.Length) break;
            c = source[i];
            if (c == '\'' && i + 2 < source.Length)
            {
                if (pending > 0) pending--;
                else if (byte.TryParse(source.AsSpan(i + 1, 2), NumberStyles.HexNumber, null, out byte code))
                {
                    // Double-byte alphabets use two in a row.
                    if (!encoding.IsSingleByte && code >= 0x80 && i + 6 < source.Length && source[i + 3] == '\\' && source[i + 4] == '\'' && byte.TryParse(source.AsSpan(i + 5, 2), NumberStyles.HexNumber, null, out byte second)) { Put(encoding.GetString([code, second])); i += 4; }
                    else Put(encoding.GetString([code]));
                }
                i += 2; continue;
            }
            if (!char.IsAsciiLetter(c))
            {
                if (c == '*') starred = true;
                else if (c == '~') Put(" ");
                else if (c == '_') Put("-");
                else if (c is '\\' or '{' or '}') { if (pending > 0) pending--; else Put(c.ToString()); }
                else if (c is '\r' or '\n' && !skip) EndParagraph();
                continue;
            }
            int from = i;
            while (i < source.Length && char.IsAsciiLetter(source[i])) i++;
            string word = source[from..i];
            int digits = i;
            if (i < source.Length && source[i] == '-') i++;
            while (i < source.Length && char.IsAsciiDigit(source[i])) i++;
            int? value = int.TryParse(source.AsSpan(digits, i - digits), out int parsed) ? parsed : null;
            if (i >= source.Length || source[i] != ' ') i--;
            if (starred) { starred = false; if (word is not ("shppict" or "pntext")) { skip = true; continue; } }
            switch (word)
            {
                case "fonttbl" or "colortbl" or "stylesheet" or "info" or "pict" or "header" or "footer" or "headerl" or "headerr" or "headerf" or "footerl" or "footerr" or "footerf" or "object" or "listtable" or "listoverridetable" or "fldinst" or "themedata" or "colorschememapping" or "datastore" or "latentstyles" or "nonshppict" or "xmlnstbl" or "rsidtbl" or "generator": skip = true; break;
                case "bin": i += Math.Max(0, value ?? 0); break;
                case "ansicpg": try { if (value is > 0) encoding = Encoding.GetEncoding(value.Value); } catch (Exception ex) when (ex is ArgumentException or NotSupportedException) { } break;
                case "uc": unicode = value ?? 1; break;
                case "u": if (value is { } point) { Put(((char)(ushort)point).ToString()); pending = unicode; } break;
                case "b": Flush(); look = look with { Bold = value != 0 }; break;
                case "i": Flush(); look = look with { Italic = value != 0 }; break;
                case "ul": Flush(); look = look with { Underline = value != 0 }; break;
                case "ulnone": Flush(); look = look with { Underline = false }; break;
                case "strike": Flush(); look = look with { Strike = value != 0 }; break;
                case "v": skip = value != 0 || skip && states.Count > 0 && states.Peek().Skip; break;
                case "plain": Flush(); look = new(""); break;
                case "pard": align = BlockAlign.Left; inTable = false; break;
                case "intbl": inTable = true; break;
                case "qc": align = BlockAlign.Center; break;
                case "qr": align = BlockAlign.Right; break;
                case "ql" or "qj": align = BlockAlign.Left; break;
                case "par" or "sect" when !skip: if (inTable) Put("\n"); else EndParagraph(); break;
                case "page" when !skip: EndParagraph(); break;
                case "line": Put("\n"); break;
                case "tab": Put("    "); break;
                case "cell" when !skip: Flush(); cells.Add(Tidy(spans)); spans = []; break;
                case "row" when !skip: if (cells.Count > 0) rows.Add(cells); cells = []; break;
                case "emdash": Put("—"); break;
                case "endash": Put("–"); break;
                case "bullet": Put("•"); break;
                case "lquote": Put("‘"); break;
                case "rquote": Put("’"); break;
                case "ldblquote": Put("“"); break;
                case "rdblquote": Put("”"); break;
            }
        }
        EndParagraph();
        EndTable();
    }
}
