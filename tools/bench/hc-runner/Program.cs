// HcRunner: parse a word list with the published HermitCrab NuGet and report wall time, words and GC.
//   HcRunner <grammar.hc.xml> <words.txt> --cpus N --limit-ms MS --result <result.json> [--words-out <words.tsv>]
// Natural parallel mode: the Morpher gets maxDegreeOfParallelism = N and N workers take words in file order, so the
// words attempted are always a prefix of the list. HermitCrab has no per-word or per-run time limit: at --limit-ms the
// runner stops taking words, writes its result and exits, abandoning words still in flight (counted as attempted, not
// finished). The result file is rewritten every second so a process killed at a memory cap leaves its last counts.
// Exit 0: wrote a result. 1: usage. 2: the grammar did not load.
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Text;
using System.Threading;
using SIL.Machine.Morphology.HermitCrab;

namespace HcRunner
{
    internal static class Program
    {
        static int Main(string[] args)
        {
            string grammar = null, words = null, result = null, wordsOut = null;
            int cpus = Environment.ProcessorCount;
            long limitMs = 20 * 60 * 1000;
            var positional = new List<string>();
            for (int i = 0; i < args.Length; i++)
            {
                switch (args[i])
                {
                    case "--cpus": cpus = int.Parse(args[++i]); break;
                    case "--limit-ms": limitMs = long.Parse(args[++i]); break;
                    case "--result": result = args[++i]; break;
                    case "--words-out": wordsOut = args[++i]; break;
                    default: positional.Add(args[i]); break;
                }
            }
            if (positional.Count != 2 || result == null || cpus < 1)
            {
                Console.Error.WriteLine("usage: HcRunner <grammar.hc.xml> <words.txt> --cpus N --limit-ms MS --result <result.json> [--words-out <words.tsv>]");
                return 1;
            }
            grammar = positional[0];
            words = positional[1];
            var list = File.ReadAllLines(words, new UTF8Encoding(false)).Select(w => w.Trim()).Where(w => w.Length > 0).ToArray();

            var machineVersion = typeof(Morpher).Assembly.GetName().Version?.ToString() ?? "?";
            var informational = (typeof(Morpher).Assembly
                .GetCustomAttributes(typeof(System.Reflection.AssemblyInformationalVersionAttribute), false)
                .FirstOrDefault() as System.Reflection.AssemblyInformationalVersionAttribute)?.InformationalVersion ?? machineVersion;

            var wall = Stopwatch.StartNew();
            Morpher morpher;
            try
            {
                var language = XmlLanguageLoader.Load(grammar);
                morpher = new Morpher(new TraceManager { RetainWords = false }, language, cpus);
            }
            catch (Exception e)
            {
                Console.Error.WriteLine("grammar load failed: " + e.Message);
                return 2;
            }
            long loadMs = wall.ElapsedMilliseconds;

            int next = -1, started = 0, finished = 0, withParse = 0;
            long parses = 0;
            var counts = new int[list.Length];
            var ms = new int[list.Length];
            bool stopped = false;
            var parseClock = Stopwatch.StartNew();
            long deadline = Math.Max(0, limitMs - loadMs); // the limit covers the whole process, load included

            string Snapshot(bool final)
            {
                int s = Volatile.Read(ref started), f = Volatile.Read(ref finished);
                return "{\"hermitcrab_version\":\"" + informational + "\",\"cpus\":" + cpus
                    + ",\"words_total\":" + list.Length + ",\"words_attempted\":" + s + ",\"words_finished\":" + f
                    + ",\"words_with_parse\":" + Volatile.Read(ref withParse) + ",\"parses\":" + Interlocked.Read(ref parses)
                    + ",\"load_ms\":" + loadMs + ",\"parse_ms\":" + parseClock.ElapsedMilliseconds
                    + ",\"stopped_at_limit\":" + (Volatile.Read(ref stopped) ? "true" : "false")
                    + ",\"gc_pause_ms\":" + (long)GC.GetTotalPauseDuration().TotalMilliseconds
                    + ",\"gc_gen0\":" + GC.CollectionCount(0) + ",\"gc_gen1\":" + GC.CollectionCount(1) + ",\"gc_gen2\":" + GC.CollectionCount(2)
                    + ",\"final\":" + (final ? "true" : "false") + "}";
            }
            void Write(bool final)
            {
                var tmp = result + ".tmp";
                File.WriteAllText(tmp, Snapshot(final));
                File.Move(tmp, result, true);
            }

            var workers = new List<Thread>();
            for (int w = 0; w < cpus; w++)
            {
                var t = new Thread(() =>
                {
                    while (!Volatile.Read(ref stopped))
                    {
                        int i = Interlocked.Increment(ref next);
                        if (i >= list.Length) return;
                        if (parseClock.ElapsedMilliseconds >= deadline) { Volatile.Write(ref stopped, true); return; }
                        Interlocked.Increment(ref started);
                        var sw = Stopwatch.StartNew();
                        int n = 0;
                        try { n = morpher.ParseWord(list[i], out _, false).Count(); }
                        catch (Exception) { n = 0; }
                        counts[i] = n;
                        ms[i] = (int)sw.ElapsedMilliseconds;
                        Interlocked.Add(ref parses, n);
                        if (n > 0) Interlocked.Increment(ref withParse);
                        Interlocked.Increment(ref finished);
                    }
                }) { IsBackground = true };
                workers.Add(t);
                t.Start();
            }

            while (true)
            {
                bool allDone = workers.All(t => !t.IsAlive);
                if (allDone) break;
                if (parseClock.ElapsedMilliseconds >= deadline + 50)
                {
                    // Words still running past the limit: stop here and report them as attempted but not finished.
                    Volatile.Write(ref stopped, true);
                    break;
                }
                Thread.Sleep(200);
                if (parseClock.ElapsedMilliseconds / 1000 != (parseClock.ElapsedMilliseconds - 200) / 1000) Write(false);
            }
            // A run that took every word is not stopped at the limit even if the flag raced.
            if (Volatile.Read(ref finished) == list.Length) Volatile.Write(ref stopped, false);
            parseClock.Stop();
            Write(true);
            if (wordsOut != null)
            {
                var sb = new StringBuilder();
                int s = Volatile.Read(ref started);
                for (int i = 0; i < Math.Min(s, list.Length); i++) sb.Append(list[i]).Append('\t').Append(counts[i]).Append('\t').Append(ms[i]).Append('\n');
                File.WriteAllText(wordsOut, sb.ToString(), new UTF8Encoding(false));
            }
            Environment.Exit(0);
            return 0;
        }
    }
}
