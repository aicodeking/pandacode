// Windows: PowerShell wrappers, the browser Job Object, and handle-pinned reads and writes from the volume or share anchor.
import { execFile } from "node:child_process";
import { tmpdir } from "node:os";
import { promisify } from "node:util";
import { isAbsolute, relative, resolve, win32 } from "node:path";

const execFileAsync = promisify(execFile);

export function buildWindowsPowerShellCommand(script, env) {
  const systemRoot = process.env.SystemRoot || "C:\\Windows";
  return {
    command: win32.join(systemRoot, "System32", "WindowsPowerShell", "v1.0", "powershell.exe"),
    args: ["-NoLogo", "-NoProfile", "-NonInteractive", "-EncodedCommand", Buffer.from(script, "utf16le").toString("base64")],
    env: {
      SystemRoot: systemRoot,
      TEMP: process.env.TEMP ?? process.env.TMP,
      TMP: process.env.TMP ?? process.env.TEMP,
      ...env,
    },
  };
}


// Node and Chromium inherit membership at CreateProcessW time, before either can run.
// Pass the fixed native source in the environment to keep -EncodedCommand below
// Windows' command-line limit. Arguments are data and never become PowerShell code.
const WINDOWS_BROWSER_JOB = String.raw`using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Text;

public static class BrowserJob {
    const uint JOB_OBJECT_LIMIT_JOB_MEMORY = 0x200, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE = 0x2000, CREATE_SUSPENDED = 4;
    const uint EXTENDED_STARTUPINFO_PRESENT = 0x80000, STARTF_USESTDHANDLES = 0x100;
    const int JobObjectExtendedLimitInformation = 9, PROC_THREAD_ATTRIBUTE_JOB_LIST = 0x2000D;
    const int PROC_THREAD_ATTRIBUTE_HANDLE_LIST = 0x20002;

    [StructLayout(LayoutKind.Sequential)]
    struct BasicLimits {
        public long ProcessTime, JobTime;
        public uint Flags;
        public UIntPtr MinWorkingSet, MaxWorkingSet;
        public uint ActiveProcesses;
        public UIntPtr Affinity;
        public uint Priority, SchedulingClass;
    }
    [StructLayout(LayoutKind.Sequential)]
    struct ExtendedLimits {
        public BasicLimits Basic;
        public ulong ReadOps, WriteOps, OtherOps, ReadBytes, WriteBytes, OtherBytes;
        public UIntPtr ProcessMemory, JobMemory, PeakProcessMemory, PeakJobMemory;
    }
    [StructLayout(LayoutKind.Sequential)]
    struct StartupInfo {
        public int Size;
        public IntPtr Reserved, Desktop, Title;
        public uint X, Y, Width, Height, CharsX, CharsY, Fill, Flags;
        public ushort ShowWindow, ReservedBytes;
        public IntPtr ReservedData, Input, Output, Error;
    }
    [StructLayout(LayoutKind.Sequential)]
    struct StartupInfoEx {
        public StartupInfo Info;
        public IntPtr Attributes;
    }
    [StructLayout(LayoutKind.Sequential)]
    struct ProcessInfo {
        public IntPtr Process, Thread;
        public uint ProcessId, ThreadId;
    }

    [DllImport("kernel32.dll", CharSet=CharSet.Unicode, ExactSpelling=true, SetLastError=true)]
    static extern IntPtr CreateJobObjectW(IntPtr security, string name);
    [DllImport("kernel32.dll", CharSet=CharSet.Unicode, ExactSpelling=true, SetLastError=true)]
    static extern IntPtr OpenJobObjectW(uint access, bool inherit, string name);
    [DllImport("kernel32.dll", SetLastError=true)] static extern bool QueryInformationJobObject(IntPtr job, int kind, IntPtr data, int size, out int used);
    [DllImport("kernel32.dll", SetLastError=true)] static extern IntPtr OpenProcess(uint access, bool inherit, int pid);
    [StructLayout(LayoutKind.Sequential)]
    struct MemoryCounters {
        public uint Size, PageFaults;
        public UIntPtr PeakWorkingSet, WorkingSet, PeakPagedPool, PagedPool;
        public UIntPtr PeakNonPagedPool, NonPagedPool, Pagefile, PeakPagefile;
    }
    [DllImport("kernel32.dll", SetLastError=true)]
    static extern bool K32GetProcessMemoryInfo(IntPtr process, ref MemoryCounters counters, int size);
    [DllImport("kernel32.dll", SetLastError=true)] static extern bool SetInformationJobObject(IntPtr job, int kind, ref ExtendedLimits limits, int size);
    [DllImport("kernel32.dll", SetLastError=true)] static extern bool InitializeProcThreadAttributeList(IntPtr list, int count, int flags, ref IntPtr size);
    [DllImport("kernel32.dll", SetLastError=true)] static extern bool UpdateProcThreadAttribute(IntPtr list, int flags, IntPtr kind, IntPtr value, IntPtr size, IntPtr previous, IntPtr returned);
    [DllImport("kernel32.dll")] static extern void DeleteProcThreadAttributeList(IntPtr list);
    [DllImport("kernel32.dll", CharSet=CharSet.Unicode, ExactSpelling=true, SetLastError=true)]
    static extern bool CreateProcessW(string app, StringBuilder line, IntPtr processAttributes, IntPtr threadAttributes,
        bool inherit, uint flags, IntPtr environment, IntPtr cwd, ref StartupInfoEx startup, out ProcessInfo process);
    [DllImport("kernel32.dll", SetLastError=true)] static extern bool IsProcessInJob(IntPtr process, IntPtr job, out bool member);
    [DllImport("kernel32.dll", SetLastError=true)] static extern bool SetHandleInformation(IntPtr handle, uint mask, uint flags);
    [DllImport("kernel32.dll")] static extern IntPtr GetStdHandle(int number);
    [DllImport("kernel32.dll", SetLastError=true)] static extern uint ResumeThread(IntPtr thread);
    [DllImport("kernel32.dll", SetLastError=true)] static extern uint WaitForSingleObject(IntPtr handle, uint timeout);
    [DllImport("kernel32.dll", SetLastError=true)] static extern bool GetExitCodeProcess(IntPtr process, out int code);
    [DllImport("kernel32.dll")] static extern bool TerminateProcess(IntPtr process, uint code);
    [DllImport("kernel32.dll", SetLastError=true)] static extern bool TerminateJobObject(IntPtr job, uint code);
    [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr handle);

    static void Check(bool success) {
        if (!success) throw new Win32Exception(Marshal.GetLastWin32Error());
    }

    // Escape for Windows native argv parsing. PowerShell never evaluates the arguments.
    static string Quote(string arg) {
        var output = new StringBuilder().Append('"');
        int slashes = 0;
        foreach (char c in arg) {
            if (c == '\\') { slashes++; continue; }
            output.Append('\\', c == '"' ? 2 * slashes + 1 : slashes).Append(c);
            slashes = 0;
        }
        return output.Append('\\', 2 * slashes).Append('"').ToString();
    }

    static IntPtr InheritedHandle(int number) {
        IntPtr handle = GetStdHandle(number);
        Check(SetHandleInformation(handle, 1, 1));
        return handle;
    }

    // JOBOBJECT_BASIC_PROCESS_ID_LIST consists of two DWORDs followed by pointer-sized IDs.
    static int[] Members(IntPtr job) {
        for (int capacity = 32; capacity <= 65536; capacity *= 2) {
            int size = 8 + capacity * IntPtr.Size, used;
            IntPtr data = Marshal.AllocHGlobal(size);
            try {
                if (!QueryInformationJobObject(job, 3, data, size, out used)) {
                    int error = Marshal.GetLastWin32Error();
                    if (error == 234) continue; // ERROR_MORE_DATA
                    throw new Win32Exception(error);
                }
                int count = Marshal.ReadInt32(data, 4);
                if (count != Marshal.ReadInt32(data) || count > capacity) continue;
                int[] ids = new int[count];
                for (int i = 0; i < count; i++)
                    ids[i] = Marshal.ReadIntPtr(data, 8 + i * IntPtr.Size).ToInt32();
                return ids;
            } finally { Marshal.FreeHGlobal(data); }
        }
        throw new InvalidOperationException("Chromium job process list exceeds capacity");
    }

    public static ulong WorkingSet(string name) {
        IntPtr job = OpenJobObjectW(4, false, name); // JOB_OBJECT_QUERY
        Check(job != IntPtr.Zero);
        try {
            ulong total = 0;
            foreach (int pid in Members(job)) {
                IntPtr process = OpenProcess(0x1000, false, pid); // PROCESS_QUERY_LIMITED_INFORMATION
                if (process == IntPtr.Zero) {
                    int error = Marshal.GetLastWin32Error();
                    if (error == 87) continue; // PID exited between enumeration and open.
                    throw new Win32Exception(error);
                }
                try {
                    bool member;
                    Check(IsProcessInJob(process, job, out member));
                    if (!member) continue; // PID was reused before the handle was opened.
                    var counters = new MemoryCounters();
                    counters.Size = (uint)Marshal.SizeOf(counters);
                    Check(K32GetProcessMemoryInfo(process, ref counters, (int)counters.Size));
                    total = checked(total + counters.WorkingSet.ToUInt64());
                } finally { CloseHandle(process); }
            }
            if (total == 0) throw new InvalidOperationException("Chromium job returned no working set");
            return total;
        } finally { CloseHandle(job); }
    }

    static void StopAndVerify(IntPtr job) {
        Check(TerminateJobObject(job, 1));
        var timer = System.Diagnostics.Stopwatch.StartNew();
        while (Members(job).Length != 0) {
            if (timer.ElapsedMilliseconds >= 3000)
                throw new TimeoutException("Processes survived Chromium job teardown");
            System.Threading.Thread.Sleep(25);
        }
    }

    public static int Run(string name, string[] argv) {
        IntPtr job = CreateJobObjectW(IntPtr.Zero, name);
        int createError = Marshal.GetLastWin32Error();
        if (job == IntPtr.Zero) throw new Win32Exception(createError);
        if (createError == 183) {
            CloseHandle(job);
            throw new InvalidOperationException("Chromium job name already exists");
        }
        var process = new ProcessInfo();
        var startup = new StartupInfoEx();
        IntPtr size = IntPtr.Zero, jobValue = IntPtr.Zero, handles = IntPtr.Zero;
        bool initialized = false, assigned = false;
        try {
            var limits = new ExtendedLimits();
            limits.Basic.Flags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_JOB_MEMORY;
            limits.JobMemory = new UIntPtr(1073741824u);
            Check(SetInformationJobObject(job, JobObjectExtendedLimitInformation, ref limits, Marshal.SizeOf(limits)));
            InitializeProcThreadAttributeList(IntPtr.Zero, 2, 0, ref size);
            startup.Attributes = Marshal.AllocHGlobal(size);
            Check(InitializeProcThreadAttributeList(startup.Attributes, 2, 0, ref size));
            initialized = true;
            jobValue = Marshal.AllocHGlobal(IntPtr.Size);
            Marshal.WriteIntPtr(jobValue, job);
            // Creation-time membership closes the gap if the wrapper is killed before ResumeThread.
            Check(UpdateProcThreadAttribute(startup.Attributes, 0, (IntPtr)PROC_THREAD_ATTRIBUTE_JOB_LIST,
                jobValue, (IntPtr)IntPtr.Size, IntPtr.Zero, IntPtr.Zero));
            startup.Info.Size = Marshal.SizeOf(startup);
            startup.Info.Flags = STARTF_USESTDHANDLES;
            startup.Info.Input = InheritedHandle(-10);
            startup.Info.Output = InheritedHandle(-11);
            startup.Info.Error = InheritedHandle(-12);
            handles = Marshal.AllocHGlobal(3 * IntPtr.Size);
            Marshal.WriteIntPtr(handles, 0, startup.Info.Input);
            Marshal.WriteIntPtr(handles, IntPtr.Size, startup.Info.Output);
            Marshal.WriteIntPtr(handles, 2 * IntPtr.Size, startup.Info.Error);
            Check(UpdateProcThreadAttribute(startup.Attributes, 0, (IntPtr)PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
                handles, (IntPtr)(3 * IntPtr.Size), IntPtr.Zero, IntPtr.Zero));
            var line = new StringBuilder(string.Join(" ", Array.ConvertAll(argv, Quote)));
            Check(CreateProcessW(argv[0], line, IntPtr.Zero, IntPtr.Zero, true,
                CREATE_SUSPENDED | EXTENDED_STARTUPINFO_PRESENT, IntPtr.Zero, IntPtr.Zero, ref startup, out process));
            Check(IsProcessInJob(process.Process, job, out assigned));
            if (!assigned) throw new InvalidOperationException("Chromium supervisor launched outside its job");
            Check(ResumeThread(process.Thread) != uint.MaxValue);
            Check(WaitForSingleObject(process.Process, uint.MaxValue) == 0);
            int code;
            Check(GetExitCodeProcess(process.Process, out code));
            return code;
        } finally {
            try { StopAndVerify(job); }
            finally {
                CloseHandle(job);
                if (process.Process != IntPtr.Zero) {
                    if (!assigned) TerminateProcess(process.Process, 1);
                    CloseHandle(process.Process);
                }
                if (process.Thread != IntPtr.Zero) CloseHandle(process.Thread);
                if (initialized) DeleteProcThreadAttributeList(startup.Attributes);
                Marshal.FreeHGlobal(startup.Attributes);
                Marshal.FreeHGlobal(jobValue);
                Marshal.FreeHGlobal(handles);
            }
        }
    }
}`;

