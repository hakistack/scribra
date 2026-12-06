// Scriban compatibility oracle for Scribra.
//
// Reads JSON-lines requests on stdin and writes one JSON-lines response per
// request on stdout. It is a development/test-only tool: the Scribra library
// never depends on .NET.
//
// Request:
//   {
//     "id": "case-1",
//     "mode": "template" | "script",
//     "source": "Hello {{ name }}",
//     "model": { ... }            // optional JSON object imported as globals
//     "templates": { "a": "..." } // optional include templates (name -> source)
//     "fixture": true             // optional: use the upstream fixture context
//     "strict": false             // optional: StrictVariables
//   }
//
// Response:
//   {
//     "id": "case-1",
//     "ok": true,
//     "output": "...",            // rendered output (template mode)
//     "value": "...",             // ObjectToString of the result (script mode)
//     "type": "...",              // GetTypeName of the result (script mode)
//     "error": "..."              // parse/runtime error text when ok == false
//   }

using System.Globalization;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using Scriban;
using Scriban.Parsing;
using Scriban.Runtime;
using Scriban.Syntax;

namespace ScribanOracle;

public static class Program
{
    public static int Main(string[] args)
    {
        // Deterministic environment: the process culture is invariant (as in
        // the upstream test suite), while ICU stays available so templates can
        // still name cultures explicitly (`math.format 1.5 "N" "fr-FR"`).
        CultureInfo.DefaultThreadCurrentCulture = CultureInfo.InvariantCulture;
        CultureInfo.DefaultThreadCurrentUICulture = CultureInfo.InvariantCulture;
        CultureInfo.CurrentCulture = CultureInfo.InvariantCulture;
        CultureInfo.CurrentUICulture = CultureInfo.InvariantCulture;
        Console.InputEncoding = new UTF8Encoding(false);
        var stdout = new StreamWriter(Console.OpenStandardOutput(), new UTF8Encoding(false)) { AutoFlush = false, NewLine = "\n" };

        string? line;
        while ((line = Console.In.ReadLine()) is not null)
        {
            if (string.IsNullOrWhiteSpace(line)) continue;
            JsonObject response;
            try
            {
                var request = JsonNode.Parse(line)?.AsObject() ?? throw new InvalidOperationException("Invalid request");
                response = Run(request);
            }
            catch (Exception ex)
            {
                string? id = null;
                try { id = JsonNode.Parse(line)?["id"]?.GetValue<string>(); } catch (Exception) { }
                response = new JsonObject { ["id"] = id, ["ok"] = false, ["error"] = "oracle failure: " + ex.Message };
            }
            stdout.WriteLine(response.ToJsonString());
        }
        stdout.Flush();
        return 0;
    }

    private static JsonObject Run(JsonObject request)
    {
        var id = request["id"]?.GetValue<string>() ?? string.Empty;
        var mode = request["mode"]?.GetValue<string>() ?? "template";
        var source = request["source"]?.GetValue<string>() ?? string.Empty;
        var fixture = request["fixture"]?.GetValue<bool>() ?? false;
        var strict = request["strict"]?.GetValue<bool>() ?? false;

        var response = new JsonObject { ["id"] = id };

        var lexerOptions = new LexerOptions
        {
            Mode = mode == "script" ? ScriptMode.ScriptOnly : ScriptMode.Default,
        };
        var parserOptions = new ParserOptions { ExpressionDepthLimit = 250 };

        var template = Template.Parse(source, "text", parserOptions, lexerOptions);
        if (template.HasErrors)
        {
            response["ok"] = false;
            response["error"] = string.Join("\n", template.Messages.Select(m => m.ToString()));
            return response;
        }

        var context = new TemplateContext
        {
            NewLine = "\n",
            StrictVariables = strict,
            TemplateLoader = new DictionaryTemplateLoader(request["templates"] as JsonObject),
        };
        context.PushOutput(new TextWriterOutput(new StringWriter { NewLine = "\n" }));

        var globals = new ScriptObject();
        if (fixture)
        {
            globals.Import(FixtureModel());
        }
        if (request["model"] is JsonObject model)
        {
            foreach (var pair in model)
            {
                globals.SetValue(pair.Key, FromJson(pair.Value), false);
            }
        }
        context.PushGlobal(globals);

        try
        {
            if (mode == "script")
            {
                var value = template.Evaluate(context);
                response["ok"] = true;
                response["value"] = context.ObjectToString(value, true);
                response["type"] = value is null ? "null" : context.GetTypeName(value);
                response["output"] = context.Output.ToString();
            }
            else
            {
                response["ok"] = true;
                response["output"] = template.Render(context);
            }
        }
        catch (Exception ex)
        {
            response["ok"] = false;
            response["error"] = Reason(ex);
        }
        return response;
    }

    // The error text a Scriban user sees: the script exception's message
    // (span-prefixed). Inner exceptions are not shown: their .NET stack traces
    // are not part of the observable contract.
    private static string Reason(Exception ex)
        => ex is ScriptRuntimeException ? ex.Message : ex.GetType().FullName + ": " + ex.Message;

    // The default model used by the upstream fixture runner.
    private static ScriptObject FixtureModel()
    {
        static ScriptObject Product(string title, string type) => new() { ["title"] = title, ["type"] = type };
        return new ScriptObject
        {
            ["page"] = new ScriptObject { ["title"] = "This is a title" },
            ["user"] = new ScriptObject { ["name"] = "John" },
            ["product"] = Product("Orange", "fruit"),
            ["products"] = new ScriptArray
            {
                Product("Orange", "fruit"),
                Product("Banana", "fruit"),
                Product("Apple", "fruit"),
                Product("Computer", "electronics"),
                Product("Mobile Phone", "electronics"),
                Product("Table", "furniture"),
                Product("Sofa", "furniture"),
            },
        };
    }

    // JSON numbers become int/long when integral, double otherwise. This mirrors
    // how Scribra maps serde data (i64 / f64) into its value model.
    private static object? FromJson(JsonNode? node)
    {
        switch (node)
        {
            case null:
                return null;
            case JsonObject obj:
                var scriptObject = new ScriptObject();
                foreach (var pair in obj) scriptObject.SetValue(pair.Key, FromJson(pair.Value), false);
                return scriptObject;
            case JsonArray array:
                var scriptArray = new ScriptArray();
                foreach (var item in array) scriptArray.Add(FromJson(item));
                return scriptArray;
            case JsonValue value:
                var element = value.GetValue<JsonElement>();
                switch (element.ValueKind)
                {
                    case JsonValueKind.String: return element.GetString();
                    case JsonValueKind.True: return true;
                    case JsonValueKind.False: return false;
                    case JsonValueKind.Null: return null;
                    case JsonValueKind.Number:
                        if (element.TryGetInt32(out var i)) return i;
                        if (element.TryGetInt64(out var l)) return l;
                        return element.GetDouble();
                }
                return null;
        }
        return null;
    }

    private sealed class DictionaryTemplateLoader(JsonObject? templates) : ITemplateLoader
    {
        public string? GetPath(TemplateContext context, SourceSpan callerSpan, string templateName)
            => templateName == "null" ? null : templateName;

        public string? Load(TemplateContext context, SourceSpan callerSpan, string templatePath)
        {
            if (templates is not null && templates.TryGetPropertyValue(templatePath, out var node))
            {
                return node?.GetValue<string>();
            }
            // Same fallback as the upstream fixture loader: the path is the content.
            return templatePath;
        }

        public ValueTask<string?> LoadAsync(TemplateContext context, SourceSpan callerSpan, string templatePath)
            => ValueTask.FromResult(Load(context, callerSpan, templatePath));
    }
}
