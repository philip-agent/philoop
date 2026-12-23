[CmdletBinding()]
param([Parameter(Mandatory, Position = 0)][string] $Line, [string] $Bash, [string] $Watch)
$ErrorActionPreference = 'Stop'
$Source = @'
using System;
using System.Collections.Concurrent;
using System.Collections.Generic;
using System.ComponentModel;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;
using Microsoft.Win32.SafeHandles;

public sealed class PhiloopRunType {
    [StructLayout(LayoutKind.Sequential)]
    struct BasicLimits {
        public long PerProcessUserTimeLimit, PerJobUserTimeLimit;
        public uint LimitFlags;
        public UIntPtr MinimumWorkingSetSize, MaximumWorkingSetSize;
        public uint ActiveProcessLimit;
        public UIntPtr Affinity;
        public uint PriorityClass, SchedulingClass;
    }
    [StructLayout(LayoutKind.Sequential)]
    struct ExtendedLimits {
        public BasicLimits Basic;
        public ulong ReadOperations, WriteOperations, OtherOperations, ReadBytes, WriteBytes, OtherBytes;
        public UIntPtr ProcessMemoryLimit, JobMemoryLimit, PeakProcessMemoryUsed, PeakJobMemoryUsed;
    }
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    struct StartupInfo {
        public int cb;
        public string lpReserved, lpDesktop, lpTitle;
        public int dwX, dwY, dwXSize, dwYSize, dwXCountChars, dwYCountChars, dwFillAttribute, dwFlags;
        public short wShowWindow, cbReserved2;
        public IntPtr lpReserved2, hStdInput, hStdOutput, hStdError;
    }
    [StructLayout(LayoutKind.Sequential)]
    struct StartupInfoEx { public StartupInfo Info; public IntPtr AttributeList; }
    [StructLayout(LayoutKind.Sequential)]
    struct ProcessInfo { public IntPtr hProcess, hThread; public int dwProcessId, dwThreadId; }
    [StructLayout(LayoutKind.Sequential)]
    struct BasicProcessInfo {
        public IntPtr ExitStatus, PebBaseAddress, AffinityMask, BasePriority, UniqueProcessId, InheritedFromUniqueProcessId;
    }
    [StructLayout(LayoutKind.Sequential)]
    struct SecurityAttributes { public int nLength; public IntPtr lpSecurityDescriptor; public bool bInheritHandle; }