function browserJobPowerShell(jobName, body, env = {}) {
  if (!/^PandaCodeBrowser-[a-f0-9-]{36}$/i.test(jobName)) throw new Error("Invalid browser job name");
  const script = `$ErrorActionPreference = 'Stop'
Add-Type -TypeDefinition $env:PANDACODE_BROWSER_JOB_SOURCE
Remove-Item Env:PANDACODE_BROWSER_JOB_SOURCE
${body}`;
  return buildWindowsPowerShellCommand(script, {
    PANDACODE_BROWSER_JOB_SOURCE: WINDOWS_BROWSER_JOB,
    PANDACODE_BROWSER_JOB_NAME: jobName,
    ...env,
  });
}

export function buildWindowsBrowserJobCommand(command, args, jobName) {
  if ([command, ...args].some(arg => arg.includes("\0"))) throw new Error("NUL in browser launch argument");
  return browserJobPowerShell(jobName, `$argv = ConvertFrom-Json -InputObject ([Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($env:PANDACODE_BROWSER_JOB_ARGV)))
Remove-Item Env:PANDACODE_BROWSER_JOB_ARGV
exit ([BrowserJob]::Run($env:PANDACODE_BROWSER_JOB_NAME, [string[]]$argv))`, {
    PANDACODE_BROWSER_JOB_ARGV: Buffer.from(JSON.stringify([command, ...args])).toString("base64"),
  });
}

