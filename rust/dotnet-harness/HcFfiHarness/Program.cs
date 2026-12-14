// .NET 10 P/Invoke harness for pg-ffi's `pangloss_ffi.dll` (plan §4.2, M8). Proves the C ABI is
// genuinely callable from managed code with real P/Invoke marshalling — struct layout, calling
// convention, UTF-8 string handling — not just from Rust's own test harness. See the .csproj for
// why this stands in for the (unreachable on this machine) net48 FieldWorks-style host.
//
// Usage: HcFfiHarness <path-to-pangloss_ffi.dll> <indonesian-hc.xml> <indonesian-words.txt>
// (ABI 6: hc_service_open takes a sources JSON object; parses go through hc_service_call, the one JSON entry point.)

using System.Runtime.InteropServices;
using System.Text;

if (args.Length < 3)
{
    Console.Error.WriteLine("usage: HcFfiHarness <pangloss_ffi.dll path> <grammar.xml> <words.txt>");
    return 1;
}

string dllPath = Path.GetFullPath(args[0]);
string grammarPath = args[1];
string wordsPath = args[2];

// Load the native library from an explicit path rather than relying on PATH/probing — mirrors
// plan §4.2's note that net48 needs an explicit LoadLibrary-style resolution; NativeLibrary.Load
// with a full path is the .NET 10 equivalent and keeps this harness independent of CWD/PATH.
NativeLibrary.SetDllImportResolver(typeof(Native).Assembly, (name, assembly, searchPath) =>
    name == Native.LibraryName ? NativeLibrary.Load(dllPath) : IntPtr.Zero);

Console.WriteLine($"[harness] loading native library: {dllPath}");
int abiVersion = Native.hc_abi_version();
Console.WriteLine($"[harness] hc_abi_version() = {abiVersion}");

byte[] xmlBytes = File.ReadAllBytes(grammarPath);
string[] words = File.ReadAllLines(wordsPath).Select(l => l.Trim()).Where(l => l.Length > 0).ToArray();
Console.WriteLine($"[harness] grammar: {grammarPath} ({xmlBytes.Length} bytes); words: {words.Length}");

IntPtr handle;
Native.HcError err;
unsafe
{
    fixed (byte* xmlPtr = xmlBytes)
    {
        int code = Native.hc_grammar_load(xmlPtr, (UIntPtr)xmlBytes.Length, out handle, out err);
        if (code != 0)
        {
            Console.Error.WriteLine($"[harness] hc_grammar_load FAILED: code={code}, message={Native.ReadMessage(err.Message)}");
            Native.hc_buf_free(ref err.Message);
            return 1;
        }
    }
}
Native.hc_buf_free(ref err.Message); // HcResultBuf::EMPTY on success — hc_buf_free must no-op cleanly
Console.WriteLine($"[harness] hc_grammar_load OK, handle=0x{handle:X}");

// --- Error-path sanity check: deliberately malformed UTF-8 must round-trip a real error message
// through the nested HcError.Message struct, proving the nested-struct marshalling (not just the
// top-level HcResultBuf) is laid out correctly. ---
{
    byte[] badUtf8 = { 0xFF, 0xFE, 0x00 };
    unsafe
    {
        fixed (byte* p = badUtf8)
        {
            int code = Native.hc_grammar_load(p, (UIntPtr)badUtf8.Length, out _, out var badErr);
            string msg = Native.ReadMessage(badErr.Message);
            Console.WriteLine($"[harness] deliberate bad-UTF-8 grammar load: code={code}, message={msg}");
            if (code == 0 || msg.Length == 0)
            {
                Console.Error.WriteLine("[harness] expected a nonzero code and a non-empty message for invalid UTF-8 input");
                Native.hc_buf_free(ref badErr.Message);
                return 1;
            }
            Native.hc_buf_free(ref badErr.Message);
        }
    }
}

