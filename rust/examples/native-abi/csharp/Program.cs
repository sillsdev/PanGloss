using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;

internal static class Native
{
    private const string Library = "pangloss_ffi";
    [StructLayout(LayoutKind.Sequential)] internal struct Buffer { internal IntPtr Data; internal nuint Len; internal nuint Cap; }
    [StructLayout(LayoutKind.Sequential)] internal struct Error { internal int Code; internal int Pad; internal Buffer Message; }
    [DllImport(Library, CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)] internal static extern int hc_grammar_load(byte[] xml, nuint len, out IntPtr handle, out Error error);
    [DllImport(Library, CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)] internal static extern void hc_grammar_free(IntPtr handle);
    [DllImport(Library, CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)] internal static extern void hc_buf_free(ref Buffer buffer);
    [DllImport(Library, CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)] internal static extern int hc_service_open(IntPtr grammar, byte[]? sources, nuint len, out IntPtr service, IntPtr ready, out Error error);
    [DllImport(Library, CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)] internal static extern int hc_service_call(IntPtr service, byte[] request, nuint len, out Buffer output);
    [DllImport(Library, CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)] internal static extern void hc_service_free(IntPtr service);

    internal static void Configure(string path) => NativeLibrary.SetDllImportResolver(typeof(Native).Assembly,
        (_, _, _) => NativeLibrary.Load(Path.GetFullPath(path)));
}

internal static class Program
{
    private static JsonElement Call(IntPtr service, string op, Dictionary<string, object>? members = null)
    {
        var request = new Dictionary<string, object>(members ?? new()) { ["id"] = op, ["op"] = op };
        byte[] bytes = JsonSerializer.SerializeToUtf8Bytes(request);
        int status = Native.hc_service_call(service, bytes, (nuint)bytes.Length, out Native.Buffer output);
        if (status != 0 || output.Data == IntPtr.Zero) throw new InvalidOperationException($"{op} transport failure: {status}");
        try
        {
            byte[] result = new byte[(int)output.Len];
            Marshal.Copy(output.Data, result, 0, result.Length);
            using JsonDocument response = JsonDocument.Parse(result);
            if (response.RootElement.GetProperty("type").GetString() != "result")
                throw new InvalidOperationException($"{op} refused: {response.RootElement}");
            return response.RootElement.Clone();
        }
        finally { Native.hc_buf_free(ref output); }
    }

    private static bool Accepted(IntPtr service, string word) =>
        Call(service, "check", new() { ["checks"] = new[] { new { word } } })
            .GetProperty("results")[0].GetProperty("status").GetString() == "accepted";

    private static void Require(bool condition, string message)
    {
        if (!condition) throw new InvalidOperationException(message);
    }

    private static object LexiconDocument(object[] signatures, object[] entries) => new
    {
        schemaVersion = 2, grammarName = "LexiconToy", sourceGrammarFingerprint = "sha256_any",
        glossLanguage = "en", signatures, entries,
    };

    private static int Main(string[] args)
    {
        if (args.Length != 2) { Console.Error.WriteLine("usage: PanGlossNativeSmoke LIBRARY GRAMMAR_XML"); return 2; }
        Native.Configure(args[0]);
        byte[] xml = File.ReadAllBytes(args[1]);
        int status = Native.hc_grammar_load(xml, (nuint)xml.Length, out IntPtr grammar, out Native.Error error);
        if (status != 0)
        {
            string message = error.Message.Data == IntPtr.Zero ? "" : Marshal.PtrToStringUTF8(error.Message.Data, (int)error.Message.Len)!;
            if (error.Message.Data != IntPtr.Zero) Native.hc_buf_free(ref error.Message);
            throw new InvalidOperationException($"grammar load failed ({status}): {message}");
        }
        if (error.Message.Data != IntPtr.Zero) Native.hc_buf_free(ref error.Message);
        IntPtr service = IntPtr.Zero;
        try
        {
            Require(Native.hc_service_open(grammar, null, 0, out service, IntPtr.Zero, out error) == 0, "service open failed");
            var stemClass = JsonNode.Parse(Call(service, "inventory").GetProperty("stemClasses")[0].GetRawText())!.AsObject();
            stemClass.Remove("info");
            stemClass.Remove("properNoun");
            var entry = new
            {
                id = "pgl_BwcHBwcHBwcHBwcHBwcHBw", stem = "nupa", gloss = "host smoke",
                signatures = new[] { stemClass["id"]!.GetValue<string>() },
                dateCreated = "2026-01-01 00:00:00.000", dateModified = "2026-01-01 00:00:00.000",
                authority = "supplied", state = "active",
            };
            Require(!Accepted(service, "nupasi"), "the stem is accepted before it is added");
            JsonElement added = Call(service, "lexicon", new() { ["document"] = LexiconDocument([stemClass], [entry]) });
            Require(added.GetProperty("changed").GetBoolean() && added.GetProperty("inactive").GetArrayLength() == 0, $"the stem was not added: {added}");
            Require(Accepted(service, "nupasi"), "inflected added stem not found");
            Require(!Accepted(service, "kitabu"), "the word is accepted before it is listed");
            Call(service, "wordLists", new() { ["document"] = "format = \"pangloss-word-lists/v2\"\nlanguage = \"en\"\naccepted = [\"kitabu\"]\nignored = []\n" });
            Require(Accepted(service, "kitabu"), "accepted word not honoured");
            Call(service, "lexicon", new() { ["document"] = LexiconDocument([], []) });
            Require(!Accepted(service, "nupasi"), "removed stem is still accepted");
            return 0;
        }
        finally
        {
            if (service != IntPtr.Zero) Native.hc_service_free(service);
            Native.hc_grammar_free(grammar);
        }
    }
}