    [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    static extern IntPtr CreateJobObject(IntPtr attributes, string name);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool SetInformationJobObject(IntPtr job, int infoClass, ref ExtendedLimits info, int length);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool AssignProcessToJobObject(IntPtr job, IntPtr process);
    [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    static extern bool CreateProcess(string application, StringBuilder commandLine, IntPtr processAttributes,
        IntPtr threadAttributes, bool inheritHandles, uint flags, IntPtr environment, string directory,
        ref StartupInfoEx startup, out ProcessInfo info);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool InitializeProcThreadAttributeList(IntPtr list, int count, int flags, ref IntPtr size);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool UpdateProcThreadAttribute(IntPtr list, uint flags, IntPtr attribute, IntPtr value, IntPtr size,
        IntPtr previous, IntPtr returned);
    [DllImport("kernel32.dll")]
    static extern void DeleteProcThreadAttributeList(IntPtr list);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool CreatePipe(out IntPtr read, out IntPtr write, ref SecurityAttributes attributes, int size);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern uint ResumeThread(IntPtr thread);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool TerminateProcess(IntPtr process, uint exitCode);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern uint WaitForMultipleObjects(uint count, IntPtr[] handles, bool waitAll, uint milliseconds);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern uint WaitForSingleObject(IntPtr handle, uint milliseconds);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool GetExitCodeProcess(IntPtr process, out uint exitCode);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern IntPtr GetStdHandle(int which);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool SetHandleInformation(IntPtr handle, uint mask, uint flags);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern IntPtr OpenProcess(uint access, bool inherit, int id);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool GetProcessTimes(IntPtr process, out long creation, out long exit, out long kernel, out long user);
    [DllImport("kernel32.dll")]
    static extern IntPtr GetCurrentProcess();
    [DllImport("kernel32.dll")]
    static extern bool CloseHandle(IntPtr handle);
    [DllImport("ntdll.dll")]
    static extern int NtQueryInformationProcess(IntPtr process, int infoClass, ref BasicProcessInfo info, int length, out int returned);
    [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    static extern bool QueryFullProcessImageName(IntPtr process, int flags, StringBuilder name, ref int length);
    [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    static extern bool SetEnvironmentVariable(string name, string value);

    const uint KillOnJobClose = 0x2000, LimitPriorityClass = 0x20, BelowNormal = 0x4000;
    const uint Suspended = 0x4, ExtendedStartupInfo = 0x80000, UseStdHandles = 0x100, Synchronize = 0x100000, QueryLimited = 0x1000;
    // PROC_THREAD_ATTRIBUTE_JOB_LIST, which Windows 10 and later know.
    static readonly IntPtr JobList = new IntPtr(0x2000D);

    IntPtr job;
    int exitCode = 1;
    bool finished;
    Thread reader;
    readonly ManualResetEvent done = new ManualResetEvent(false);
    public BlockingCollection<string> Lines;

    static Exception Failure(string what) { return new Win32Exception(Marshal.GetLastWin32Error(), what); }

    static long Created(IntPtr process) {
        long creation, exit, kernel, user;
        return GetProcessTimes(process, out creation, out exit, out kernel, out user) ? creation : long.MaxValue;
    }

    static bool Young(IntPtr process) { return DateTime.UtcNow.ToFileTimeUtc() - Created(process) < 30L * 10000000; }

    static readonly string[] Wrappers = { "bash.exe", "sh.exe", "cmd.exe", "powershell.exe", "pwsh.exe", "env.exe", "timeout.exe", "nice.exe" };
    // Windows's own shells, whose parent is the process that started them.
    // Git Bash's programs can have a helper that has already exited instead.
    static readonly string[] Shells = { "cmd.exe", "powershell.exe", "pwsh.exe" };
    const int AccessDenied = 5;
    const string Gone = "The shell that started this run has already exited.";

    // A handle to the process with this ID if it is still running and was
    // started before the younger one, zero if it has exited, and -1 if it
    // runs but can't be watched. A later process only reuses the ID.
    static IntPtr Live(int id, IntPtr younger) {
        IntPtr process = OpenProcess(Synchronize | QueryLimited, false, id);
        if (process == IntPtr.Zero) return Marshal.GetLastWin32Error() == AccessDenied ? new IntPtr(-1) : IntPtr.Zero;
        if (Created(process) > Created(younger) || WaitForSingleObject(process, 0) == 0) {
            CloseHandle(process);
            return IntPtr.Zero;
        }
        return process;
    }

    static Exception Refuse(List<IntPtr> callers) {
        foreach (IntPtr caller in callers) CloseHandle(caller);
        return new InvalidOperationException(Gone);
    }

    static List<IntPtr> Callers(int[] watch, bool bash) {
        var callers = new List<IntPtr>();
        var ids = new HashSet<int>();
        bool watched = Array.Exists(watch, id => id > 0);
        bool young = Young(GetCurrentProcess());
        int needed = !young ? 0 : bash && !watched ? 2 : 1;
        IntPtr current = GetCurrentProcess();
        for (int depth = 0; depth < 16; depth++) {
            var info = new BasicProcessInfo();
            int size;
            if (NtQueryInformationProcess(current, 0, ref info, Marshal.SizeOf(info), out size) != 0) break;
            int id = (int)info.InheritedFromUniqueProcessId;
            IntPtr parent = Live(id, current);
            // Further up, Git Bash starts programs through helpers that exit at once.
            if (parent == IntPtr.Zero && depth < needed) throw Refuse(callers);
            if (parent == IntPtr.Zero || parent == new IntPtr(-1)) break;
            callers.Add(parent);
            ids.Add(id);
            var name = new StringBuilder(1024);
            int length = name.Capacity;
            if (!QueryFullProcessImageName(parent, 0, name, ref length)) break;
            string file = Path.GetFileName(name.ToString()).ToLowerInvariant();
            if (Array.IndexOf(Wrappers, file) < 0) break;
            if (young && Array.IndexOf(Shells, file) >= 0 && Young(parent)) needed = Math.Max(needed, depth + 2);
            current = parent;
        }
        foreach (int id in watch) {
            if (id <= 0 || ids.Contains(id)) continue;
            IntPtr process = Live(id, GetCurrentProcess());
            if (process == IntPtr.Zero) throw Refuse(callers);
            if (process == new IntPtr(-1)) continue;
            // WaitForMultipleObjects takes 64 handles, one of them the line's.
            if (callers.Count >= 63) { CloseHandle(process); continue; }
            callers.Add(process);
            ids.Add(id);
        }
        return callers;
    }

    static IntPtr Inheritable(int which) {
        IntPtr handle = GetStdHandle(which);
        if (handle != IntPtr.Zero && handle != new IntPtr(-1)) SetHandleInformation(handle, 1, 1);
        return handle;
    }

    public static PhiloopRunType Start(string commandLine, string directory, bool capture, int[] watch) {
        var run = new PhiloopRunType();
        List<IntPtr> callers = Callers(watch, !capture);
        IntPtr read = IntPtr.Zero, write = IntPtr.Zero, attributes = IntPtr.Zero, jobs = IntPtr.Zero;
        bool listed = false;
        var child = new ProcessInfo();
        try {
            run.job = CreateJobObject(IntPtr.Zero, null);
            if (run.job == IntPtr.Zero) throw Failure("CreateJobObject");
            // Without breakaway permission Git Bash keeps its children in the job.
            var limits = new ExtendedLimits();
            limits.Basic.LimitFlags = KillOnJobClose | LimitPriorityClass;
            limits.Basic.PriorityClass = BelowNormal;
            if (!SetInformationJobObject(run.job, 9, ref limits, Marshal.SizeOf(limits))) throw Failure("SetInformationJobObject");
            var startup = new StartupInfoEx();
            startup.Info.dwFlags = (int)UseStdHandles;
            startup.Info.hStdInput = Inheritable(-10);
            if (capture) {
                var inherit = new SecurityAttributes { nLength = Marshal.SizeOf(typeof(SecurityAttributes)), bInheritHandle = true };
                if (!CreatePipe(out read, out write, ref inherit, 0)) throw Failure("CreatePipe");
                SetHandleInformation(read, 1, 0);
                startup.Info.hStdOutput = write;
                startup.Info.hStdError = write;
            } else {
                startup.Info.hStdOutput = Inheritable(-11);
                startup.Info.hStdError = Inheritable(-12);
            }
            // Windows 10 and later create the command inside the job, so it is
            // never outside it, even if this process is killed meanwhile.
            IntPtr size = IntPtr.Zero;
            InitializeProcThreadAttributeList(IntPtr.Zero, 1, 0, ref size);
            if (size != IntPtr.Zero) {
                attributes = Marshal.AllocHGlobal(size);
                listed = InitializeProcThreadAttributeList(attributes, 1, 0, ref size);
                jobs = Marshal.AllocHGlobal(IntPtr.Size);
                Marshal.WriteIntPtr(jobs, run.job);
                if (listed && UpdateProcThreadAttribute(attributes, 0, JobList, jobs, new IntPtr(IntPtr.Size), IntPtr.Zero, IntPtr.Zero)) {
                    startup.AttributeList = attributes;
                }
            }
            bool inside = startup.AttributeList != IntPtr.Zero;
            startup.Info.cb = inside ? Marshal.SizeOf(startup) : Marshal.SizeOf(startup.Info);
            bool started = CreateProcess(null, new StringBuilder(commandLine), IntPtr.Zero, IntPtr.Zero, true,
                Suspended | (inside ? ExtendedStartupInfo : 0), IntPtr.Zero, directory, ref startup, out child);
            if (write != IntPtr.Zero) { CloseHandle(write); write = IntPtr.Zero; }
            if (!started) throw Failure("CreateProcess");
            // Older Windows joins the job here, before the command can start
            // anything of its own.
            if (!inside && !AssignProcessToJobObject(run.job, child.hProcess)) throw Failure("AssignProcessToJobObject");
            if (ResumeThread(child.hThread) == uint.MaxValue) throw Failure("ResumeThread");
            CloseHandle(child.hThread);
        } catch {
            if (child.hProcess != IntPtr.Zero) {
                TerminateProcess(child.hProcess, 1);
                CloseHandle(child.hThread);
                CloseHandle(child.hProcess);
            }
            if (write != IntPtr.Zero) CloseHandle(write);
            if (read != IntPtr.Zero) CloseHandle(read);
            foreach (IntPtr caller in callers) CloseHandle(caller);
            run.Stop();
            throw;
        } finally {
            if (listed) DeleteProcThreadAttributeList(attributes);
            if (attributes != IntPtr.Zero) Marshal.FreeHGlobal(attributes);
            if (jobs != IntPtr.Zero) Marshal.FreeHGlobal(jobs);
        }
        if (capture) {
            run.Lines = new BlockingCollection<string>();
            var output = new StreamReader(new FileStream(new SafeFileHandle(read, true), FileAccess.Read), new UTF8Encoding(false));
            run.reader = new Thread(() => {
                using (output) {
                    string text;
                    while ((text = output.ReadLine()) != null) run.Lines.Add(text);
                }
                run.Lines.CompleteAdding();
            }) { IsBackground = true };
            run.reader.Start();
        }
        new Thread(() => {
            var waits = new List<IntPtr> { child.hProcess };
            waits.AddRange(callers);
            if (WaitForMultipleObjects((uint)waits.Count, waits.ToArray(), false, 0xFFFFFFFF) == 0) {
                uint code;
                if (GetExitCodeProcess(child.hProcess, out code)) run.exitCode = (int)code;
            }
            foreach (IntPtr caller in callers) CloseHandle(caller);
            CloseHandle(child.hProcess);
            run.Stop();
            run.done.Set();
        }) { IsBackground = true }.Start();
        return run;
    }

    public bool Ended(int milliseconds) { return done.WaitOne(milliseconds); }

    public int Finish() {
        if (!finished) {
            done.WaitOne();
            if (reader != null) reader.Join();
            done.Dispose();
            if (Lines != null) Lines.Dispose();
            finished = true;
        }
        return exitCode;
    }

    // Closing the job's only handle ends whatever the command left running,
    // which also closes their ends of the output pipe.
    public void Stop() {
        IntPtr open = Interlocked.Exchange(ref job, IntPtr.Zero);
        if (open != IntPtr.Zero) CloseHandle(open);
    }

    // Put back a variable tools/run.sh saved as PHILOOP_RUN_<name>, either
    // set:<value> or unset. .NET would remove one set to "", but Git Bash
    // turns path conversion off whenever MSYS_NO_PATHCONV is set at all.
    public static void Restore(string name) {
        string saved = Environment.GetEnvironmentVariable("PHILOOP_RUN_" + name);
        if (saved == null) return;
        SetEnvironmentVariable(name, saved.StartsWith("set:", StringComparison.Ordinal) ? saved.Substring(4) : null);
        SetEnvironmentVariable("PHILOOP_RUN_" + name, null);
    }
}
'@
$Hash = [Security.Cryptography.SHA256]::Create().ComputeHash([Text.Encoding]::UTF8.GetBytes($Source))
$Name = 'PhiloopRun' + ([BitConverter]::ToString($Hash, 0, 6) -replace '-')
if (!($Name -as [type])) { Add-Type -TypeDefinition $Source.Replace('PhiloopRunType', $Name) }
$Type = $Name -as [type]
$Directory = (Get-Location -PSProvider FileSystem).ProviderPath
$Ids = [int[]]@($Watch -split '[ ,]+' | Where-Object { $_ })
foreach ($Setting in 'MSYS2_ARG_CONV_EXCL', 'MSYS_NO_PATHCONV') { $Type::Restore($Setting) }
if ($Bash) {
    # Quote for the Windows command line: backslashes double only before a quote.
    $Quote = { param($Text) '"' + ($Text -replace '(\\*)"', '$1$1\"' -replace '(\\+)$', '$1$1') + '"' }
    $Run = $Type::Start("$(& $Quote $Bash) -c -- $(& $Quote $Line)", $Directory, $false, $Ids)
    # Wait in short steps: PowerShell can stop this script only between them.
    try { while (!$Run.Ended(100)) { } } finally { $Run.Stop(); $Code = $Run.Finish() }
    exit $Code
}
$Shell = if ($env:ComSpec) { $env:ComSpec } else { Join-Path ([Environment]::SystemDirectory) 'cmd.exe' }
$Run = $Type::Start("`"$Shell`" /d /s /c `"$Line`"", $Directory, $true, $Ids)
try {
    $Text = $null
    while (!$Run.Lines.IsCompleted) { if ($Run.Lines.TryTake([ref] $Text, 100)) { $Text } }
} finally {
    $Run.Stop()
    $Code = $Run.Finish()
}
exit $Code
