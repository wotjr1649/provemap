using System;
using System.ComponentModel;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using Microsoft.Win32.SafeHandles;

namespace Provemap.IndexDiagnostics
{
    public sealed class ResourceJob : IDisposable
    {
        public const uint CpuMask = 0x3c0;
        public const long CommitLimitBytes = 12L << 30;
        // AFFINITY | JOB_MEMORY | KILL_ON_JOB_CLOSE.
        private const uint RequiredLimits = 0x10 | 0x200 | 0x2000;
        private const uint BreakawayLimits = 0x800 | 0x1000;
        private readonly IntPtr[] counters = new IntPtr[4];
        private IntPtr query, job, process;
        private ProcessInfo child;
        public bool HasProcess => process != IntPtr.Zero;

        public ResourceJob()
        {
            if (GetActiveProcessorGroupCount() != 1 || GetActiveProcessorCount(0) != 16)
                throw new InvalidOperationException("Expected one processor group with 16 logical CPUs.");
            try
            {
                Pdh(PdhOpenQuery(null, IntPtr.Zero, out query), "open query");
                for (int i = 0; i < counters.Length; ++i)
                    Pdh(PdhAddEnglishCounter(query, @"\Processor Information(0," + (i + 6)
                        + @")\% Processor Time", IntPtr.Zero, out counters[i]), "add CPU counter");
                job = CreateJobObject(IntPtr.Zero, null);
                Require(job != IntPtr.Zero, "CreateJobObject");
                var limits = new Limits();
                limits.Basic.Flags = RequiredLimits;
                limits.Basic.Affinity = (UIntPtr)CpuMask;
                limits.JobMemoryLimit = new UIntPtr((ulong)CommitLimitBytes);
                Require(SetInformationJobObject(job, 9, ref limits, Marshal.SizeOf<Limits>()),
                    "SetInformationJobObject");
            }
            catch
            {
                Dispose();
                throw;
            }
        }

        public void CreateSuspended(string file, string[] arguments, string directory, string stdout, string stderr)
        {
            using var output = new FileStream(stdout, FileMode.CreateNew, FileAccess.Write, FileShare.Read);
            using var errors = new FileStream(stderr, FileMode.CreateNew, FileAccess.Write, FileShare.Read);
            using var input = CreateFile("NUL", 0x80000000, 3, IntPtr.Zero, 3, 0, IntPtr.Zero);
            Require(!input.IsInvalid, "CreateFile(NUL)");
            using var inheritedIn = Inheritable(input);
            using var inheritedOut = Inheritable(output.SafeFileHandle);
            using var inheritedErr = Inheritable(errors.SafeFileHandle);

            IntPtr size = IntPtr.Zero;
            InitializeProcThreadAttributeList(IntPtr.Zero, 2, 0, ref size);
            Require(size != IntPtr.Zero, "Size process attribute list");
            IntPtr list = Marshal.AllocHGlobal(size);
            IntPtr values = IntPtr.Zero;
            bool initialized = false;
            try
            {
                Require(InitializeProcThreadAttributeList(list, 2, 0, ref size),
                    "InitializeProcThreadAttributeList");
                initialized = true;
                values = Marshal.AllocHGlobal(4 * IntPtr.Size);
                Marshal.WriteIntPtr(values, job);
                Marshal.WriteIntPtr(values, IntPtr.Size, inheritedIn.DangerousGetHandle());
                Marshal.WriteIntPtr(values, 2 * IntPtr.Size, inheritedOut.DangerousGetHandle());
                Marshal.WriteIntPtr(values, 3 * IntPtr.Size, inheritedErr.DangerousGetHandle());
                // JOB_LIST binds the process during creation, even if the supervisor is stopped.
                SetAttribute(list, 0x2000d, values, IntPtr.Size);
                SetAttribute(list, 0x20002, IntPtr.Add(values, IntPtr.Size), 3 * IntPtr.Size);
                var startup = new StartupEx { List = list };
                startup.Info.Size = Marshal.SizeOf<StartupEx>();
                startup.Info.Flags = 0x100;
                startup.Info.In = inheritedIn.DangerousGetHandle();
                startup.Info.Out = inheritedOut.DangerousGetHandle();
                startup.Info.Err = inheritedErr.DangerousGetHandle();

                var command = new StringBuilder(Quote(file));
                foreach (string argument in arguments)
                    command.Append(' ').Append(Quote(argument));
                // CREATE_NO_WINDOW | EXTENDED_STARTUPINFO_PRESENT | CREATE_SUSPENDED.
                Require(CreateProcess(file, command, IntPtr.Zero, IntPtr.Zero, true, 0x08080004,
                    IntPtr.Zero, directory, ref startup, out child), "CreateProcess in job");
                process = child.Process;
                Require(GetProcessAffinityMask(process, out var mask, out _), "GetProcessAffinityMask");
                if (mask.ToUInt64() != CpuMask)
                    throw new InvalidOperationException("Job process affinity differs from CPUs 6–9.");
            }
            finally
            {
                if (initialized)
                    DeleteProcThreadAttributeList(list);
                Marshal.FreeHGlobal(values);
                Marshal.FreeHGlobal(list);
            }
        }

