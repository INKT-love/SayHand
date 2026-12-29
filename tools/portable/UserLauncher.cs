using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.Net;
using System.Net.Sockets;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text;
using System.Text.RegularExpressions;
using System.Threading;
using System.Web.Script.Serialization;
using System.Windows.Forms;

// Shared by the Voice/Cloud and explicit Local entries. No settings file is ever written.
internal static class SayHandUserLauncher {
    private const int MaximumFile = 2 * 1024 * 1024;
    private sealed class Failure : Exception { public readonly string Code; public Failure(string code) { Code = code; } }
    private sealed class Options { public bool Local, Verify, SelfTest, TestChild; public string Service; }
    private sealed class LocalService { public string Config, Python, Server, Model, Instance, KeyVariable, Owner, Id; public int Port; }
    private static void Need(bool condition, string code) { if (!condition) throw new Failure(code); }

    [STAThread]
    private static int Main(string[] args) {
        bool quiet = Array.IndexOf(args, "--self-test") >= 0 || Array.IndexOf(args, "--self-test-child") >= 0 || Array.IndexOf(args, "--verify") >= 0;
        try {
            Options options = ParseOptions(Path.GetFileName(Environment.GetCommandLineArgs()[0]), args);
            if (options.TestChild) { Thread.Sleep(30000); return 0; }
            if (options.SelfTest) { SelfTest(); return 0; }
            string folder = Path.GetFullPath(AppDomain.CurrentDomain.BaseDirectory);
            string exe = Path.Combine(folder, "sayhand.exe");
            Need(File.Exists(exe), "application_missing");
            if (!options.Local) {
                // This branch never reads speech/config.json, settings, models or local health.
                if (options.Verify) { Report(false, false); return 0; }
                using (Process app = Process.Start(ApplicationStart(exe, false, null))) { }
                return 0;
            }
            LocalService service = ReadLocalService(folder, exe);
            ReadOnlyToml settings = new ReadOnlyToml(ReadUtf8(Path.Combine(folder, "settings.toml"), MaximumFile));
            service.Id = SelectBackup(settings, service, options.Service);
            if (options.Verify) { Report(true, true); return 0; }
            LaunchLocal(folder, exe, service);
            return 0;
        } catch (Exception error) {
            string code = error is Failure ? ((Failure)error).Code : "launcher_failed";
            // Never print exception messages: they can contain file contents, paths or server replies.
            if (quiet) Console.Error.WriteLine("{\"ok\":false,\"error\":" + Quote(code) + "}");
            else MessageBox.Show(Message(code), "SayHand", MessageBoxButtons.OK, MessageBoxIcon.Information);
            return 1;
        }
    }

    private static Options ParseOptions(string executable, string[] args) {
        var options = new Options { Local = String.Equals(Path.GetFileNameWithoutExtension(executable), "SayHand-Local", StringComparison.OrdinalIgnoreCase) };
        bool mode = false;
        for (int i = 0; i < args.Length; i++) {
            if (args[i] == "--local" || args[i] == "--cloud") {
                Need(!mode, "invalid_arguments"); mode = true; options.Local = args[i] == "--local";
            } else if (args[i] == "--verify") options.Verify = true;
            else if (args[i] == "--self-test") options.SelfTest = true;
            else if (args[i] == "--self-test-child") options.TestChild = true;
            else if (args[i] == "--service") {
                Need(options.Service == null && ++i < args.Length, "invalid_arguments");
                options.Service = args[i];
                Need(IsId(options.Service), "invalid_arguments");
            } else throw new Failure("invalid_arguments");
        }
        Need(!(options.SelfTest || options.TestChild) || args.Length == 1, "invalid_arguments");
        Need(options.Service == null || options.Local, "invalid_arguments");
        return options;
    }

    private static ProcessStartInfo ApplicationStart(string exe, bool local, string service) {
        Need(!local || IsId(service), "invalid_service");
        return new ProcessStartInfo(exe) {
            WorkingDirectory = Path.GetDirectoryName(exe), UseShellExecute = false,
            CreateNoWindow = true, WindowStyle = ProcessWindowStyle.Hidden,
            Arguments = local ? "--local-speech-service " + WindowsArgument(service) : ""
        };
    }

    private static string ReadUtf8(string path, int maximum) {
        Need(new FileInfo(path).Length <= maximum, "configuration_too_large");
        using (var input = File.OpenRead(path))
        using (var reader = new StreamReader(input, new UTF8Encoding(false, true), true)) {
            string text = reader.ReadToEnd(); Need(text.Length <= maximum, "configuration_too_large"); return text;
        }
    }