export async function sampleWindowsBrowserJobRssBytes(jobName) {
  const { command, args, env } = browserJobPowerShell(jobName, "[BrowserJob]::WorkingSet($env:PANDACODE_BROWSER_JOB_NAME)");
  const { stdout } = await execFileAsync(command, args, { cwd: tmpdir(), env, timeout: 5000, maxBuffer: 65536, windowsHide: true });
  const value = Number(stdout.trim());
  if (!/^\d+$/.test(stdout.trim()) || !Number.isSafeInteger(value) || value <= 0)
    throw new Error("Invalid Chromium job working set");
  return value;
}

const WINDOWS_SAFE_FILE_PRELUDE = String.raw`
$ErrorActionPreference = 'Stop'
Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using Microsoft.Win32.SafeHandles;

public static class BenchSafeFile {
    const uint FILE_FLAG_BACKUP_SEMANTICS = 0x02000000, FILE_FLAG_OPEN_REPARSE_POINT = 0x00200000;
    const uint FILE_ATTRIBUTE_REPARSE_POINT = 0x400, FILE_ATTRIBUTE_DIRECTORY = 0x10;
    const uint FILE_READ_ATTRIBUTES = 0x80, FILE_TRAVERSE = 0x20, SYNCHRONIZE = 0x100000;
    const uint FILE_SHARE_READ = 1, FILE_SHARE_WRITE = 2, FILE_SHARE_DELETE = 4;
    const uint FILE_OPEN = 1, FILE_CREATE = 2, OPEN_EXISTING = 3;
    const uint FILE_DIRECTORY_FILE = 1, FILE_NON_DIRECTORY_FILE = 0x40, FILE_SYNCHRONOUS_IO_NONALERT = 0x20;
    const uint OBJ_CASE_INSENSITIVE = 0x40, OBJ_DONT_REPARSE = 0x1000;
    const uint GENERIC_WRITE = 0x40000000, DELETE = 0x10000;
    const int FileRenameInfo = 3, FileDispositionInfo = 4;

    [StructLayout(LayoutKind.Sequential)]
    struct FileInfo {
        public uint Attributes, CreationLow, CreationHigh, AccessLow, AccessHigh,
            WriteLow, WriteHigh, Volume, SizeHigh, SizeLow, nNumberOfLinks, IndexHigh, IndexLow;
    }
    [StructLayout(LayoutKind.Sequential)]
    struct UnicodeName {
        public ushort Length, Capacity;
        public IntPtr Buffer;
    }
    [StructLayout(LayoutKind.Sequential)]
    struct ObjectAttributes {
        public int Length;
        public IntPtr RootDirectory, ObjectName;
        public uint Attributes;
        public IntPtr SecurityDescriptor, SecurityQualityOfService;
    }
    [StructLayout(LayoutKind.Sequential)]
    struct IoStatus {
        public IntPtr Status, Information;
    }
    [StructLayout(LayoutKind.Sequential)]
    struct RenameInfo {
        public int Replace;
        public IntPtr RootDirectory;
        public int FileNameLength;
        public char FirstCharacter;
    }

    [DllImport("kernel32.dll", CharSet=CharSet.Unicode, ExactSpelling=true, SetLastError=true)]
    static extern SafeFileHandle CreateFileW(string name, uint access, uint share, IntPtr security,
        uint disposition, uint flags, IntPtr template);
    [DllImport("ntdll.dll")]
    static extern int NtCreateFile(out IntPtr handle, uint access, ref ObjectAttributes attributes,
        out IoStatus status, IntPtr size, uint fileAttributes, uint share, uint disposition, uint options,
        IntPtr ea, uint eaLength);
    [DllImport("ntdll.dll")] static extern int RtlNtStatusToDosError(int status);
    [DllImport("kernel32.dll", SetLastError=true)]
    static extern bool GetFileInformationByHandle(SafeFileHandle handle, out FileInfo info);
    [DllImport("kernel32.dll", CharSet=CharSet.Unicode, ExactSpelling=true, SetLastError=true)]
    static extern uint GetFinalPathNameByHandleW(SafeFileHandle handle, StringBuilder path, int size, uint flags);
    [DllImport("kernel32.dll", SetLastError=true)]
    static extern bool SetFileInformationByHandle(SafeFileHandle handle, int kind, byte[] data, int size);
    [DllImport("kernel32.dll", SetLastError=true)]
    static extern bool WriteFile(SafeFileHandle handle, byte[] data, int size, out int written, IntPtr overlapped);
    [DllImport("kernel32.dll", SetLastError=true)] static extern bool FlushFileBuffers(SafeFileHandle handle);

    static void Check(bool success) {
        if (!success) throw new Win32Exception(Marshal.GetLastWin32Error());
    }
    static string FinalPath(SafeFileHandle handle) {
        var name = new StringBuilder(32768);
        uint length = GetFinalPathNameByHandleW(handle, name, name.Capacity, 0);
        Check(length > 0 && length < name.Capacity);
        return name.ToString();
    }
    static FileInfo CheckFile(SafeFileHandle handle, bool directory) {
        FileInfo info;
        Check(GetFileInformationByHandle(handle, out info));
        if ((info.Attributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0 ||
            ((info.Attributes & FILE_ATTRIBUTE_DIRECTORY) != 0) != directory ||
            (!directory && info.nNumberOfLinks != 1))
            throw new IOException("Linked or unexpected file type refused");
        return info;
    }
    static SafeFileHandle OpenRelative(SafeFileHandle parent, string name, uint access, uint share,
        uint disposition, uint options, bool missingAllowed) {
        int byteCount = checked(name.Length * 2);
        var unicode = new UnicodeName { Length = checked((ushort)byteCount), Capacity = checked((ushort)(byteCount + 2)) };
        IntPtr namePointer = Marshal.AllocHGlobal(Marshal.SizeOf(unicode));
        try {
            unicode.Buffer = Marshal.StringToHGlobalUni(name);
            Marshal.StructureToPtr(unicode, namePointer, false);
            var attributes = new ObjectAttributes {
                Length = Marshal.SizeOf(typeof(ObjectAttributes)),
                RootDirectory = parent.DangerousGetHandle(), ObjectName = namePointer, Attributes = OBJ_CASE_INSENSITIVE | OBJ_DONT_REPARSE
            };
            IntPtr opened;
            IoStatus io;
            int status = NtCreateFile(out opened, access | SYNCHRONIZE, ref attributes, out io, IntPtr.Zero,
                0, share, disposition, options | FILE_FLAG_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT,
                IntPtr.Zero, 0);
            if (status < 0) {
                int error = RtlNtStatusToDosError(status);
                if (missingAllowed && (error == 2 || error == 3 || (uint)status == 0xC0000034u || (uint)status == 0xC000003Au)) return null;
                throw new Win32Exception(error);
            }
            return new SafeFileHandle(opened, true);
        } finally {
            Marshal.FreeHGlobal(unicode.Buffer);
            Marshal.FreeHGlobal(namePointer);
        }
    }

    static SafeFileHandle PinParent(string[] path, List<SafeFileHandle> directories, int createFrom = int.MaxValue) {
        // Retain all ancestors and deny delete sharing until the operation ends.
        uint access = FILE_READ_ATTRIBUTES | FILE_TRAVERSE;
        uint share = FILE_SHARE_READ | FILE_SHARE_WRITE;
        var parent = CreateFileW(path[0], access, share, IntPtr.Zero, OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT, IntPtr.Zero);
        directories.Add(parent);
        Check(!parent.IsInvalid);
        CheckFile(parent, true);
        string anchorPrefix = FinalPath(parent).TrimEnd('\\') + "\\";
        for (int i = 1; i < path.Length - 1; i++) {
            parent = OpenRelative(parent, path[i], access, share, i >= createFrom ? 3u : FILE_OPEN, FILE_DIRECTORY_FILE, false);
            directories.Add(parent);
            CheckFile(parent, true);
            if (!FinalPath(parent).StartsWith(anchorPrefix, StringComparison.OrdinalIgnoreCase))
                throw new IOException("Directory outside pinned volume or share");
        }
        return parent;
    }
`;

