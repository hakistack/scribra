// Scriban 7.6.1 benchmark harness for Scribra.
//
// Reads the workload suite exported by:
//   cargo run -p scribra-benchmarks --release --bin verify -- --export
//
// Verifies that Scriban produces byte-identical output (length + 64-bit FNV-1a)
// for every workload before timing it. Any workload whose output differs or
// fails to run on Scriban is reported as MISMATCH / ERROR and excluded from
// timing.
//
// Usage:
//   cargo run -p scribra-benchmarks --release --bin verify -- --export \
//     | dotnet run --project tools/scriban-bench -c Release -- [filter | --concurrent | --compile | --verify]

using System.Diagnostics;
using System.Globalization;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using Scriban;
using Scriban.Parsing;
using Scriban.Runtime;

namespace ScribanBench;

public static class Program
{
    private const double TargetSeconds = 1.5;

    public static int Main(string[] args)
    {
        CultureInfo.DefaultThreadCurrentCulture = CultureInfo.InvariantCulture;
        CultureInfo.DefaultThreadCurrentUICulture = CultureInfo.InvariantCulture;
        CultureInfo.CurrentCulture = CultureInfo.InvariantCulture;
        CultureInfo.CurrentUICulture = CultureInfo.InvariantCulture;
        Console.InputEncoding = new UTF8Encoding(false);
        Console.OutputEncoding = new UTF8Encoding(false);

        string? inputPath = null;
        string? filter = null;
        var mode = "warm";
        for (var i = 0; i < args.Length; i++)
        {
            switch (args[i])
            {
                case "--input" when i + 1 < args.Length:
                    inputPath = args[++i];
                    break;
                case "--concurrent":
                    mode = "concurrent";
                    break;
                case "--compile":
                    mode = "compile";
                    break;
                case "--verify":
                    mode = "verify";
                    break;
                default:
                    filter = args[i];
                    break;
            }
        }

        var jsonText = inputPath is not null ? File.ReadAllText(inputPath) : Console.In.ReadToEnd();
        var root = JsonNode.Parse(jsonText)?.AsObject()
            ?? throw new InvalidOperationException("Expected JSON suite on stdin or --input");

        var includes = new Dictionary<string, string>(StringComparer.Ordinal);
        if (root["includes"] is JsonArray incArray)
        {
            foreach (var entry in incArray)
            {
                if (entry is JsonArray pair && pair.Count == 2)
                {
                    var name = pair[0]?.GetValue<string>() ?? "";
                    var src = pair[1]?.GetValue<string>() ?? "";
                    includes[name] = src;
                }
            }
        }

        var loader = new MemoryLoader(includes);
        var hostGlobals = new ScriptObject();
        hostGlobals.Import("double", new Func<long, long>(x => x * 2));

        var workloads = new List<Workload>();
        if (root["workloads"] is JsonArray wArray)
        {
            foreach (var item in wArray)
            {
                if (item is not JsonObject obj) continue;
                var id = obj["id"]?.GetValue<string>() ?? "";
                if (filter is not null && !id.Contains(filter, StringComparison.Ordinal)) continue;
                var source = obj["source"]?.GetValue<string>() ?? "";
                var expectedLen = obj["expected_len"]?.GetValue<int>() ?? 0;
                var expectedHash = obj["expected_fnv1a"]?.GetValue<string>() ?? "";
                var model = FromJson(obj["model"]) as ScriptObject;
                workloads.Add(new Workload(id, source, model, expectedLen, expectedHash));
            }
        }

        var scribanVer = typeof(Template).Assembly.GetName().Version?.ToString() ?? "unknown";
        Console.Error.WriteLine(
            $"Scriban {scribanVer} | {RuntimeInformation.FrameworkDescription} | {RuntimeInformation.OSDescription} | {Environment.ProcessorCount} CPUs");

        switch (mode)
        {
            case "verify":
                RunVerify(workloads, loader, hostGlobals);
                break;
            case "compile":
                RunCompile(workloads);
                break;
            case "concurrent":
                RunConcurrent(workloads, loader, hostGlobals);
                break;
            default:
                RunWarm(workloads, loader, hostGlobals);
                break;
        }
        return 0;
    }