        public void Start()
        {
            uint previous = ResumeThread(child.Thread);
            Require(previous != uint.MaxValue, "ResumeThread");
            if (previous != 1)
                throw new InvalidOperationException("Unexpected initial thread suspend count.");
        }

        public uint ExitCode()
        {
            Require(WaitForSingleObject(process, 0) == 0, "Wait for root process exit");
            Require(GetExitCodeProcess(process, out var code), "GetExitCodeProcess");
            return code;
        }

        public bool RootExited(uint timeoutMilliseconds)
        {
            uint wait = WaitForSingleObject(process, timeoutMilliseconds);
            Require(wait == 0 || wait == 258, "Wait for root process");
            return wait == 0;
        }

        public void Stop()
        {
            Require(TerminateJobObject(job, 1), "TerminateJobObject");
        }

        public long CpuTime(out uint active)
        {
            Require(QueryAccounting(job, 1, out var accounting, Marshal.SizeOf<Accounting>(), IntPtr.Zero),
                "Query job CPU accounting");
            active = accounting.Active;
            return checked(accounting.User + accounting.Kernel);
        }

        public long PeakCommitBytes()
        {
            Require(QueryLimits(job, 9, out var limits, Marshal.SizeOf<Limits>(), IntPtr.Zero),
                "Query peak job commit");
            return checked((long)limits.PeakJobMemoryUsed.ToUInt64());
        }

        public static void AssertCurrentProcess()
        {
            Require(QueryLimits(IntPtr.Zero, 9, out var limits, Marshal.SizeOf<Limits>(), IntPtr.Zero),
                "Query current job limits");
            Require(GetProcessAffinityMask(GetCurrentProcess(), out var mask, out _),
                "Get current process affinity");
            if ((limits.Basic.Flags & RequiredLimits) != RequiredLimits ||
                (limits.Basic.Flags & BreakawayLimits) != 0 || limits.Basic.Affinity.ToUInt64() != CpuMask ||
                mask.ToUInt64() != CpuMask || limits.JobMemoryLimit.ToUInt64() != (ulong)CommitLimitBytes)
                throw new InvalidOperationException("Expected the index diagnostic Windows Job limits.");
        }

        public long[] ReadCpuIdle()
        {
            Pdh(PdhCollectQueryData(query), "collect CPU counters");
            var values = new long[2 * counters.Length];
            for (int i = 0; i < counters.Length; ++i)
            {
                Pdh(PdhGetRawCounterValue(counters[i], out uint type, out var raw), "read CPU counter");
                Pdh(raw.Status <= 1 ? 0 : raw.Status, "CPU counter status");
                if (type != 0x21510500 || raw.Second <= 0)
                    throw new InvalidOperationException("Expected PERF_100NSEC_TIMER_INV CPU counters.");
                values[2 * i] = raw.First;
                values[2 * i + 1] = raw.Second;
            }
            return values;
        }