    private static string StringField(Dictionary<string, object> data, string key) {
        object value; Need(data.TryGetValue(key, out value) && value is string, "local_configuration_invalid");
        return (string)value;
    }

    private static LocalService ReadLocalService(string folder, string exe) {
        string speech = Path.Combine(folder, "speech");
        string path = Path.Combine(speech, "config.json");
        Dictionary<string, object> data;
        try { data = new JavaScriptSerializer().Deserialize<Dictionary<string, object>>(ReadUtf8(path, 64 * 1024)); }
        catch (Failure) { throw; } catch { throw new Failure("local_configuration_invalid"); }
        LocalService service = ParseLocalService(data, folder, exe);
        service.Config = path;
        foreach (string file in new[] { service.Python, service.Server, Path.Combine(speech, "neural", "model", "model.int8.onnx"), Path.Combine(speech, "neural", "model", "tokens.txt") })
            Need(File.Exists(file), "local_runtime_missing");
        return service;
    }

    private static LocalService ParseLocalService(Dictionary<string, object> data, string folder, string exe) {
        Need(data != null, "local_configuration_invalid");
        foreach (string forbidden in new[] { "key", "api_key", "token", "password", "secret" })
            Need(!data.ContainsKey(forbidden), "inline_credentials_rejected");
        object port;
        Need(data.TryGetValue("port", out port) && port is int, "local_configuration_invalid");
        var service = new LocalService {
            Port = (int)port, Model = StringField(data, "model"), Instance = StringField(data, "instance_id"),
            KeyVariable = StringField(data, "key_env"), Owner = StringField(data, "owner_executable"),
            Python = Path.Combine(folder, "speech", "neural", "venv", "Scripts", "pythonw.exe"),
            Server = Path.Combine(folder, "speech", "neural", "server.py")
        };
        Guid instance;
        Need(service.Port > 0 && service.Port <= 65535 && Guid.TryParse(service.Instance, out instance)
            && !String.IsNullOrWhiteSpace(service.Model) && service.Model.Length <= 256
            && Regex.IsMatch(service.KeyVariable, @"\A[A-Za-z_][A-Za-z0-9_]*\z"), "local_configuration_invalid");
        Need(Path.IsPathRooted(service.Owner) && String.Equals(Path.GetFullPath(service.Owner), Path.GetFullPath(exe), StringComparison.OrdinalIgnoreCase), "local_owner_mismatch");
        return service;
    }

    private static bool IsId(string value) { return value != null && Regex.IsMatch(value, @"\A[A-Za-z0-9_]+\z"); }

    private static string SelectBackup(ReadOnlyToml document, LocalService service, string chosen) {
        var candidates = new List<string>();
        foreach (var section in document.Services) {
            string id = section.Key;
            if (chosen != null && id != chosen) continue;
            Dictionary<string, string> fields = section.Value;
            string raw;
            if (!fields.TryGetValue("backup", out raw) || raw != "true") continue;
            string url = document.String(fields, "url", "");
            Uri address;
            if (!Uri.TryCreate(url, UriKind.Absolute, out address) || address.Scheme != "http" || address.Host != "127.0.0.1"
                || address.Port != service.Port || address.UserInfo.Length != 0 || address.Query.Length != 0 || address.Fragment.Length != 0) continue;
            string path = address.AbsolutePath.TrimEnd('/');
            if (path != "" && path != "/v1" && path != "/audio/transcriptions" && path != "/v1/audio/transcriptions") continue;
            if (document.String(fields, "speech_model", "") != service.Model || document.String(fields, "key_env", "") != service.KeyVariable
                || document.String(fields, "speech_protocol", "auto") != "form") continue;
            candidates.Add(id);
        }
        Need(candidates.Count == 1, candidates.Count == 0 ? "local_backup_binding_missing" : "local_backup_binding_ambiguous");
        return candidates[0];
    }

    private static void RequireStopped() {
        foreach (Process process in Process.GetProcessesByName("sayhand")) {
            using (process) { throw new Failure("application_already_running"); }
        }
    }

    private static string LockName(string exe) {
        using (var hash = SHA256.Create()) return "Local\\SayHand-Local-" + BitConverter.ToString(hash.ComputeHash(Encoding.UTF8.GetBytes(Path.GetFullPath(exe).ToLowerInvariant()))).Replace("-", "").Substring(0, 24);
    }