export const WINDOWS_ENSURE_DIR = WINDOWS_SAFE_FILE_PRELUDE + String.raw`
    public static void EnsureDirectory(string[] path) {
        var directories = new List<SafeFileHandle>();
        try { PinParent(path, directories, 1); }
        finally { for (int i = directories.Count - 1; i >= 0; i--) directories[i].Dispose(); }
    }
}
'@
$target = ConvertFrom-Json -InputObject ([Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($env:PANDACODE_BENCH_DIR)))
[BenchSafeFile]::EnsureDirectory([string[]]$target)
`;

export function buildWindowsSafeWriteScript() {
  return WINDOWS_SAFE_FILE_PRELUDE + String.raw`
    static bool CheckDestination(SafeFileHandle parent, string name) {
        using (var target = OpenRelative(parent, name, FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ | FILE_SHARE_DELETE, FILE_OPEN, 0, true)) {
            if (target == null) return false;
            CheckFile(target, false);
            return true;
        }
    }

    static void Publish(SafeFileHandle temp, SafeFileHandle parent, string name, bool replace) {
        byte[] filename = Encoding.Unicode.GetBytes(name);
        int directoryOffset = Marshal.OffsetOf(typeof(RenameInfo), "RootDirectory").ToInt32();
        int lengthOffset = Marshal.OffsetOf(typeof(RenameInfo), "FileNameLength").ToInt32();
        int filenameOffset = lengthOffset + sizeof(int);
        var rename = new byte[Math.Max(Marshal.SizeOf(typeof(RenameInfo)), filenameOffset + filename.Length + sizeof(char))];
        rename[0] = replace ? (byte)1 : (byte)0;
        byte[] directory = IntPtr.Size == 8 ? BitConverter.GetBytes(parent.DangerousGetHandle().ToInt64())
            : BitConverter.GetBytes(parent.DangerousGetHandle().ToInt32());
        directory.CopyTo(rename, directoryOffset);
        BitConverter.GetBytes(filename.Length).CopyTo(rename, lengthOffset);
        filename.CopyTo(rename, filenameOffset);
        Check(SetFileInformationByHandle(temp, FileRenameInfo, rename, rename.Length));
    }

    static void Receive(Stream input, SafeFileHandle temp) {
        var bytes = new byte[65536];
        while (true) {
            uint remaining = 0;
            for (int i = 0; i < 4; i++) {
                int value = input.ReadByte();
                if (value < 0) throw new IOException("Incomplete write input");
                remaining = (remaining << 8) | (uint)value;
            }
            if (remaining == 0) break;
            while (remaining != 0) {
                int count = input.Read(bytes, 0, (int)Math.Min(remaining, (uint)bytes.Length));
                if (count == 0) throw new IOException("Incomplete write input");
                int written;
                Check(WriteFile(temp, bytes, count, out written, IntPtr.Zero));
                if (written != count) throw new IOException("Incomplete file write");
                remaining -= (uint)written;
            }
        }
        Check(FlushFileBuffers(temp));
    }

    public static void Write(string[] path, int createFrom) {
        var directories = new List<SafeFileHandle>();
        SafeFileHandle temp = null;
        bool published = false;
        try {
            var parent = PinParent(path, directories, createFrom);
            string name = path[path.Length - 1];
            CheckDestination(parent, name);
            temp = OpenRelative(parent, ".bench-" + Guid.NewGuid().ToString("N") + ".tmp", GENERIC_WRITE | DELETE,
                0, FILE_CREATE, FILE_NON_DIRECTORY_FILE, false);
            Receive(Console.OpenStandardInput(), temp);
            CheckFile(temp, false);
            Publish(temp, parent, name, CheckDestination(parent, name));
            published = true;
        } finally {
            try {
                if (temp != null) {
                    using (temp) {
                        if (!published) Check(SetFileInformationByHandle(temp, FileDispositionInfo, new byte[] { 1 }, 1));
                    }
                }
            } finally {
                for (int i = directories.Count - 1; i >= 0; i--) directories[i].Dispose();
            }
        }
    }
}
'@
$target = ConvertFrom-Json -InputObject ([Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($env:PANDACODE_BENCH_WRITE_TARGET)))
[BenchSafeFile]::Write([string[]]$target, [int]$env:PANDACODE_BENCH_CREATE_FROM)
`;
}