    private static string RenderOnce(Template template, ScriptObject? model, ITemplateLoader loader, ScriptObject hostGlobals)
    {
        var context = new TemplateContext
        {
            NewLine = "\n",
            LoopLimit = 0,
            TemplateLoader = loader,
        };
        context.PushGlobal(hostGlobals);
        var root = new ScriptObject();
        if (model is not null)
        {
            foreach (var pair in model)
            {
                root.SetValue(pair.Key, pair.Value, false);
            }
        }
        context.PushGlobal(root);
        return template.Render(context);
    }

    private static (Template? Template, string? Output, string? Status) CompileAndVerify(
        Workload w, ITemplateLoader loader, ScriptObject hostGlobals)
    {
        try
        {
            var template = Template.Parse(w.Source);
            if (template.HasErrors)
            {
                return (null, null, "PARSE_ERROR: " + string.Join("; ", template.Messages));
            }
            var first = RenderOnce(template, w.Model, loader, hostGlobals);
            var second = RenderOnce(template, w.Model, loader, hostGlobals);
            if (first != second)
            {
                return (null, null, "NONDETERMINISTIC");
            }
            var hash = Fnv1a(first).ToString("x16", CultureInfo.InvariantCulture);
            var utf8Len = Encoding.UTF8.GetByteCount(first);
            if (utf8Len != w.ExpectedLen || !string.Equals(hash, w.ExpectedHash, StringComparison.Ordinal))
            {
                return (null, first, $"MISMATCH (got len={utf8Len} hash={hash}, expected len={w.ExpectedLen} hash={w.ExpectedHash})");
            }
            return (template, first, null);
        }
        catch (Exception ex)
        {
            return (null, null, "ERROR: " + ex.Message.Replace('\n', ' '));
        }
    }

    private static void RunVerify(List<Workload> workloads, ITemplateLoader loader, ScriptObject hostGlobals)
    {
        var ok = 0;
        var failed = 0;
        foreach (var w in workloads)
        {
            var (_, _, status) = CompileAndVerify(w, loader, hostGlobals);
            if (status is null)
            {
                ok++;
                Console.WriteLine($"{w.Id,-34} {w.ExpectedLen,10} {w.ExpectedHash}  OK");
            }
            else
            {
                failed++;
                Console.WriteLine($"{w.Id,-34} {status}");
            }
        }
        Console.Error.WriteLine($"Verified: {ok} matching, {failed} mismatched/failed");
    }

    private static void RunWarm(List<Workload> workloads, ITemplateLoader loader, ScriptObject hostGlobals)
    {
        Console.WriteLine(
            $"{"workload",-34} {"samples",8} {"mean",11} {"p50",11} {"p95",11} {"p99",11} {"max",11} {"bytes/render",13}");
        var freq = (double)Stopwatch.Frequency;
        foreach (var w in workloads)
        {
            var (template, _, status) = CompileAndVerify(w, loader, hostGlobals);
            if (template is null || status is not null)
            {
                Console.WriteLine($"{w.Id,-34} SKIPPED ({status})");
                continue;
            }

            // Warmup JIT and tier-1 optimizations
            var warmStart = Stopwatch.GetTimestamp();
            var warmCount = 0;
            while (Stopwatch.GetElapsedTime(warmStart).TotalMilliseconds < 350 || warmCount < 10)
            {
                _ = RenderOnce(template, w.Model, loader, hostGlobals);
                warmCount++;
            }
            var estSec = Stopwatch.GetElapsedTime(warmStart).TotalSeconds / warmCount;
            var n = (int)Math.Clamp(TargetSeconds / Math.Max(estSec, 1e-9), 50, 100_000);

            // Measure allocation bytes over a small clean burst
            var allocIters = Math.Clamp(n / 10, 5, 100);
            var allocBefore = GC.GetAllocatedBytesForCurrentThread();
            for (var i = 0; i < allocIters; i++)
            {
                _ = RenderOnce(template, w.Model, loader, hostGlobals);
            }
            var allocAfter = GC.GetAllocatedBytesForCurrentThread();
            var bytesPerRender = (allocAfter - allocBefore) / allocIters;

            var samples = new long[n];
            long totalTicks = 0;
            for (var i = 0; i < n; i++)
            {
                var t0 = Stopwatch.GetTimestamp();
                var res = RenderOnce(template, w.Model, loader, hostGlobals);
                var dt = Stopwatch.GetTimestamp() - t0;
                if (res.Length < 0) Console.Write(res); // prevent DCE
                samples[i] = dt;
                totalTicks += dt;
            }
            Array.Sort(samples);
            var meanNs = (totalTicks / (double)n) * (1_000_000_000.0 / freq);
            var p50Ns = Percentile(samples, 0.50) * (1_000_000_000.0 / freq);
            var p95Ns = Percentile(samples, 0.95) * (1_000_000_000.0 / freq);
            var p99Ns = Percentile(samples, 0.99) * (1_000_000_000.0 / freq);
            var maxNs = samples[^1] * (1_000_000_000.0 / freq);
            Console.WriteLine(
                $"{w.Id,-34} {n,8} {FmtNs(meanNs),11} {FmtNs(p50Ns),11} {FmtNs(p95Ns),11} {FmtNs(p99Ns),11} {FmtNs(maxNs),11} {bytesPerRender,13}");
        }
    }