    private static void LaunchLocal(string folder, string exe, LocalService service) {
        bool acquired = false;
        using (var gate = new Mutex(false, LockName(exe))) {
            try {
                try { acquired = gate.WaitOne(0); } catch (AbandonedMutexException) { acquired = true; }
                Need(acquired, "local_launcher_already_running");
                RequireStopped();
                // Never attach to, stop or reuse another listener, even one with a familiar health response.
                var port = new TcpListener(IPAddress.Loopback, service.Port);
                try { port.Start(); } catch (SocketException) { throw new Failure("local_port_occupied"); } finally { port.Stop(); }
                Process server = null;
                using (var job = new OwnedJob()) {
                    try {
                        var start = new ProcessStartInfo(service.Python) {
                            Arguments = WindowsArgument(service.Server) + " --config " + WindowsArgument(service.Config),
                            WorkingDirectory = Path.Combine(folder, "speech"), UseShellExecute = false,
                            CreateNoWindow = true, WindowStyle = ProcessWindowStyle.Hidden
                        };
                        server = Process.Start(start); Need(server != null, "local_start_failed");
                        job.Assign(server);
                        bool ready = false;
                        var waiting = Stopwatch.StartNew();
                        while (waiting.Elapsed < TimeSpan.FromSeconds(40)) {
                            if (server.HasExited) break;
                            if (Ready(service)) { ready = true; break; }
                            Thread.Sleep(250);
                        }
                        Need(ready, "local_health_failed");
                        // Check again after model loading: another version may have opened meanwhile.
                        RequireStopped();
                        using (Process app = Process.Start(ApplicationStart(exe, true, service.Id))) {
                            Need(app != null, "application_start_failed");
                            app.WaitForExit();
                        }
                    } finally {
                        // The job owns only the server started above and its descendants.
                        // Never enumerate Python processes or kill by port/name.
                        job.Stop();
                        if (server != null) {
                            try { if (!server.HasExited) { server.Kill(); server.WaitForExit(5000); } } catch (InvalidOperationException) { } catch (Win32Exception) { }
                            server.Dispose();
                        }
                    }
                }
            } finally { if (acquired) gate.ReleaseMutex(); }
        }
    }

    private static bool Ready(LocalService service) {
        try {
            var request = (HttpWebRequest)WebRequest.Create("http://127.0.0.1:" + service.Port + "/health");
            request.Proxy = null; request.AllowAutoRedirect = false; request.Timeout = 500; request.ReadWriteTimeout = 500;
            using (var deadline = new System.Threading.Timer(delegate { request.Abort(); }, null, 500, Timeout.Infinite)) {
                using (var response = request.GetResponse())
                using (var reader = new StreamReader(response.GetResponseStream())) {
                    char[] body = new char[8193]; int read = 0, count;
                    while (read < body.Length && (count = reader.Read(body, read, body.Length - read)) > 0) read += count;
                    return read < body.Length && HealthMatches(new string(body, 0, read), service);
                }
            }
        } catch { return false; }
    }

    private static bool HealthMatches(string json, LocalService service) {
        try {
            var body = new JavaScriptSerializer().Deserialize<Dictionary<string, object>>(json);
            return body != null && StringField(body, "service") == "sayhand-local-speech"
                && StringField(body, "model") == service.Model && StringField(body, "instance_id") == service.Instance;
        } catch { return false; }
    }