export function buildWindowsSafeReadScript() {
  return WINDOWS_SAFE_FILE_PRELUDE + String.raw`
    const uint GENERIC_READ = 0x80000000;
    [DllImport("kernel32.dll", SetLastError=true)]
    static extern bool ReadFile(SafeFileHandle handle, byte[] data, int size, out int read, IntPtr overlapped);

    public static SafeFileHandle Pin(string[] path, List<SafeFileHandle> directories) {
        return PinParent(path, directories);
    }
    public static SafeFileHandle PinChild(SafeFileHandle parent, string name, List<SafeFileHandle> directories) {
        var child = OpenRelative(parent, name, FILE_READ_ATTRIBUTES | FILE_TRAVERSE,
            FILE_SHARE_READ | FILE_SHARE_WRITE, FILE_OPEN, FILE_DIRECTORY_FILE, false);
        directories.Add(child);
        CheckFile(child, true);
        return child;
    }
    public static string Identity(SafeFileHandle handle) {
        var info = CheckFile(handle, true);
        return info.Volume + ":" + info.IndexHigh + ":" + info.IndexLow;
    }
    public static byte[] Read(SafeFileHandle parent, string[] path, long maxBytes) {
        var directories = new List<SafeFileHandle>();
        try {
            for (int i = 0; i < path.Length - 1; i++) {
                parent = OpenRelative(parent, path[i], FILE_READ_ATTRIBUTES | FILE_TRAVERSE,
                    FILE_SHARE_READ | FILE_SHARE_WRITE, FILE_OPEN, FILE_DIRECTORY_FILE, false);
                directories.Add(parent);
                CheckFile(parent, true);
            }
            using (var file = OpenRelative(parent, path[path.Length - 1], GENERIC_READ,
                FILE_SHARE_READ, FILE_OPEN, FILE_NON_DIRECTORY_FILE, true)) {
                if (file == null) throw new FileNotFoundException("PANDACODE_ENOENT");
                var info = CheckFile(file, false);
                if (!String.Equals(Path.GetDirectoryName(FinalPath(file)).TrimEnd('\\'),
                    FinalPath(parent).TrimEnd('\\'), StringComparison.OrdinalIgnoreCase))
                    throw new IOException("File outside pinned parent");
                ulong size = ((ulong)info.SizeHigh << 32) | info.SizeLow;
                if (size > (ulong)maxBytes) throw new IOException("File byte limit exceeded");

                var buffer = new byte[65536];
                using (var data = new MemoryStream()) {
                    long remaining = maxBytes + 1;
                    while (remaining > 0) {
                        int count;
                        Check(ReadFile(file, buffer, (int)Math.Min(buffer.Length, remaining), out count, IntPtr.Zero));
                        if (count == 0) break;
                        remaining -= count;
                        if (remaining == 0) throw new IOException("File byte limit exceeded");
                        data.Write(buffer, 0, count);
                    }
                    var after = CheckFile(file, false);
                    if (info.Volume != after.Volume || info.IndexHigh != after.IndexHigh || info.IndexLow != after.IndexLow ||
                        info.WriteHigh != after.WriteHigh || info.WriteLow != after.WriteLow ||
                        info.SizeHigh != after.SizeHigh || info.SizeLow != after.SizeLow || size != (ulong)data.Length)
                        throw new IOException("File changed during read");
                    return data.ToArray();
                }
            }
        } finally {
            for (int i = directories.Count - 1; i >= 0; i--) directories[i].Dispose();
        }
    }
}
'@
$directories = New-Object 'System.Collections.Generic.List[Microsoft.Win32.SafeHandles.SafeFileHandle]'
try {
    $encoded = if ($env:PANDACODE_PIN_ROOT) { $env:PANDACODE_PIN_ROOT } else { $env:PANDACODE_BENCH_READ_TARGET }
    $target = ConvertFrom-Json -InputObject ([Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($encoded)))
    $parent = [BenchSafeFile]::Pin([string[]]$target, $directories)
    if ($env:PANDACODE_PIN_ROOT) {
        [Console]::InputEncoding = New-Object Text.UTF8Encoding($false)
        if ($env:PANDACODE_PIN_ARM) { $arm = [BenchSafeFile]::PinChild($parent, $env:PANDACODE_PIN_ARM, $directories) }
        [Console]::WriteLine([BenchSafeFile]::Identity($parent))
        while ($null -ne ($line = [Console]::ReadLine())) {
            $req = ConvertFrom-Json -InputObject $line
            $parts = [string[]]($req[0] -split '/')
            $base = $parent
            if ($arm -and $parts.Length -gt 1 -and $parts[0] -eq $env:PANDACODE_PIN_ARM) {
                $base = $arm
                $parts = $parts[1..($parts.Length - 1)]
            }
            $bytes = [BenchSafeFile]::Read($base, [string[]]$parts, [long]$req[1])
            [Console]::WriteLine([Convert]::ToBase64String($bytes))
        }
    } else {
        $bytes = [BenchSafeFile]::Read($parent, [string[]]@($target[-1]), [long]$env:PANDACODE_BENCH_READ_LIMIT)
        [Console]::OpenStandardOutput().Write($bytes, 0, $bytes.Length)
    }
} catch {
    if ($_.Exception.GetBaseException() -is [IO.FileNotFoundException] -and $_.Exception.GetBaseException().Message -eq 'PANDACODE_ENOENT') { exit 44 }
    throw
} finally { foreach ($dir in $directories) { $dir.Dispose() } }
`;
}