// --- hc_service_open / hc_service_call: the one parse entry point. One JSON request per word. ---
IntPtr service;
Native.HcResultBuf readyBuf;
unsafe
{
    int openCode = Native.hc_service_open(handle, null, UIntPtr.Zero, out service, out readyBuf, out Native.HcError openErr);
    if (openCode != 0)
    {
        Console.Error.WriteLine($"[harness] hc_service_open FAILED: code={openCode}, message={Native.ReadMessage(openErr.Message)}");
        Native.hc_buf_free(ref openErr.Message);
        return 1;
    }
}
Console.WriteLine($"[harness] ready: {Native.ReadMessage(readyBuf)}");
Native.hc_buf_free(ref readyBuf);

int okWords = 0, cappedWords = 0, otherStatus = 0;
for (int i = 0; i < words.Length; i++)
{
    string request = System.Text.Json.JsonSerializer.Serialize(new { id = i.ToString(), op = "parse", word = words[i] });
    byte[] rb = Encoding.UTF8.GetBytes(request);
    unsafe
    {
        fixed (byte* rp = rb)
        {
            int code = Native.hc_service_call(service, rp, (UIntPtr)rb.Length, out Native.HcResultBuf outBuf);
            if (code != 0)
            {
                Console.Error.WriteLine($"[harness] hc_service_call FAILED: code={code}");
                return 1;
            }
            using var doc = System.Text.Json.JsonDocument.Parse(Native.ReadMessage(outBuf));
            Native.hc_buf_free(ref outBuf);
            var root = doc.RootElement;
            if (root.GetProperty("type").GetString() != "result")
            {
                Console.Error.WriteLine($"[harness] parse of '{words[i]}' was refused: {root}");
                return 1;
            }
            string status = root.GetProperty("status").GetString() ?? "";
            if (status == "ok") okWords++;
            else if (status == "CAP") cappedWords++;
            else otherStatus++;
        }
    }
}
Console.WriteLine(
    $"[harness] hc_service_call x{words.Length}: {okWords} ok, {cappedWords} capped, {otherStatus} other status");

Native.hc_service_free(service);
Native.hc_grammar_free(handle);
Console.WriteLine("[harness] hc_grammar_free OK — all calls succeeded, ABI is callable from managed .NET code");
return 0;

internal static class Native
{
    public const string LibraryName = "pangloss_ffi";

    [StructLayout(LayoutKind.Sequential)]
    public struct HcResultBuf
    {
        public IntPtr Data;
        public UIntPtr Len;
        public UIntPtr Cap;
    }

    [StructLayout(LayoutKind.Sequential)]
    public struct HcError
    {
        public int Code;
        public int Pad;
        public HcResultBuf Message;
    }

    [DllImport(LibraryName, CallingConvention = CallingConvention.Cdecl)]
    public static extern int hc_abi_version();

    [DllImport(LibraryName, CallingConvention = CallingConvention.Cdecl)]
    public static unsafe extern int hc_grammar_load(byte* xmlUtf8, UIntPtr len, out IntPtr handle, out HcError err);

    [DllImport(LibraryName, CallingConvention = CallingConvention.Cdecl)]
    public static extern void hc_grammar_free(IntPtr handle);

    [DllImport(LibraryName, CallingConvention = CallingConvention.Cdecl)]
    public static unsafe extern int hc_service_open(IntPtr grammar, byte* sourcesJson, UIntPtr sourcesLen, out IntPtr service, out HcResultBuf ready, out HcError err);

    [DllImport(LibraryName, CallingConvention = CallingConvention.Cdecl)]
    public static unsafe extern int hc_service_call(IntPtr service, byte* requestUtf8, UIntPtr len, out HcResultBuf outBuf);

    [DllImport(LibraryName, CallingConvention = CallingConvention.Cdecl)]
    public static extern void hc_service_free(IntPtr service);

    [DllImport(LibraryName, CallingConvention = CallingConvention.Cdecl)]
    public static extern void hc_buf_free(ref HcResultBuf buf);

    public static string ReadMessage(HcResultBuf buf)
    {
        if (buf.Data == IntPtr.Zero || buf.Len == UIntPtr.Zero) return string.Empty;
        var bytes = new byte[(int)buf.Len];
        Marshal.Copy(buf.Data, bytes, 0, bytes.Length);
        return Encoding.UTF8.GetString(bytes);
    }
}