    // Read just the service selection fields. Strings in other tables are never returned or logged.
    private sealed class ReadOnlyToml {
        public readonly Dictionary<string, Dictionary<string, string>> Services = new Dictionary<string, Dictionary<string, string>>(StringComparer.Ordinal);
        public ReadOnlyToml(string source) {
            int quoted = 0, depth = 0;
            Dictionary<string, string> current = null;
            foreach (string line in Regex.Split(source, "\\r\\n|\\r|\\n")) {
                bool top = quoted == 0 && depth == 0;
                int comment = Scan(line, ref quoted, ref depth);
                if (!top) continue;
                string code = line.Substring(0, comment).Trim();
                if (code.StartsWith("[")) {
                    current = null;
                    Need(code.EndsWith("]") && !code.StartsWith("[["), "settings_unsupported");
                    List<string> parts = Parts(code.Substring(1, code.Length - 2));
                    if (parts.Count == 2 && parts[0] == "service") {
                        Need(IsId(parts[1]) && !Services.ContainsKey(parts[1]), "settings_unsupported");
                        current = new Dictionary<string, string>(StringComparer.Ordinal); Services.Add(parts[1], current);
                    }
                    continue;
                }
                if (current == null) continue;
                Match field = Regex.Match(code, @"\A\s*(?<key>[A-Za-z0-9_-]+|""(?:\\.|[^""\\])*""|'[^']*')\s*=\s*(?<value>.*?)\s*\z");
                if (!field.Success) continue;
                string key = Unquote(field.Groups["key"].Value);
                if (key != "url" && key != "speech_model" && key != "key_env" && key != "backup" && key != "speech_protocol") continue;
                Need(!current.ContainsKey(key), "settings_unsupported");
                current.Add(key, field.Groups["value"].Value);
            }
            Need(quoted == 0 && depth == 0, "settings_unsupported");
        }
        public string String(Dictionary<string, string> fields, string key, string fallback) {
            string value; if (!fields.TryGetValue(key, out value)) return fallback;
            Need(value.Length >= 2 && (value[0] == '"' && value[value.Length - 1] == '"' || value[0] == '\'' && value[value.Length - 1] == '\''), "settings_unsupported");
            return Unquote(value);
        }
        private static List<string> Parts(string header) {
            var result = new List<string>(); int at = 0;
            while (at < header.Length) {
                Match part = Regex.Match(header.Substring(at), @"\A\s*(?<part>[A-Za-z0-9_-]+|""(?:\\.|[^""\\])*""|'[^']*')\s*(?<dot>\.|$)");
                Need(part.Success && part.Length > 0, "settings_unsupported");
                result.Add(Unquote(part.Groups["part"].Value)); at += part.Length;
                if (!part.Groups["dot"].Value.Equals(".")) break;
                Need(at < header.Length, "settings_unsupported");
            }
            Need(at == header.Length, "settings_unsupported"); return result;
        }
        private static int Scan(string line, ref int quoted, ref int depth) {
            for (int i = 0; i < line.Length; i++) {
                char c = line[i];
                if (quoted == 1) { if (c == '\\') i++; else if (c == '"') quoted = 0; }
                else if (quoted == 2) { if (c == '\'') quoted = 0; }
                else if (quoted == 3 || quoted == 4) {
                    char end = quoted == 3 ? '"' : '\'';
                    if (quoted == 3 && c == '\\') i++;
                    else if (c == end && i + 2 < line.Length && line[i + 1] == c && line[i + 2] == c) { quoted = 0; i += 2; }
                } else if (c == '#') return i;
                else if (c == '"' || c == '\'') {
                    bool triple = i + 2 < line.Length && line[i + 1] == c && line[i + 2] == c;
                    quoted = c == '"' ? (triple ? 3 : 1) : (triple ? 4 : 2); if (triple) i += 2;
                } else if (c == '[' || c == '{') depth++;
                else if (c == ']' || c == '}') { depth--; Need(depth >= 0, "settings_unsupported"); }
            }
            Need(quoted != 1 && quoted != 2, "settings_unsupported"); return line.Length;
        }
    }

    private static string Quote(string value) { return new JavaScriptSerializer().Serialize(value); }
    private static string Unquote(string value) {
        if (value.Length >= 2 && value[0] == '\'') return value.Substring(1, value.Length - 2);
        if (value.Length >= 2 && value[0] == '"') {
            try { return new JavaScriptSerializer().Deserialize<string>(value); } catch { throw new Failure("settings_unsupported"); }
        }
        return value;
    }
    private static string WindowsArgument(string value) {
        var quoted = new StringBuilder("\""); int slashes = 0;
        foreach (char c in value) {
            if (c == '\\') { slashes++; continue; }
            if (c == '"') { quoted.Append('\\', slashes * 2 + 1).Append(c); slashes = 0; continue; }
            quoted.Append('\\', slashes).Append(c); slashes = 0;
        }
        return quoted.Append('\\', slashes * 2).Append('"').ToString();
    }