export function windowsReadError(error, path) {
  return error.code === 44 ? Object.assign(new Error(`File not found: ${path}`, { cause: error }), { code: "ENOENT" }) : new Error(`Safe read failed: ${error.message}`, { cause: error });
}

export async function readWindowsHandleFile(path, maxBytes, rootDir) {
  const wrapper = buildWindowsPowerShellCommand(buildWindowsSafeReadScript(), {
    PANDACODE_BENCH_READ_TARGET: Buffer.from(JSON.stringify(windowsPathComponents(resolve(rootDir), resolve(path)))).toString("base64"),
    PANDACODE_BENCH_READ_LIMIT: String(maxBytes),
  });
  const { stdout } = await promisify(execFile)(wrapper.command, wrapper.args, {
    cwd: tmpdir(), env: wrapper.env, windowsHide: true, encoding: "buffer", maxBuffer: Math.max(65536, maxBytes + 1),
  }).catch(error => { throw windowsReadError(error, path); });
  return stdout;
}


export function windowsPathComponents(root, target) {
  const rel = relative(root, target);
  const anchor = win32.parse(root).root;
  const rootParts = root.slice(anchor.length).split(win32.sep).filter(Boolean);
  const parts = rel.split(win32.sep);
  if (!rel || isAbsolute(rel) || parts[0] === ".." ||
      [...rootParts, ...parts].some(part => /[:*?"<>|\/\x00-\x1f]|[. ]$/.test(part)))
    throw new Error("Unsafe Windows file target");
  return [anchor, ...rootParts, ...parts];
}