    private static void RunCompile(List<Workload> workloads)
    {
        Console.WriteLine($"{"compile",-34} {"samples",8} {"mean",11} {"p50",11} {"p95",11} {"p99",11}");
        var freq = (double)Stopwatch.Frequency;
        foreach (var w in workloads)
        {
            if (!w.Id.StartsWith("real/", StringComparison.Ordinal)) continue;
            var warmStart = Stopwatch.GetTimestamp();
            var warmCount = 0;
            while (Stopwatch.GetElapsedTime(warmStart).TotalMilliseconds < 300 || warmCount < 10)
            {
                _ = Template.Parse(w.Source);
                warmCount++;
            }
            var estSec = Stopwatch.GetElapsedTime(warmStart).TotalSeconds / warmCount;
            var n = (int)Math.Clamp(TargetSeconds / Math.Max(estSec, 1e-9), 50, 50_000);
            var samples = new long[n];
            long totalTicks = 0;
            for (var i = 0; i < n; i++)
            {
                var t0 = Stopwatch.GetTimestamp();
                var t = Template.Parse(w.Source);
                var dt = Stopwatch.GetTimestamp() - t0;
                if (t.HasErrors) throw new InvalidOperationException();
                samples[i] = dt;
                totalTicks += dt;
            }
            Array.Sort(samples);
            var meanNs = (totalTicks / (double)n) * (1_000_000_000.0 / freq);
            var p50Ns = Percentile(samples, 0.50) * (1_000_000_000.0 / freq);
            var p95Ns = Percentile(samples, 0.95) * (1_000_000_000.0 / freq);
            var p99Ns = Percentile(samples, 0.99) * (1_000_000_000.0 / freq);
            Console.WriteLine(
                $"{w.Id,-34} {n,8} {FmtNs(meanNs),11} {FmtNs(p50Ns),11} {FmtNs(p95Ns),11} {FmtNs(p99Ns),11}");
        }
    }

    private static void RunConcurrent(List<Workload> workloads, ITemplateLoader loader, ScriptObject hostGlobals)
    {
        Console.WriteLine(
            $"{"concurrent",-26} {"threads",7} {"renders/s",13} {"scaling",9} {"p50",11} {"p95",11} {"p99",11}");
        var ids = new[] { "real/typical_page_10", "real/typical_page_100", "real/email", "control/for_10k_output" };
        var freq = (double)Stopwatch.Frequency;
        foreach (var id in ids)
        {
            var w = workloads.FirstOrDefault(x => x.Id == id);
            if (w is null) continue;
            var (template, _, status) = CompileAndVerify(w, loader, hostGlobals);
            if (template is null || status is not null)
            {
                Console.WriteLine($"{id,-26} SKIPPED ({status})");
                continue;
            }
            // Warmup JIT (Tier-1) before concurrent test
            var warmStart = Stopwatch.GetTimestamp();
            var warmCount = 0;
            while (Stopwatch.GetElapsedTime(warmStart).TotalMilliseconds < 400 || warmCount < 50)
            {
                _ = RenderOnce(template, w.Model, loader, hostGlobals);
                warmCount++;
            }

            var single = 0.0;
            foreach (var threads in new[] { 1, 2, 4, 8 })
            {
                using var barrier = new Barrier(threads);
                var perThread = new List<long>[threads];
                var threadObjs = new Thread[threads];
                for (var t = 0; t < threads; t++)
                {
                    var idx = t;
                    perThread[idx] = new List<long>(4096);
                    threadObjs[idx] = new Thread(() =>
                    {
                        CultureInfo.CurrentCulture = CultureInfo.InvariantCulture;
                        CultureInfo.CurrentUICulture = CultureInfo.InvariantCulture;
                        var list = perThread[idx];
                        barrier.SignalAndWait();
                        var start = Stopwatch.GetTimestamp();
                        while (Stopwatch.GetElapsedTime(start).TotalSeconds < TargetSeconds)
                        {
                            var t0 = Stopwatch.GetTimestamp();
                            var res = RenderOnce(template, w.Model, loader, hostGlobals);
                            var dt = Stopwatch.GetTimestamp() - t0;
                            if (res.Length < 0) Console.Write(res);
                            list.Add(dt);
                        }
                    });
                    threadObjs[idx].Start();
                }
                foreach (var th in threadObjs) th.Join();

                var all = perThread.SelectMany(x => x).ToArray();
                Array.Sort(all);
                var rate = all.Length / TargetSeconds;
                if (threads == 1) single = rate;
                var shortName = id.Replace("real/", "", StringComparison.Ordinal).Replace("control/", "", StringComparison.Ordinal);
                var p50Ns = Percentile(all, 0.50) * (1_000_000_000.0 / freq);
                var p95Ns = Percentile(all, 0.95) * (1_000_000_000.0 / freq);
                var p99Ns = Percentile(all, 0.99) * (1_000_000_000.0 / freq);
                Console.WriteLine(
                    $"{shortName,-26} {threads,7} {rate,13:0} {rate / single,8:0.00}x {FmtNs(p50Ns),11} {FmtNs(p95Ns),11} {FmtNs(p99Ns),11}");
            }
        }
    }