    private sealed class OwnedJob : IDisposable {
        private IntPtr handle;
        public OwnedJob() {
            handle = CreateJobObject(IntPtr.Zero, null); Need(handle != IntPtr.Zero, "supervision_unavailable");
            var limits = new ExtendedLimits(); limits.BasicLimitInformation.LimitFlags = 0x2000; // KILL_ON_JOB_CLOSE
            int size = Marshal.SizeOf(typeof(ExtendedLimits)); IntPtr memory = Marshal.AllocHGlobal(size);
            try {
                Marshal.StructureToPtr(limits, memory, false);
                if (!SetInformationJobObject(handle, 9, memory, (uint)size)) { Stop(); throw new Failure("supervision_unavailable"); }
            } finally { Marshal.FreeHGlobal(memory); }
        }
        public void Assign(Process process) { Need(AssignProcessToJobObject(handle, process.Handle), "supervision_unavailable"); }
        public void Stop() { if (handle != IntPtr.Zero) { CloseHandle(handle); handle = IntPtr.Zero; } }
        public void Dispose() { Stop(); }
    }
    [StructLayout(LayoutKind.Sequential)] private struct BasicLimits { public long PerProcessUserTimeLimit, PerJobUserTimeLimit; public uint LimitFlags; public UIntPtr MinimumWorkingSetSize, MaximumWorkingSetSize; public uint ActiveProcessLimit; public UIntPtr Affinity; public uint PriorityClass, SchedulingClass; }
    [StructLayout(LayoutKind.Sequential)] private struct IoCounters { public ulong ReadOperationCount, WriteOperationCount, OtherOperationCount, ReadTransferCount, WriteTransferCount, OtherTransferCount; }
    [StructLayout(LayoutKind.Sequential)] private struct ExtendedLimits { public BasicLimits BasicLimitInformation; public IoCounters IoInfo; public UIntPtr ProcessMemoryLimit, JobMemoryLimit, PeakProcessMemoryUsed, PeakJobMemoryUsed; }
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)] private static extern IntPtr CreateJobObject(IntPtr attributes, string name);
    [DllImport("kernel32.dll", SetLastError = true)] private static extern bool SetInformationJobObject(IntPtr job, int information, IntPtr data, uint length);
    [DllImport("kernel32.dll", SetLastError = true)] private static extern bool AssignProcessToJobObject(IntPtr job, IntPtr process);
    [DllImport("kernel32.dll", SetLastError = true)] private static extern bool CloseHandle(IntPtr handle);

    private static void Report(bool local, bool localFilesChecked) { Console.WriteLine("{\"ok\":true,\"mode\":\"" + (local ? "local" : "cloud") + "\",\"local_files_checked\":" + (localFilesChecked ? "true" : "false") + ",\"service_started\":false,\"settings_modified\":false}"); }
    private static string Message(string code) {
        if (code == "application_already_running") return "已有 SayHand 在运行。请先从托盘退出，再显式启动本地备用语音；未停止任何现有程序。";
        if (code == "local_port_occupied") return "本地备用语音端口已被占用。未接管或停止现有服务，请核对本包独立端口。";
        if (code == "local_backup_binding_missing" || code == "local_backup_binding_ambiguous") return "未找到唯一匹配的本地备用 service。请核对 backup、form 协议、模型、端口与 key_env 引用；主设置未改动。";
        if (code == "local_owner_mismatch") return "本地运行时绑定了其它 SayHand 路径，未启动模型。请先调整本包 owner_executable。";
        if (code == "local_health_failed") return "本地备用语音未在限定时间内就绪，已结束本次启动的进程；未切换云端服务或改动设置。";
        return "启动未完成（" + code + "）。未修改用户设置或凭据，请核对包内运行文件与启动参数。";
    }

    private static int checks;
    private static void Assert(bool condition) { Need(condition, "self_test_failed"); checks++; }
    private static bool Rejects(Action action) { try { action(); return false; } catch (Failure) { return true; } }
    private static void SelfTest() {
        string root = Path.GetFullPath(Path.Combine(Path.GetTempPath(), "sayhand-launcher-synthetic"));
        string exe = Path.Combine(root, "sayhand.exe");
        var config = new Dictionary<string, object> { { "port", 18770 }, { "model", "synthetic-asr" }, { "instance_id", "63db444f-54e3-49fd-bec4-651f06b396fe" }, { "key_env", "SYNTHETIC_ASR_KEY" }, { "owner_executable", exe } };
        var service = ParseLocalService(config, root, exe);
        string source = "[hear]\nalways = false\nby = 'deepseek'\n[transcribe.custom]\nservice = 'other'\n[\"service\".\"speech_backup\"] # retained\nurl = 'http://127.0.0.1:18770/v1'\nspeech_model = 'synthetic-asr'\nkey_env = 'SYNTHETIC_ASR_KEY'\nspeech_protocol = 'form'\nbackup = true\n";
        Assert(!ParseOptions("SayHand-Voice.exe", new string[0]).Local);
        Assert(!ParseOptions("SayHand-Cloud.exe", new string[0]).Local);
        Assert(ParseOptions("SayHand-Local.exe", new string[0]).Local);
        Assert(ParseOptions("SayHand-Voice.exe", new[] { "--local" }).Local);
        Assert(Rejects(delegate { ParseOptions("x.exe", new[] { "--local", "--cloud" }); }));
        Assert(Rejects(delegate { ParseOptions("x.exe", new[] { "--service", "bad;arg" }); }));
        Assert(ApplicationStart(exe, false, null).Arguments == "");
        Assert(ApplicationStart(exe, true, "speech_backup").Arguments == "--local-speech-service \"speech_backup\"");
        Assert(SelectBackup(new ReadOnlyToml(source), service, null) == "speech_backup");
        Assert(SelectBackup(new ReadOnlyToml(source), service, "speech_backup") == "speech_backup");
        Assert(Rejects(delegate { SelectBackup(new ReadOnlyToml(source.Replace("backup = true", "backup = false")), service, null); }));
        Assert(Rejects(delegate { SelectBackup(new ReadOnlyToml(source.Replace("127.0.0.1", "remote.example")), service, null); }));
        Assert(Rejects(delegate { SelectBackup(new ReadOnlyToml(source.Replace(":18770/", ":18771/")), service, null); }));
        Assert(Rejects(delegate { SelectBackup(new ReadOnlyToml(source.Replace("'form'", "'auto'")), service, null); }));
        Assert(Rejects(delegate { SelectBackup(new ReadOnlyToml(source.Replace("synthetic-asr", "different-asr")), service, null); }));
        Assert(Rejects(delegate { SelectBackup(new ReadOnlyToml(source.Replace("SYNTHETIC_ASR_KEY", "OTHER_REFERENCE")), service, null); }));
        Assert(Rejects(delegate { SelectBackup(new ReadOnlyToml(source + "[service.second]\nurl='http://127.0.0.1:18770/v1'\nspeech_model='synthetic-asr'\nkey_env='SYNTHETIC_ASR_KEY'\nspeech_protocol='form'\nbackup=true\n"), service, null); }));
        Assert(Rejects(delegate { new ReadOnlyToml(source + "backup=false\n"); }));
        string fakeSection = "[notes]\ntext = \"\"\"\n[service.fake]\nbackup=true\n\"\"\"\n" + source;
        Assert(new ReadOnlyToml(fakeSection).Services.Count == 1);
        var altered = new Dictionary<string, object>(config); altered["owner_executable"] = Path.Combine(root, "another.exe");
        Assert(Rejects(delegate { ParseLocalService(altered, root, exe); }));
        string health = "{\"service\":\"sayhand-local-speech\",\"model\":\"synthetic-asr\",\"instance_id\":\"63db444f-54e3-49fd-bec4-651f06b396fe\"}";
        Assert(HealthMatches(health, service));
        Assert(!HealthMatches(health.Replace("63db444f", "73db444f"), service));
        Assert(!HealthMatches(health.Replace("synthetic-asr", "different-asr"), service));
        Assert(!HealthMatches("{\"ok\":true}", service));
        Assert(WindowsArgument("C:\\Space Folder\\") == "\"C:\\Space Folder\\\\\"");
        Assert(source.Contains("by = 'deepseek'") && source.Contains("service = 'other'"));
        // Empty job only: validates Windows supervision support without starting any process.
        using (var job = new OwnedJob()) { Assert(true); }
        OwnershipSelfTest();
        Console.WriteLine("{\"ok\":true,\"self_tests\":" + checks.ToString(System.Globalization.CultureInfo.InvariantCulture) + ",\"isolated_test_children_started\":2,\"model_processes_started\":false,\"network_used\":false,\"settings_modified\":false}");
    }
    private static void OwnershipSelfTest() {
        string executable = Path.GetFullPath(Environment.GetCommandLineArgs()[0]);
        var start = new ProcessStartInfo(executable) { Arguments = "--self-test-child", UseShellExecute = false, CreateNoWindow = true, WindowStyle = ProcessWindowStyle.Hidden };
        Process owned = null, separate = null;
        try {
            owned = Process.Start(start); separate = Process.Start(start);
            Need(owned != null && separate != null, "self_test_failed");
            using (var job = new OwnedJob()) { job.Assign(owned); }
            Assert(owned.WaitForExit(5000));
            Assert(!separate.HasExited); // The unrelated child was never assigned and must remain alive.
        } finally {
            foreach (Process child in new[] { owned, separate }) {
                if (child == null) continue;
                try { if (!child.HasExited) { child.Kill(); child.WaitForExit(5000); } } finally { child.Dispose(); }
            }
        }
    }
}
