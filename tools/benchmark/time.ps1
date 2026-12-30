# Stands in for `/usr/bin/time` on Windows, for run.js. Needs PowerShell 7.
# Reads {"program", "args", "folder"} from standard input and prints {"status", "output", "cpu", "memory"}: seconds on
# every thread, and the peak working set in MB. Programs started by the program are not counted.
$ErrorActionPreference = 'Stop'
Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class Memory {
    [StructLayout(LayoutKind.Sequential)]
    struct Counters { public uint Size, Faults; public UIntPtr Peak, B, C, D, E, F, G, H; }
    [DllImport("kernel32.dll")]
    static extern bool K32GetProcessMemoryInfo(IntPtr process, out Counters counters, uint size);
    // Works after the process has ended, unlike Process.PeakWorkingSet64.
    public static double Peak(IntPtr process) {
        Counters c;
        if (!K32GetProcessMemoryInfo(process, out c, (uint)Marshal.SizeOf<Counters>())) throw new Exception("no memory figures");
        return (double)c.Peak;
    }
}
'@
$job = [Console]::In.ReadToEnd() | ConvertFrom-Json
$info = [Diagnostics.ProcessStartInfo]::new($job.program)
foreach ($a in $job.args) { $info.ArgumentList.Add($a) }
$info.WorkingDirectory = $job.folder
$info.RedirectStandardOutput = $info.RedirectStandardError = $true
$process = [Diagnostics.Process]::Start($info)
$handle = $process.Handle
$errors = $process.StandardError.ReadToEndAsync()
$output = $process.StandardOutput.ReadToEnd() + $errors.Result
$process.WaitForExit()
@{
    status = $process.ExitCode; output = $output
    cpu = $process.TotalProcessorTime.TotalSeconds; memory = [Memory]::Peak($handle) / 1e6
} | ConvertTo-Json -Compress