        public static ulong FreePhysicalBytes()
        {
            var memory = new MemoryStatus { Length = Marshal.SizeOf<MemoryStatus>() };
            Require(GlobalMemoryStatusEx(ref memory), "GlobalMemoryStatusEx");
            return memory.AvailablePhysical;
        }

        public void Dispose()
        {
            if (job != IntPtr.Zero)
            {
                CloseHandle(job);
                job = IntPtr.Zero;
            }
            if (child.Thread != IntPtr.Zero)
            {
                CloseHandle(child.Thread);
                child.Thread = IntPtr.Zero;
            }
            if (process != IntPtr.Zero)
            {
                CloseHandle(process);
                process = IntPtr.Zero;
            }
            if (query != IntPtr.Zero)
            {
                PdhCloseQuery(query);
                query = IntPtr.Zero;
            }
        }

        public static string Quote(string value)
        {
            if (value.IndexOf('\0') >= 0)
                throw new ArgumentException("Windows process arguments cannot contain NUL.");
            var result = new StringBuilder("\"");
            int slashes = 0;
            foreach (char ch in value)
            {
                if (ch == '\\')
                    ++slashes;
                else
                {
                    result.Append('\\', slashes + (ch == '"' ? slashes + 1 : 0)).Append(ch);
                    slashes = 0;
                }
            }
            return result.Append('\\', 2 * slashes).Append('"').ToString();
        }

        private static SafeFileHandle Inheritable(SafeFileHandle source)
        {
            IntPtr self = GetCurrentProcess();
            Require(DuplicateHandle(self, source, self, out var duplicate, 0, true, 2), "DuplicateHandle");
            return duplicate;
        }

        private static void SetAttribute(IntPtr list, int key, IntPtr value, int size)
        {
            Require(UpdateProcThreadAttribute(list, 0, (IntPtr)key, value, (IntPtr)size, IntPtr.Zero,
                IntPtr.Zero), "UpdateProcThreadAttribute");
        }

        private static void Require(bool condition, string operation)
        {
            if (!condition)
                throw new Win32Exception(Marshal.GetLastWin32Error(), operation);
        }

        private static void Pdh(uint status, string operation)
        {
            if (status != 0)
                throw new InvalidOperationException($"PDH {operation} failed (0x{status:x8}).");
        }

        [StructLayout(LayoutKind.Sequential)]
        private struct BasicLimits
        {
            public long ProcessTime, JobTime;
            public uint Flags;
            public UIntPtr MinWorkingSet, MaxWorkingSet;
            public uint ProcessCount;
            public UIntPtr Affinity;
            public uint Priority, Scheduling;
        }

        [StructLayout(LayoutKind.Sequential)]
        private struct Limits
        {
            public BasicLimits Basic;
            public ulong ReadCount, WriteCount, OtherCount, ReadBytes, WriteBytes, OtherBytes;
            public UIntPtr ProcessMemoryLimit, JobMemoryLimit, PeakProcessMemoryUsed, PeakJobMemoryUsed;
        }

        [StructLayout(LayoutKind.Sequential)]
        private struct Accounting
        {
            public long User, Kernel, PeriodUser, PeriodKernel;
            public uint PageFaults, Total, Active, Terminated;
        }

        [StructLayout(LayoutKind.Sequential)]
        private struct Startup
        {
            public int Size;
            public IntPtr Reserved, Desktop, Title;
            public uint X, Y, XSize, YSize, XChars, YChars, Fill, Flags;
            public ushort Show, ReservedSize;
            public IntPtr Reserved2, In, Out, Err;
        }

        [StructLayout(LayoutKind.Sequential)]
        private struct StartupEx
        {
            public Startup Info;
            public IntPtr List;
        }

        [StructLayout(LayoutKind.Sequential)]
        private struct ProcessInfo
        {
            public IntPtr Process, Thread;
            public uint ProcessId, ThreadId;
        }

