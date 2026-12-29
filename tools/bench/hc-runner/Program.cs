// HcRunner: parse a word list with the published HermitCrab NuGet and report wall time, words and GC.
//   HcRunner <grammar.hc.xml> <words.txt> --cpus N --limit-ms MS --result <result.json> [--words-out <words.tsv>]
// --words-out rows are word\tparses\tms\tstatus (ok, errored or unfinished); parses is "-" when status is not ok.
// Natural parallel mode: the Morpher gets maxDegreeOfParallelism = N and N workers take words in file order, so the
// words attempted are always a prefix of the list. HermitCrab has no per-word or per-run time limit: at --limit-ms the
// runner stops taking words, writes its result and exits, abandoning words still in flight (counted as attempted, not
// finished). The result file is rewritten at most every 100 ms, when the counts changed, so a process killed at a memory cap leaves its last counts.
// A word counts as finished only if its parse returned before the deadline; a word still running at the deadline, or one
// that returns after it, is attempted but not finished. A word that throws OutOfMemoryException is not finished either:
// the run stops, the result says "oom":true and the exit code is 3 (the memory cap, read as .NET's GC heap limit).
// A word whose parse throws is counted as errored (its own field), never as finished, and the run goes on; the run is
// complete when finished + errored covers the list. An exception outside a parse stops the run ("crashed":true, exit 4).
// Exit 0: wrote a final result. 1: usage. 2: the grammar did not load. 3: out of memory (result written, "oom":true).
// 4: crashed. A result is final only with "final":true; a missing or non-final result is a run that did not end cleanly.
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
#if HC_38
                // 3.8.x: per-word parallelism cannot be capped (--cpus sets the word workers only; CPU affinity still
                // limits the process). RetainWords only affects traces, and tracing is off.
                morpher = new Morpher(new TraceManager(), language);
#else
                morpher = new Morpher(new TraceManager { RetainWords = false }, language, cpus);
#endif
            }
            catch (OutOfMemoryException)
            {
                Console.Error.WriteLine("out of memory while loading the grammar");
                File.WriteAllText(result, "{\"hermitcrab_version\":\"" + informational + "\",\"cpus\":" + cpus + ",\"words_total\":" + list.Length
                    + ",\"words_attempted\":0,\"words_finished\":0,\"words_errored\":0,\"words_with_parse\":0,\"parses\":0,\"load_ms\":" + wall.ElapsedMilliseconds
                    + ",\"parse_ms\":0,\"stopped_at_limit\":false,\"oom\":true,\"oom_phase\":\"load\",\"gc_pause_ms\":" + (long)GC.GetTotalPauseDuration().TotalMilliseconds
                    + ",\"gc_gen0\":" + GC.CollectionCount(0) + ",\"gc_gen1\":" + GC.CollectionCount(1) + ",\"gc_gen2\":" + GC.CollectionCount(2) + ",\"final\":true}");
                return 3;
            }
            catch (Exception e)
            {
                Console.Error.WriteLine("grammar load failed: " + e.Message);
                return 2;
            }
            long loadMs = wall.ElapsedMilliseconds;

            const int StatusOk = 1, StatusErrored = 2; // status[i] defaults to 0 (unfinished)
            int next = -1, started = 0, finished = 0, errored = 0, withParse = 0;
            long parses = 0;
            var counts = new int[list.Length];
            var ms = new int[list.Length];
            var status = new int[list.Length];
            bool stopped = false, oom = false, crashed = false;
            var parseClock = Stopwatch.StartNew();
            long deadline = Math.Max(0, limitMs - loadMs); // the limit covers the whole process, load included

            string Snapshot(bool final)
            {
                int s = Volatile.Read(ref started), f = Volatile.Read(ref finished);
                return "{\"hermitcrab_version\":\"" + informational + "\",\"cpus\":" + cpus
                    + ",\"words_total\":" + list.Length + ",\"words_attempted\":" + s + ",\"words_finished\":" + f + ",\"words_errored\":" + Volatile.Read(ref errored)
                    + ",\"words_with_parse\":" + Volatile.Read(ref withParse) + ",\"parses\":" + Interlocked.Read(ref parses)
                    + ",\"load_ms\":" + loadMs + ",\"parse_ms\":" + parseClock.ElapsedMilliseconds
                    + ",\"stopped_at_limit\":" + (Volatile.Read(ref stopped) ? "true" : "false")
                    + ",\"oom\":" + (Volatile.Read(ref oom) ? "true" : "false")
                    + ",\"crashed\":" + (Volatile.Read(ref crashed) ? "true" : "false")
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
                  try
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
                        catch (OutOfMemoryException) { Volatile.Write(ref oom, true); Volatile.Write(ref stopped, true); return; }
                        catch (Exception)
                        {
                            ms[i] = (int)sw.ElapsedMilliseconds;
                            Volatile.Write(ref status[i], StatusErrored);
                            Interlocked.Increment(ref errored);
                            if (parseClock.ElapsedMilliseconds > deadline) { Volatile.Write(ref stopped, true); return; }
                            continue;
                        }
                        if (parseClock.ElapsedMilliseconds > deadline) { Volatile.Write(ref stopped, true); return; }
                        counts[i] = n;
                        ms[i] = (int)sw.ElapsedMilliseconds;
                        Volatile.Write(ref status[i], StatusOk);
                        Interlocked.Add(ref parses, n);
                        if (n > 0) Interlocked.Increment(ref withParse);
                        Interlocked.Increment(ref finished);
                    }
                  }
                  catch (OutOfMemoryException) { Volatile.Write(ref oom, true); Volatile.Write(ref stopped, true); }
                  catch (Exception) { Volatile.Write(ref crashed, true); Volatile.Write(ref stopped, true); }
                }) { IsBackground = true };
                workers.Add(t);
                t.Start();
            }

            int lastStarted = -1, lastDone = -1;
            long lastWrite = -1000;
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
                // Returns as soon as that worker ends, so the parse clock stops when the last one does.
                workers.FirstOrDefault(t => t.IsAlive)?.Join(50);
                int s2 = Volatile.Read(ref started), f2 = Volatile.Read(ref finished) + Volatile.Read(ref errored);
                if ((s2 != lastStarted || f2 != lastDone) && parseClock.ElapsedMilliseconds - lastWrite >= 100)
                {
                    Write(false);
                    lastStarted = s2; lastDone = f2; lastWrite = parseClock.ElapsedMilliseconds;
                }
            }
            // Stopped at the limit means not every word finished before the deadline (and the cause was not memory).
            Volatile.Write(ref stopped, !Volatile.Read(ref oom) && !Volatile.Read(ref crashed) && Volatile.Read(ref finished) + Volatile.Read(ref errored) < list.Length);
            parseClock.Stop();
            Write(true);
            if (wordsOut != null)
            {
                var sb = new StringBuilder();
                int s = Volatile.Read(ref started);
                for (int i = 0; i < Math.Min(s, list.Length); i++)
                {
                    int st = Volatile.Read(ref status[i]);
                    string label = st == StatusOk ? "ok" : st == StatusErrored ? "errored" : "unfinished";
                    sb.Append(list[i]).Append('\t');
                    if (st == StatusOk) sb.Append(counts[i]); else sb.Append('-');
                    sb.Append('\t').Append(ms[i]).Append('\t').Append(label).Append('\n');
                }
                File.WriteAllText(wordsOut, sb.ToString(), new UTF8Encoding(false));
            }
            int code = Volatile.Read(ref oom) ? 3 : Volatile.Read(ref crashed) ? 4 : 0;
            Environment.Exit(code);
            return code;
        }
    }
}