    private static long Percentile(long[] sorted, double q)
    {
        if (sorted.Length == 0) return 0;
        var rank = (int)Math.Clamp(Math.Ceiling(q * sorted.Length), 1, sorted.Length);
        return sorted[rank - 1];
    }

    private static string FmtNs(double ns) => ns switch
    {
        < 1_000.0 => $"{ns:0} ns",
        < 1_000_000.0 => $"{ns / 1_000.0:0.00} µs",
        < 1_000_000_000.0 => $"{ns / 1_000_000.0:0.00} ms",
        _ => $"{ns / 1_000_000_000.0:0.00} s",
    };

    private static ulong Fnv1a(string text)
    {
        var bytes = Encoding.UTF8.GetBytes(text);
        var h = 0xcbf2_9ce4_8422_2325UL;
        foreach (var b in bytes)
        {
            h ^= b;
            h *= 0x0100_0000_01b3UL;
        }
        return h;
    }

    private static object? FromJson(JsonNode? node)
    {
        switch (node)
        {
            case null:
                return null;
            case JsonObject obj:
                var so = new ScriptObject();
                foreach (var pair in obj) so.SetValue(pair.Key, FromJson(pair.Value), false);
                return so;
            case JsonArray arr:
                var sa = new ScriptArray();
                foreach (var item in arr) sa.Add(FromJson(item));
                return sa;
            case JsonValue val:
                var el = val.GetValue<JsonElement>();
                return el.ValueKind switch
                {
                    JsonValueKind.String => el.GetString(),
                    JsonValueKind.True => true,
                    JsonValueKind.False => false,
                    JsonValueKind.Null => null,
                    JsonValueKind.Number => ParseNumber(el),
                    _ => null,
                };
            default:
                return null;
        }
    }

    private static object ParseNumber(JsonElement el)
    {
        var raw = el.GetRawText();
        if (raw.IndexOfAny(['.', 'e', 'E']) >= 0)
        {
            return el.GetDouble();
        }
        if (el.TryGetInt32(out var i)) return i;
        if (el.TryGetInt64(out var l)) return l;
        return el.GetDouble();
    }

    private sealed record Workload(string Id, string Source, ScriptObject? Model, int ExpectedLen, string ExpectedHash);

    private sealed class MemoryLoader(Dictionary<string, string> templates) : ITemplateLoader
    {
        public string? GetPath(TemplateContext context, SourceSpan callerSpan, string templateName)
            => templateName;

        public string? Load(TemplateContext context, SourceSpan callerSpan, string templatePath)
            => templates.TryGetValue(templatePath, out var src) ? src : null;

        public ValueTask<string?> LoadAsync(TemplateContext context, SourceSpan callerSpan, string templatePath)
            => ValueTask.FromResult(Load(context, callerSpan, templatePath));
    }
}