        [StructLayout(LayoutKind.Sequential)]
        private struct RawCounter
        {
            public uint Status, TimestampLow, TimestampHigh;
            public long First, Second;
            public uint MultiCount;
        }

        [StructLayout(LayoutKind.Sequential)]
        private struct MemoryStatus
        {
            public int Length;
            public uint Load;
            public ulong TotalPhysical, AvailablePhysical, TotalPage, AvailablePage, TotalVirtual,
                AvailableVirtual, AvailableExtendedVirtual;
        }

        [DllImport("kernel32.dll")] private static extern ushort GetActiveProcessorGroupCount();
        [DllImport("kernel32.dll")] private static extern uint GetActiveProcessorCount(ushort group);
        [DllImport("kernel32.dll")] private static extern IntPtr GetCurrentProcess();
        [DllImport("kernel32.dll", SetLastError = true)] private static extern bool CloseHandle(IntPtr handle);
        [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
        private static extern IntPtr CreateJobObject(IntPtr security, string name);
        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern bool SetInformationJobObject(IntPtr job, int type, ref Limits limits, int size);
        [DllImport("kernel32.dll", EntryPoint = "QueryInformationJobObject", SetLastError = true)]
        private static extern bool QueryLimits(IntPtr job, int type, out Limits limits, int size, IntPtr returned);
        [DllImport("kernel32.dll", EntryPoint = "QueryInformationJobObject", SetLastError = true)]
        private static extern bool QueryAccounting(IntPtr job, int type, out Accounting accounting, int size, IntPtr returned);
        [DllImport("kernel32.dll", SetLastError = true)] private static extern bool TerminateJobObject(IntPtr job, uint code);
        [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
        private static extern SafeFileHandle CreateFile(string path, uint rights, uint share, IntPtr security,
            uint disposition, uint flags, IntPtr template);
        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern bool DuplicateHandle(IntPtr source, SafeFileHandle handle, IntPtr target,
            out SafeFileHandle duplicate, uint rights, bool inherit, uint options);
        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern bool InitializeProcThreadAttributeList(IntPtr list, int count, uint flags, ref IntPtr size);
        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern bool UpdateProcThreadAttribute(IntPtr list, uint flags, IntPtr key, IntPtr value,
            IntPtr size, IntPtr previous, IntPtr returned);
        [DllImport("kernel32.dll")] private static extern void DeleteProcThreadAttributeList(IntPtr list);
        [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
        private static extern bool CreateProcess(string file, StringBuilder command, IntPtr processAttributes,
            IntPtr threadAttributes, bool inherits, uint flags, IntPtr environment, string directory,
            ref StartupEx startup, out ProcessInfo child);
        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern bool GetProcessAffinityMask(IntPtr process, out UIntPtr processMask, out UIntPtr systemMask);
        [DllImport("kernel32.dll", SetLastError = true)] private static extern uint ResumeThread(IntPtr thread);
        [DllImport("kernel32.dll", SetLastError = true)] private static extern uint WaitForSingleObject(IntPtr handle, uint ms);
        [DllImport("kernel32.dll", SetLastError = true)] private static extern bool GetExitCodeProcess(IntPtr process, out uint code);
        [DllImport("kernel32.dll", SetLastError = true)] private static extern bool GlobalMemoryStatusEx(ref MemoryStatus memory);
        [DllImport("pdh.dll", CharSet = CharSet.Unicode)]
        private static extern uint PdhOpenQuery(string source, IntPtr user, out IntPtr query);
        [DllImport("pdh.dll", CharSet = CharSet.Unicode)]
        private static extern uint PdhAddEnglishCounter(IntPtr query, string path, IntPtr user, out IntPtr counter);
        [DllImport("pdh.dll")] private static extern uint PdhCollectQueryData(IntPtr query);
        [DllImport("pdh.dll")] private static extern uint PdhGetRawCounterValue(IntPtr counter, out uint type, out RawCounter raw);
        [DllImport("pdh.dll")] private static extern uint PdhCloseQuery(IntPtr query);
    }
}
